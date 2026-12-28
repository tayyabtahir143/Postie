//! Gmail backend for accounts that signed in with Google.
//!
//! This talks to the Gmail API over HTTPS instead of IMAP. Requests are
//! independent of each other, so a slow one never holds up the next, and a
//! page of messages is fetched in parallel.

use crate::google_calendar;
use crate::imap_backend::{addresses, build_email};
use crate::model::*;
use crate::oauth::{self, Clients};
use crate::rules;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use chrono::{DateTime, SecondsFormat, Utc};
use futures::future::join_all;
use mail_parser::MessageParser;
use reqwest::{Client, Method};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
/// Shown as a folder: everything that isn't in Spam or Bin.
const ALL_MAIL: &str = "ALL";
const SEND_LIMIT: u64 = 20_000_000;
/// How many requests to have in flight at once when loading a page: a whole
/// page of 50, so a folder opens in about the time of one request.
const PARALLEL: usize = 20;
/// Requests to Google in flight at once for one mailbox.
const IN_FLIGHT: usize = 6;
/// Google meters each user in "quota units" (reading one message costs 5).
/// The app keeps its own running allowance below Google's, so it slows
/// itself down before Google has to refuse anything.
const BURST_UNITS: f64 = 200.0;
const UNITS_PER_SECOND: f64 = 120.0;
/// Message details already loaded are reused for this long.
const REMEMBER: Duration = Duration::from_secs(600);
const REMEMBER_AT_MOST: usize = 5000;

/// What a request costs against Google's allowance.
fn cost(method: &Method, path: &str) -> f64 {
    if path == "/messages/send" {
        100.0
    } else if path.starts_with("/labels") && *method == Method::GET {
        1.0
    } else if path == "/profile" {
        1.0
    } else if path == "/history" {
        2.0
    } else {
        5.0
    }
}

fn is_rate_limit(status: u16, message: &str) -> bool {
    status == 429 || (status == 403 && (message.contains("Quota exceeded") || message.contains("Rate Limit") || message.contains("rateLimitExceeded")))
}

/// Apply label changes to a remembered message, so the next listing shows
/// what was just done without asking Google again.
fn apply_labels(v: &mut Value, add: &[String], remove: &[String]) {
    let mut labels: Vec<String> = v["labelIds"].as_array().map(|a| a.iter().filter_map(|l| l.as_str().map(String::from)).collect()).unwrap_or_default();
    labels.retain(|l| !remove.contains(l));
    for a in add {
        if !labels.contains(a) {
            labels.push(a.clone());
        }
    }
    v["labelIds"] = json!(labels);
}
const SYSTEM: [(&str, &str, Option<&str>); 6] = [
    ("INBOX", "Inbox", Some("inbox")),
    ("DRAFT", "Drafts", Some("drafts")),
    ("SENT", "Sent", Some("sentitems")),
    ("STARRED", "Starred", None),
    ("SPAM", "Spam", Some("junkemail")),
    ("TRASH", "Bin", Some("deleteditems")),
];

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn decode_b64(data: &str) -> Vec<u8> {
    let trimmed = data.trim_end_matches('=');
    URL_SAFE_NO_PAD.decode(trimmed).or_else(|_| URL_SAFE.decode(data)).unwrap_or_default()
}

/// Message ids carry the folder they were listed in, so a move knows where
/// the message is coming from.
fn make_id(gmail_id: &str, folder: &str) -> String {
    format!("{gmail_id}:{folder}")
}

pub fn split_id(id: &str) -> Res<(&str, &str)> {
    id.split_once(':').filter(|(g, f)| !g.is_empty() && !f.is_empty()).ok_or_else(|| "Unrecognised message id.".to_string())
}

fn header<'a>(payload: &'a Value, name: &str) -> &'a str {
    payload["headers"]
        .as_array()
        .and_then(|h| h.iter().find(|x| x["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))))
        .and_then(|x| x["value"].as_str())
        .unwrap_or("")
}

/// Run a header value through the mail parser, which understands encoded
/// words and the many ways addresses are written.
fn parse_people(value: &str) -> Vec<Address> {
    if value.trim().is_empty() {
        return vec![];
    }
    let raw = format!("To: {}\r\n\r\n", value.replace(['\r', '\n'], " "));
    MessageParser::default().parse_headers(raw.as_bytes()).map(|m| addresses(m.to())).unwrap_or_default()
}

fn parse_subject(value: &str) -> String {
    let raw = format!("Subject: {}\r\n\r\n", value.replace(['\r', '\n'], " "));
    MessageParser::default().parse_headers(raw.as_bytes()).and_then(|m| m.subject().map(String::from)).unwrap_or_else(|| value.to_string())
}

/// The snippet Gmail returns is HTML-escaped.
fn unescape(snippet: &str) -> String {
    snippet.replace("&#39;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

fn has_files(payload: &Value) -> bool {
    payload["parts"].as_array().is_some_and(|parts| parts.iter().any(|p| !p["filename"].as_str().unwrap_or("").is_empty() || has_files(p)))
}

pub fn summary_from(v: &Value, folder: &str) -> MessageSummary {
    let payload = &v["payload"];
    let labels: Vec<&str> = v["labelIds"].as_array().map(|a| a.iter().filter_map(|l| l.as_str()).collect()).unwrap_or_default();
    let received = v["internalDate"]
        .as_str()
        .and_then(|ms| ms.parse::<i64>().ok())
        .and_then(DateTime::<Utc>::from_timestamp_millis)
        .map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true))
        .unwrap_or_default();
    MessageSummary {
        id: make_id(v["id"].as_str().unwrap_or(""), folder),
        folder_id: folder.to_string(),
        subject: parse_subject(header(payload, "Subject")),
        from: parse_people(header(payload, "From")).into_iter().next().unwrap_or_default(),
        // Copied-in people count as recipients for rules ("Sent to").
        to: parse_people(header(payload, "To")).into_iter().chain(parse_people(header(payload, "Cc"))).collect(),
        received,
        is_read: !labels.contains(&"UNREAD"),
        flagged: labels.contains(&"STARRED"),
        preview: unescape(v["snippet"].as_str().unwrap_or("")),
        // A listing has no part details; "mixed" is how messages with files are built.
        has_attachments: has_files(payload) || payload["mimeType"].as_str() == Some("multipart/mixed"),
        thread_id: text(&v["threadId"]),
    }
}

fn find_body<'a>(part: &'a Value, mime: &str) -> Option<&'a Value> {
    let is_file = !part["filename"].as_str().unwrap_or("").is_empty();
    if !is_file && part["mimeType"].as_str() == Some(mime) && part["body"]["data"].is_string() {
        return Some(part);
    }
    part["parts"].as_array()?.iter().find_map(|p| find_body(p, mime))
}

/// A body part's bytes are in the character set its Content-Type names.
fn part_text(part: &Value) -> String {
    let bytes = decode_b64(part["body"]["data"].as_str().unwrap_or(""));
    let ctype = header(part, "Content-Type").to_ascii_lowercase();
    let charset = ctype.split("charset=").nth(1).map(|c| c.trim_matches(|ch: char| ch == '"' || ch == '\'' || ch == ' ').split([';', ' ', '"']).next().unwrap_or("").to_string());
    match charset.as_deref().and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes())) {
        Some(enc) => enc.decode(&bytes).0.into_owned(),
        None => String::from_utf8_lossy(&bytes).into_owned(),
    }
}

/// Pictures that are part of the message text rather than attached files.
fn collect_inline<'a>(part: &'a Value, out: &mut Vec<&'a Value>) {
    if !header(part, "Content-ID").is_empty() && part["mimeType"].as_str().is_some_and(|m| m.starts_with("image/")) {
        out.push(part);
    }
    for p in part["parts"].as_array().into_iter().flatten() {
        collect_inline(p, out);
    }
}

/// A picture shown inside the text isn't also listed as a file to download.
fn is_inline_picture(part: &Value) -> bool {
    !header(part, "Content-ID").is_empty() && header(part, "Content-Disposition").to_ascii_lowercase().starts_with("inline")
}

fn collect_files(part: &Value, out: &mut Vec<AttachmentInfo>) {
    let name = part["filename"].as_str().unwrap_or("");
    if !name.is_empty() && !is_inline_picture(part) {
        out.push(AttachmentInfo {
            // The part number is stable; Gmail's own attachment ids are not.
            id: text(&part["partId"]),
            name: name.to_string(),
            content_type: text(&part["mimeType"]),
            size: part["body"]["size"].as_u64().unwrap_or(0),
        });
    }
    for p in part["parts"].as_array().into_iter().flatten() {
        collect_files(p, out);
    }
}

fn find_part<'a>(part: &'a Value, part_id: &str) -> Option<&'a Value> {
    if part["partId"].as_str() == Some(part_id) && !part["filename"].as_str().unwrap_or("").is_empty() {
        return Some(part);
    }
    part["parts"].as_array()?.iter().find_map(|p| find_part(p, part_id))
}

pub fn full_from(v: &Value, folder: &str) -> MessageFull {
    let payload = &v["payload"];
    let body_html = match find_body(payload, "text/html") {
        Some(part) => part_text(part),
        None => find_body(payload, "text/plain")
            .map(|part| format!("<pre style=\"white-space:pre-wrap;font-family:inherit\">{}</pre>", escape_html(&part_text(part))))
            .unwrap_or_default(),
    };
    let mut attachments = vec![];
    collect_files(payload, &mut attachments);
    let mut summary = summary_from(v, folder);
    summary.has_attachments = !attachments.is_empty();
    let warnings = sender_warnings(&summary.from, header(payload, "Reply-To"), header(payload, "Authentication-Results"));
    let unsubscribe = parse_unsubscribe(header(payload, "List-Unsubscribe"), header(payload, "List-Unsubscribe-Post"));
    MessageFull { summary, cc: parse_people(header(payload, "Cc")), body_html, attachments, warnings, unsubscribe }
}

/// One group of alternatives in Gmail's search wording: `from:("a" OR "b")`.
fn any_of(field: &str, words: &[String]) -> Option<String> {
    let clean: Vec<String> = words.iter().map(|w| w.trim().replace('"', "")).filter(|w| !w.is_empty()).map(|w| format!("\"{w}\"")).collect();
    (!clean.is_empty()).then(|| format!("{field}:({})", clean.join(" OR ")))
}

/// A rule in the form Gmail keeps filters.
pub fn filter_for(rule: &Rule) -> Value {
    let mut query: Vec<String> = [any_of("from", &rule.sender_contains), any_of("subject", &rule.subject_contains), any_of("to", &rule.recipient_contains)].into_iter().flatten().collect();
    let mut criteria = json!({});
    if rule.match_any {
        // Braces mean "any of these" in a Gmail search.
        if rule.has_attachment {
            query.push("has:attachment".into());
        }
        if !query.is_empty() {
            criteria["query"] = json!(format!("{{{}}}", query.join(" ")));
        }
    } else {
        if !query.is_empty() {
            criteria["query"] = json!(query.join(" "));
        }
        if rule.has_attachment {
            criteria["hasAttachment"] = json!(true);
        }
    }
    let mut add: Vec<String> = vec![];
    let mut remove: Vec<String> = vec![];
    if rule.delete {
        add.push("TRASH".into());
    } else if let Some(dest) = rule.move_to_folder.as_deref().filter(|f| !f.is_empty()) {
        if dest == ALL_MAIL {
            remove.push("INBOX".into());
        } else if dest != "INBOX" {
            add.push(dest.to_string());
            remove.push("INBOX".into());
        }
    }
    if rule.mark_read {
        remove.push("UNREAD".into());
    }
    if rule.flag {
        add.push("STARRED".into());
    }
    json!({ "criteria": criteria, "action": { "addLabelIds": add, "removeLabelIds": remove } })
}

/// Which labels to add and remove to "move" a message between folders.
/// Returns None when the move is really "put in the bin".
pub fn relabel(from: &str, dest: &str) -> Option<(Vec<String>, Vec<String>)> {
    if dest == "TRASH" || dest == "deleteditems" {
        return None;
    }
    let mut add = vec![];
    let mut remove = vec![];
    if dest == ALL_MAIL {
        // Archiving is taking the message out of the Inbox.
        remove.push("INBOX".to_string());
    } else {
        add.push(dest.to_string());
    }
    // Sent and Drafts are facts about a message, not places it can leave.
    if from != dest && !matches!(from, "ALL" | "SENT" | "DRAFT" | "STARRED") && !remove.iter().any(|r| r == from) {
        remove.push(from.to_string());
    }
    Some((add, remove))
}

pub struct GmailAccount {
    cfg: AccountConfig,
    http: Client,
    clients: Clients,
    refresh: String,
    /// Expiry is wall-clock time: it keeps counting while the computer sleeps.
    token: tokio::sync::Mutex<Option<(String, std::time::SystemTime)>>,
    /// folder id -> well-known name
    well_known: Mutex<HashMap<String, String>>,
    /// Gmail pages with tokens rather than offsets: folder -> token for each next page.
    pages: Mutex<HashMap<String, Vec<String>>>,
    /// Where the last new-mail check got to.
    /// Inbox messages already known about, and when the app started watching (ms).
    watched: Mutex<Option<(HashSet<String>, i64)>>,
    /// When new mail was last checked for (seconds), to notice long pauses.
    last_check: std::sync::atomic::AtomicI64,
    /// When changes made elsewhere were last asked for (seconds).
    changes_checked: std::sync::atomic::AtomicI64,
    /// Requests in flight at once for this mailbox.
    gate: tokio::sync::Semaphore,
    /// Message details already loaded, by Gmail id, with when they were loaded.
    remembered: Mutex<HashMap<String, (Value, Instant)>>,
    /// The app's own allowance: units left, and when that was last topped up.
    allowance: tokio::sync::Mutex<(f64, Instant)>,
}

impl GmailAccount {
    pub fn new(cfg: AccountConfig, http: Client, clients: Clients, refresh: String, access: Option<(String, u64)>) -> Self {
        GmailAccount {
            cfg,
            http,
            clients,
            refresh,
            token: tokio::sync::Mutex::new(access.map(|(t, lasts)| (t, std::time::SystemTime::now() + Duration::from_secs(lasts)))),
            well_known: Mutex::new(SYSTEM.iter().filter_map(|(id, _, wk)| wk.map(|w| (id.to_string(), w.to_string()))).chain([(ALL_MAIL.to_string(), "archive".to_string())]).collect()),
            pages: Mutex::new(HashMap::new()),
            watched: Mutex::new(None),
            last_check: std::sync::atomic::AtomicI64::new(Utc::now().timestamp()),
            changes_checked: std::sync::atomic::AtomicI64::new(0),
            gate: tokio::sync::Semaphore::new(IN_FLIGHT),
            remembered: Mutex::new(HashMap::new()),
            allowance: tokio::sync::Mutex::new((BURST_UNITS, Instant::now())),
        }
    }

    async fn token(&self) -> Res<String> {
        let mut cached = self.token.lock().await;
        if let Some((token, until)) = cached.as_ref() {
            if *until > std::time::SystemTime::now() + Duration::from_secs(60) {
                return Ok(token.clone());
            }
        }
        let (token, lasts) = oauth::google_refresh(&self.http, &self.clients, &self.refresh).await?;
        *cached = Some((token.clone(), std::time::SystemTime::now() + Duration::from_secs(lasts)));
        Ok(token)
    }

    /// Wait, if needed, until the app's own allowance covers this request.
    async fn pace(&self, units: f64) {
        let wait = {
            let mut a = self.allowance.lock().await;
            let now = Instant::now();
            a.0 = (a.0 + now.duration_since(a.1).as_secs_f64() * UNITS_PER_SECOND).min(BURST_UNITS);
            a.1 = now;
            // Going below zero books this request and makes later ones wait their turn.
            a.0 -= units;
            if a.0 >= 0.0 { 0.0 } else { -a.0 / UNITS_PER_SECOND }
        };
        if wait > 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(wait)).await;
        }
    }

    async fn call(&self, method: Method, path: &str, query: &[(&str, &str)], body: Option<Value>) -> Res<Value> {
        let units = cost(&method, path);
        let needs_length = method == Method::POST && body.is_none();
        let mut delay = Duration::from_millis(1500);
        for attempt in 0..4 {
            self.pace(units).await;
            // Google also refuses when too many requests for one mailbox are
            // in flight at once, whatever the allowance says.
            let _turn = self.gate.acquire().await.map_err(err)?;
            let token = self.token().await?;
            let mut rq = self.http.request(method.clone(), format!("{API}{path}")).bearer_auth(token).query(query);
            if let Some(b) = &body {
                rq = rq.json(b);
            } else if needs_length {
                // Google rejects a POST with no body unless it says the length is zero.
                rq = rq.header(reqwest::header::CONTENT_LENGTH, "0").body("");
            }
            let resp = rq.send().await.map_err(err)?;
            let status = resp.status();
            let raw = resp.text().await.map_err(err)?;
            let v: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            if status.is_success() {
                return Ok(v);
            }
            let message = v["error"]["message"].as_str().unwrap_or("");
            if is_rate_limit(status.as_u16(), message) {
                if attempt < 3 {
                    // Google asked us to slow down: wait, then try again.
                    eprintln!("[gmail] slowed down by Google, waiting {} ms ({}: {})", delay.as_millis(), status.as_u16(), message.chars().take(110).collect::<String>());
                    drop(_turn);
                    tokio::time::sleep(delay).await;
                    delay *= 2;
                    continue;
                }
                return Err("Gmail is limiting how fast this app can work right now. Wait a minute and try again.".into());
            }
            if status.as_u16() == 403 && (message.contains("has not been used") || message.contains("is disabled")) {
                return Err("The Gmail API isn't turned on for this app's Google Cloud project. Turn it on in Google Cloud Console (APIs and services), wait a minute, then try again.".into());
            }
            return Err(format!("Gmail returned {}: {message}", status.as_u16()));
        }
        Err("Gmail is limiting how fast this app can work right now. Wait a minute and try again.".into())
    }

    pub async fn check(&self) -> Res<()> {
        self.call(Method::GET, "/profile", &[], None).await.map(|_| ())
    }

    pub fn well_known(&self, folder: &str) -> Option<String> {
        lock(&self.well_known).get(folder).cloned()
    }

    pub fn inbox_id(&self) -> Res<String> {
        Ok("INBOX".into())
    }

    pub async fn folders(&self) -> Res<Vec<Folder>> {
        let started = Instant::now();
        let listing = self.call(Method::GET, "/labels", &[], None).await?;
        let labels: Vec<Value> = listing["labels"].as_array().cloned().unwrap_or_default();
        let wanted: Vec<&Value> = labels
            .iter()
            .filter(|l| {
                let id = l["id"].as_str().unwrap_or("");
                let hidden = l["labelListVisibility"].as_str() == Some("labelHide");
                if l["type"].as_str() == Some("system") { SYSTEM.iter().any(|(s, _, _)| *s == id) } else { !hidden }
            })
            .collect();
        // Counts come one label at a time, so ask for them all at once.
        let details = join_all(wanted.iter().map(|l| {
            let id = text(&l["id"]);
            async move { self.call(Method::GET, &format!("/labels/{}", urlencoding::encode(&id)), &[("fields", "id,messagesTotal,messagesUnread")], None).await.ok() }
        }))
        .await;
        let count = |id: &str, key: &str| details.iter().flatten().find(|d| d["id"].as_str() == Some(id)).and_then(|d| d[key].as_u64()).unwrap_or(0) as u32;

        let mut out = vec![];
        for (id, name, wk) in SYSTEM {
            if wanted.iter().any(|l| l["id"].as_str() == Some(id)) {
                out.push(Folder { id: id.into(), name: name.into(), parent_id: None, depth: 0, unread: count(id, "messagesUnread"), total: count(id, "messagesTotal"), well_known: wk.map(String::from) });
            }
            if id == "SENT" {
                out.push(Folder { id: ALL_MAIL.into(), name: "All Mail".into(), parent_id: None, depth: 0, unread: 0, total: 0, well_known: Some("archive".into()) });
            }
        }
        let mut user: Vec<&&Value> = wanted.iter().filter(|l| l["type"].as_str() != Some("system")).collect();
        user.sort_by_key(|l| l["name"].as_str().unwrap_or("").to_lowercase());
        let by_name: HashMap<String, String> = user.iter().map(|l| (text(&l["name"]), text(&l["id"]))).collect();
        for l in user {
            let (id, name) = (text(&l["id"]), text(&l["name"]));
            // Nested labels are written "Parent/Child".
            let parent = name.rsplit_once('/').and_then(|(p, _)| by_name.get(p).cloned());
            let depth = if parent.is_some() { name.matches('/').count().min(4) as u8 } else { 0 };
            let shown = if parent.is_some() { name.rsplit('/').next().unwrap_or(&name).to_string() } else { name };
            out.push(Folder { unread: count(&id, "messagesUnread"), total: count(&id, "messagesTotal"), id, name: shown, parent_id: parent, depth, well_known: None });
        }
        eprintln!("[gmail] folders: {} ms", started.elapsed().as_millis());
        Ok(out)
    }

    pub async fn folder_counts(&self) -> Res<Vec<Folder>> {
        self.folders().await
    }

    pub async fn create_folder(&self, name: &str, parent: Option<&str>) -> Res<()> {
        let full = match parent {
            Some(p) => {
                let listing = self.call(Method::GET, "/labels", &[], None).await?;
                let parent_name = listing["labels"].as_array().and_then(|a| a.iter().find(|l| l["id"].as_str() == Some(p))).map(|l| text(&l["name"])).ok_or("Parent folder not found.")?;
                format!("{parent_name}/{name}")
            }
            None => name.to_string(),
        };
        self.call(Method::POST, "/labels", &[], Some(json!({ "name": full, "labelListVisibility": "labelShow", "messageListVisibility": "show" }))).await.map(|_| ())
    }

    pub async fn delete_folder(&self, id: &str) -> Res<()> {
        if SYSTEM.iter().any(|(s, _, _)| *s == id) || id == ALL_MAIL {
            return Err("Built-in folders can't be deleted.".into());
        }
        // Deleting a label removes it from its messages; the messages stay in All Mail.
        self.call(Method::DELETE, &format!("/labels/{}", urlencoding::encode(id)), &[], None).await.map(|_| ())
    }

    async fn summary(&self, id: &str) -> Res<Value> {
        self.call(
            Method::GET,
            &format!("/messages/{id}"),
            &[("format", "metadata"), ("metadataHeaders", "From"), ("metadataHeaders", "To"), ("metadataHeaders", "Cc"), ("metadataHeaders", "Subject"), ("fields", "id,threadId,labelIds,snippet,internalDate,payload(mimeType,headers)")],
            None,
        )
        .await
    }

    /// A message's details as last loaded: from memory, else from the copy
    /// kept on this computer. `follow_changes` drops the ones that changed
    /// elsewhere; without the local store, memory alone is trusted for a while.
    fn recall(&self, id: &str) -> Option<Value> {
        let kept = crate::store::get();
        if let Some(v) = lock(&self.remembered).get(id).filter(|(_, at)| kept.is_some() || at.elapsed() < REMEMBER).map(|(v, _)| v.clone()) {
            return Some(v);
        }
        let v = kept?.detail(&self.cfg.id, id)?;
        lock(&self.remembered).insert(id.to_string(), (v.clone(), Instant::now()));
        Some(v)
    }

    fn forget(&self, id: &str) {
        lock(&self.remembered).remove(id);
        if let Some(kept) = crate::store::get() {
            kept.forget_detail(&self.cfg.id, id);
        }
    }

    /// Ask Google what changed since the last time (one small request) and
    /// drop the saved details of those messages, so they are read afresh.
    async fn follow_changes(&self) {
        let Some(kept) = crate::store::get() else { return };
        let now = Utc::now().timestamp();
        if now - self.changes_checked.load(std::sync::atomic::Ordering::Relaxed) < 15 {
            return;
        }
        self.changes_checked.store(now, std::sync::atomic::Ordering::Relaxed);
        let key = format!("history:{}", self.cfg.id);
        let start_over = || async {
            // Nothing saved can be trusted to be current: begin again from now.
            kept.forget_details(&self.cfg.id);
            lock(&self.remembered).clear();
            match self.call(Method::GET, "/profile", &[("fields", "historyId")], None).await {
                Ok(p) => kept.set_note(&key, &text(&p["historyId"])),
                Err(e) => eprintln!("[gmail] could not note where changes start: {e}"),
            }
        };
        let Some(since) = kept.note(&key).filter(|s| !s.is_empty()) else {
            return start_over().await;
        };
        let (mut page, mut changed, mut latest): (Option<String>, usize, String) = (None, 0, since.clone());
        for round in 0..6 {
            // Too much happened to follow cheaply.
            if round == 5 {
                eprintln!("[gmail] a lot changed elsewhere; saved details start afresh");
                return start_over().await;
            }
            let mut query = vec![("startHistoryId", since.as_str()), ("maxResults", "500"), ("fields", "history(messages/id),historyId,nextPageToken")];
            if let Some(token) = page.as_deref() {
                query.push(("pageToken", token));
            }
            let v = match self.call(Method::GET, "/history", &query, None).await {
                Ok(v) => v,
                // Google only keeps about a week of changes.
                Err(e) if e.contains("404") => return start_over().await,
                Err(e) => {
                    eprintln!("[gmail] changes could not be followed: {e}");
                    return;
                }
            };
            for record in v["history"].as_array().into_iter().flatten() {
                for m in record["messages"].as_array().into_iter().flatten() {
                    self.forget(&text(&m["id"]));
                    changed += 1;
                }
            }
            if let Some(h) = v["historyId"].as_str() {
                latest = h.to_string();
            }
            page = v["nextPageToken"].as_str().map(String::from);
            if page.is_none() {
                break;
            }
        }
        kept.set_note(&key, &latest);
        if changed > 0 {
            eprintln!("[gmail] {changed} changes elsewhere noted");
        }
    }

    /// The page token for the page that starts `skip` messages into a folder,
    /// found by asking for ids only (cheap) when the earlier pages were not
    /// loaded in this run. `None` when the folder ends before that.
    async fn token_at(&self, folder: &str, search: Option<&str>, skip: u32) -> Res<Option<String>> {
        let (mut left, mut token): (u32, Option<String>) = (skip, None);
        while left > 0 {
            let ask = left.min(500).to_string();
            let mut query: Vec<(&str, &str)> = vec![("maxResults", &ask), ("fields", "messages/id,nextPageToken")];
            if folder != ALL_MAIL {
                query.push(("labelIds", folder));
            }
            if let Some(q) = search {
                query.push(("q", q));
            }
            if matches!(folder, "SPAM" | "TRASH") {
                query.push(("includeSpamTrash", "true"));
            }
            if let Some(t) = token.as_deref() {
                query.push(("pageToken", t));
            }
            let v = self.call(Method::GET, "/messages", &query, None).await?;
            let got = v["messages"].as_array().map(|a| a.len()).unwrap_or(0) as u32;
            let Some(next) = v["nextPageToken"].as_str() else { return Ok(None) };
            if got == 0 {
                return Ok(None);
            }
            token = Some(next.to_string());
            left = left.saturating_sub(got);
        }
        Ok(token)
    }

    fn remember(&self, id: &str, v: Value) {
        let mut all = lock(&self.remembered);
        if all.len() >= REMEMBER_AT_MOST {
            all.clear();
        }
        if let Some(kept) = crate::store::get() {
            kept.put_detail(&self.cfg.id, id, &v);
        }
        all.insert(id.to_string(), (v, Instant::now()));
    }

    /// Update or drop the remembered copy after the app changes a message.
    fn relabel_remembered(&self, id: &str, add: &[String], remove: &[String]) {
        if let Some((v, _)) = lock(&self.remembered).get_mut(id) {
            apply_labels(v, add, remove);
            if let Some(kept) = crate::store::get() {
                kept.put_detail(&self.cfg.id, id, v);
            }
        }
    }

    /// Details for a set of message ids, in order. Ones loaded recently are
    /// reused; the rest are fetched together.
    async fn details(&self, ids: &[String]) -> Vec<Value> {
        // A second pass picks up anything Google refused the first time, so a
        // busy moment doesn't leave holes in the list.
        for _ in 0..2 {
            let missing: Vec<&String> = ids.iter().filter(|id| self.recall(id).is_none()).collect();
            if missing.is_empty() {
                break;
            }
            for batch in missing.chunks(PARALLEL) {
                let got = join_all(batch.iter().map(|id| self.summary(id))).await;
                for (id, result) in batch.iter().zip(got) {
                    if let Ok(v) = result {
                        self.remember(id, v);
                    }
                }
            }
        }
        ids.iter().filter_map(|id| self.recall(id)).collect()
    }

    async fn summaries(&self, ids: &[String], folder: &str) -> Vec<MessageSummary> {
        self.details(ids).await.iter().map(|v| summary_from(v, folder)).collect()
    }

    /// Ids of unread messages in a folder (newest 500), and whether that is all of them.
    async fn unread_ids(&self, folder: &str) -> Option<(Vec<String>, bool)> {
        let mut query: Vec<(&str, &str)> = vec![("maxResults", "500"), ("fields", "messages/id,nextPageToken"), ("labelIds", "UNREAD")];
        if folder != ALL_MAIL {
            query.push(("labelIds", folder));
        }
        if matches!(folder, "SPAM" | "TRASH") {
            query.push(("includeSpamTrash", "true"));
        }
        let v = self.call(Method::GET, "/messages", &query, None).await.ok()?;
        let ids = v["messages"].as_array().map(|a| a.iter().map(|m| text(&m["id"])).collect()).unwrap_or_default();
        Some((ids, v["nextPageToken"].is_null()))
    }

    async fn list(&self, folder: &str, top: u32, page_token: Option<String>, search: Option<&str>) -> Res<(Vec<MessageSummary>, Option<String>)> {
        let top = top.to_string();
        let mut query: Vec<(&str, &str)> = vec![("maxResults", &top), ("fields", "messages/id,nextPageToken")];
        if folder != ALL_MAIL {
            query.push(("labelIds", folder));
        }
        if let Some(q) = search {
            query.push(("q", q));
        }
        if matches!(folder, "SPAM" | "TRASH") {
            query.push(("includeSpamTrash", "true"));
        }
        if let Some(t) = page_token.as_deref() {
            query.push(("pageToken", t));
        }
        let v = self.call(Method::GET, "/messages", &query, None).await?;
        let ids: Vec<String> = v["messages"].as_array().map(|a| a.iter().map(|m| text(&m["id"])).collect()).unwrap_or_default();
        let next = v["nextPageToken"].as_str().map(String::from);
        if search.is_some() {
            return Ok((self.summaries(&ids, folder).await, next));
        }
        // Remembered details may be out of date on one point that changes
        // often: read or unread (for example, after reading on a phone). One
        // cheap extra question brings that up to date.
        let (details, unread) = futures::join!(self.details(&ids), self.unread_ids(folder));
        let unread_label = ["UNREAD".to_string()];
        let list = details
            .into_iter()
            .map(|mut v| {
                let id = text(&v["id"]);
                if let Some((unread, complete)) = &unread {
                    if unread.contains(&id) {
                        apply_labels(&mut v, &unread_label, &[]);
                        self.relabel_remembered(&id, &unread_label, &[]);
                    } else if *complete {
                        apply_labels(&mut v, &[], &unread_label);
                        self.relabel_remembered(&id, &[], &unread_label);
                    }
                }
                summary_from(&v, folder)
            })
            .collect();
        Ok((list, next))
    }

    pub async fn messages(&self, folder: &str, top: u32, skip: u32) -> Res<Vec<MessageSummary>> {
        self.paged(folder, folder, None, top, skip).await
    }

    /// One page of a folder's unread, starred or with-files messages, found by
    /// Gmail itself so old ones turn up without loading everything.
    pub async fn messages_where(&self, folder: &str, filter: &str, top: u32, skip: u32) -> Res<Option<Vec<MessageSummary>>> {
        let query = match filter {
            "unread" => "is:unread",
            "flagged" => "is:starred",
            "files" => "has:attachment",
            _ => return Ok(None),
        };
        Ok(Some(self.paged(folder, &format!("{folder}\n{filter}"), Some(query), top, skip).await?))
    }

    /// A page of a list. `key` names the list, so each keeps its own place.
    async fn paged(&self, folder: &str, key: &str, query: Option<&str>, top: u32, skip: u32) -> Res<Vec<MessageSummary>> {
        let started = Instant::now();
        let page = if top == 0 { 0 } else { (skip / top) as usize };
        let token = if page == 0 {
            None
        } else {
            let known = lock(&self.pages).get(key).and_then(|t| t.get(page - 1)).cloned();
            match known {
                Some(t) => Some(t),
                // No more pages, or the earlier pages were shown from this
                // computer's copy and never asked for in this run.
                None => match self.token_at(folder, query, page as u32 * top).await? {
                    Some(t) => Some(t),
                    None => return Ok(vec![]),
                },
            }
        };
        if page == 0 {
            self.follow_changes().await;
        }
        let (list, next) = self.list(folder, top, token, query).await?;
        {
            let mut pages = lock(&self.pages);
            let tokens = pages.entry(key.to_string()).or_default();
            tokens.truncate(page);
            if let Some(n) = next {
                tokens.push(n);
            }
        }
        eprintln!("[gmail] messages ({}): {} ms", list.len(), started.elapsed().as_millis());
        Ok(list)
    }

    pub async fn search(&self, folder: &str, query: &str) -> Res<Vec<MessageSummary>> {
        Ok(self.list(folder, 50, None, Some(query)).await?.0)
    }

    pub async fn message(&self, id: &str) -> Res<MessageFull> {
        let started = Instant::now();
        let (gid, folder) = split_id(id)?;
        // "full" gives the text and the list of files, but not the files' contents.
        let v = self.call(Method::GET, &format!("/messages/{gid}"), &[("format", "full")], None).await?;
        let mut full = full_from(&v, folder);
        if full.body_html.contains("cid:") {
            let mut pictures = vec![];
            collect_inline(&v["payload"], &mut pictures);
            for part in pictures.into_iter().take(20) {
                let cid = header(part, "Content-ID");
                if !full.body_html.contains(&format!("cid:{}", cid.trim_start_matches('<').trim_end_matches('>'))) {
                    continue;
                }
                let bytes = match (part["body"]["data"].as_str(), part["body"]["attachmentId"].as_str()) {
                    (Some(data), _) => decode_b64(data),
                    (None, Some(att)) => match self.call(Method::GET, &format!("/messages/{gid}/attachments/{att}"), &[], None).await {
                        Ok(d) => decode_b64(d["data"].as_str().unwrap_or("")),
                        Err(_) => continue,
                    },
                    _ => continue,
                };
                embed_inline(&mut full.body_html, cid, part["mimeType"].as_str().unwrap_or(""), &bytes);
            }
        }
        eprintln!("[gmail] message: {} ms", started.elapsed().as_millis());
        Ok(full)
    }

    pub async fn attachment(&self, id: &str, attachment: &str) -> Res<(String, Vec<u8>)> {
        let (gid, _) = split_id(id)?;
        let v = self.call(Method::GET, &format!("/messages/{gid}"), &[("format", "full"), ("fields", "payload")], None).await?;
        let part = find_part(&v["payload"], attachment).ok_or("Attachment not found.")?;
        let name = text(&part["filename"]);
        if let Some(data) = part["body"]["data"].as_str() {
            return Ok((name, decode_b64(data)));
        }
        let att = part["body"]["attachmentId"].as_str().ok_or("Attachment not found.")?;
        let data = self.call(Method::GET, &format!("/messages/{gid}/attachments/{att}"), &[], None).await?;
        Ok((name, decode_b64(data["data"].as_str().unwrap_or(""))))
    }

    /// The whole message exactly as it was delivered, for saving as a file.
    pub async fn raw(&self, id: &str) -> Res<Vec<u8>> {
        let (gid, _) = split_id(id)?;
        let v = self.call(Method::GET, &format!("/messages/{gid}"), &[("format", "raw"), ("fields", "raw")], None).await?;
        Ok(decode_b64(v["raw"].as_str().unwrap_or("")))
    }

    /// Add a message from a file to this mailbox, under `folder`, keeping its own date.
    pub async fn import(&self, folder: &str, raw: &[u8], read: bool, flagged: bool) -> Res<()> {
        let mut labels: Vec<&str> = Vec::new();
        if folder != ALL_MAIL && folder != "STARRED" {
            labels.push(folder);
        }
        if !read {
            labels.push("UNREAD");
        }
        if flagged || folder == "STARRED" {
            labels.push("STARRED");
        }
        let body = json!({ "raw": URL_SAFE_NO_PAD.encode(raw), "labelIds": labels });
        self.call(Method::POST, "/messages", &[("internalDateSource", "dateHeader")], Some(body)).await.map(|_| ())
    }

    async fn modify(&self, gid: &str, add: &[String], remove: &[String]) -> Res<()> {
        if add.is_empty() && remove.is_empty() {
            return Ok(());
        }
        self.call(Method::POST, &format!("/messages/{gid}/modify"), &[], Some(json!({ "addLabelIds": add, "removeLabelIds": remove }))).await?;
        self.relabel_remembered(gid, add, remove);
        Ok(())
    }

    pub async fn set_read(&self, id: &str, read: bool) -> Res<()> {
        let (gid, _) = split_id(id)?;
        let unread = ["UNREAD".to_string()];
        if read { self.modify(gid, &[], &unread).await } else { self.modify(gid, &unread, &[]).await }
    }

    pub async fn set_flag(&self, id: &str, on: bool) -> Res<()> {
        let (gid, _) = split_id(id)?;
        let star = ["STARRED".to_string()];
        if on { self.modify(gid, &star, &[]).await } else { self.modify(gid, &[], &star).await }
    }

    pub async fn move_message(&self, id: &str, dest: &str) -> Res<String> {
        let (gid, from) = split_id(id)?;
        match relabel(from, dest) {
            None => {
                self.call(Method::POST, &format!("/messages/{gid}/trash"), &[], None).await?;
                self.forget(gid);
                Ok(make_id(gid, "TRASH"))
            }
            Some((add, remove)) => {
                if from == "TRASH" {
                    self.call(Method::POST, &format!("/messages/{gid}/untrash"), &[], None).await?;
                    self.forget(gid);
                }
                let remove: Vec<String> = remove.into_iter().filter(|r| r != "TRASH").collect();
                self.modify(gid, &add, &remove).await?;
                Ok(make_id(gid, dest))
            }
        }
    }

    pub async fn delete_message(&self, id: &str, permanent: bool) -> Res<()> {
        let (gid, _) = split_id(id)?;
        self.forget(gid);
        if permanent {
            self.call(Method::DELETE, &format!("/messages/{gid}"), &[], None).await.map(|_| ())
        } else {
            self.call(Method::POST, &format!("/messages/{gid}/trash"), &[], None).await.map(|_| ())
        }
    }

    pub async fn send(&self, out: &Outgoing) -> Res<()> {
        let mut files = read_attachments(&out.attachments, SEND_LIMIT)?;
        let mut reply_to = None;
        let mut thread = None;
        if let Some(id) = &out.reply_to_id {
            let (gid, _) = split_id(id)?;
            let v = self
                .call(Method::GET, &format!("/messages/{gid}"), &[("format", "metadata"), ("metadataHeaders", "Message-ID"), ("fields", "threadId,payload/headers")], None)
                .await?;
            reply_to = Some(header(&v["payload"], "Message-ID").to_string()).filter(|m| !m.is_empty());
            thread = v["threadId"].as_str().map(String::from);
        }
        if let Some(id) = &out.forward_of_id {
            // A forward carries the original's files along.
            for a in self.message(id).await?.attachments {
                let (name, bytes) = self.attachment(id, &a.id).await?;
                files.push(FileToSend { name, content_type: a.content_type, bytes });
            }
        }
        let raw = build_email(&self.cfg, out, reply_to, files)?.formatted();
        let mut body = json!({ "raw": URL_SAFE_NO_PAD.encode(raw) });
        if let Some(t) = thread {
            body["threadId"] = json!(t);
        }
        self.call(Method::POST, "/messages/send", &[], Some(body)).await.map(|_| ())
    }

    /// Runs the local rules over Inbox messages; returns how many were moved.
    async fn file_by_rules(&self, rules: &[Rule], fresh: &mut [MessageSummary]) -> usize {
        let mut moved = 0;
        for m in fresh.iter_mut().filter(|m| m.folder_id == "INBOX") {
            let outcome = rules::evaluate(rules, m);
            if outcome.flag {
                match self.set_flag(&m.id, true).await {
                    Ok(_) => m.flagged = true,
                    Err(e) => eprintln!("[gmail] rule could not flag a message: {e}"),
                }
            }
            if outcome.delete {
                match self.move_message(&m.id, "TRASH").await {
                    Ok(_) => {
                        m.folder_id = "TRASH".into();
                        moved += 1;
                    }
                    Err(e) => eprintln!("[gmail] rule could not delete a message: {e}"),
                }
                continue;
            }
            if outcome.mark_read {
                match self.set_read(&m.id, true).await {
                    Ok(_) => m.is_read = true,
                    Err(e) => eprintln!("[gmail] rule could not mark as read: {e}"),
                }
            }
            if let Some(dest) = outcome.move_to {
                match self.move_message(&m.id, &dest).await {
                    Ok(_) => {
                        m.folder_id = dest;
                        moved += 1;
                    }
                    Err(e) => eprintln!("[gmail] rule could not move a message: {e}"),
                }
            }
        }
        moved
    }

    /// Mail that reached the Inbox while the app was not watching (closed, or
    /// just started) still gets the rules applied, without being announced.
    async fn catch_up(&self, rules: &[Rule]) {
        if !rules.iter().any(|r| r.enabled) {
            return;
        }
        // Page through the last week of Inbox mail (up to 1,000 messages).
        let (mut checked, mut moved, mut page): (usize, usize, Option<String>) = (0, 0, None);
        for _ in 0..10 {
            let mut query = vec![("q", "in:inbox newer_than:7d"), ("maxResults", "100"), ("fields", "messages/id,nextPageToken")];
            if let Some(token) = page.as_deref() {
                query.push(("pageToken", token));
            }
            let listed = match self.call(Method::GET, "/messages", &query, None).await {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("[gmail] could not look for mail the rules missed: {e}");
                    break;
                }
            };
            let ids: Vec<String> = listed["messages"].as_array().map(|a| a.iter().map(|m| text(&m["id"])).collect()).unwrap_or_default();
            let mut recent: Vec<MessageSummary> = self
                .details(&ids)
                .await
                .iter()
                .filter(|v| v["labelIds"].as_array().is_some_and(|l| l.iter().any(|x| x == "INBOX")))
                .map(|v| summary_from(v, "INBOX"))
                .collect();
            checked += recent.len();
            moved += self.file_by_rules(rules, &mut recent).await;
            page = listed["nextPageToken"].as_str().map(String::from);
            if page.is_none() {
                break;
            }
        }
        eprintln!("[gmail] catching up: {checked} recent Inbox messages checked, {moved} moved by a rule");
    }

    /// New Inbox mail since the last check, after running the local rules.
    pub async fn poll(&self, rules: &[Rule]) -> Vec<MessageSummary> {
        // Ask for the newest Inbox messages and compare with last time. (An
        // earlier version followed Gmail's change history, which missed mail.)
        // Everything that came in, wherever a Gmail filter may have filed it.
        let listed = match self.call(Method::GET, "/messages", &[("q", "-in:sent -in:drafts -in:chats"), ("maxResults", "30"), ("fields", "messages/id")], None).await {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[gmail] new-mail check failed: {e}");
                return vec![];
            }
        };
        let newest: Vec<String> = listed["messages"].as_array().map(|a| a.iter().map(|m| text(&m["id"])).collect()).unwrap_or_default();
        let first = {
            let mut watched = lock(&self.watched);
            match watched.as_mut() {
                None => {
                    // First check: remember what is already there.
                    eprintln!("[gmail] watching for new mail ({} recent messages noted)", newest.len());
                    *watched = Some((newest.into_iter().collect(), Utc::now().timestamp_millis()));
                    None
                }
                Some((seen, since)) => {
                    let unknown: Vec<String> = newest.iter().filter(|id| !seen.contains(*id)).cloned().collect();
                    seen.extend(newest);
                    Some((unknown, *since))
                }
            }
        };
        // A long pause since the last check (the computer slept) or a full
        // page of unknown mail means more arrived than this check can see.
        let now = Utc::now().timestamp();
        let paused = now - self.last_check.swap(now, std::sync::atomic::Ordering::Relaxed) > 120;
        let Some((unknown, since)) = first else {
            self.catch_up(rules).await;
            return vec![];
        };
        if paused || unknown.len() >= 30 {
            self.catch_up(rules).await;
        }
        if unknown.is_empty() {
            return vec![];
        }
        // Old mail put back in the Inbox (say, un-archived) is not new mail.
        let arrived: Vec<Value> = self
            .details(&unknown)
            .await
            .into_iter()
            .filter(|v| v["internalDate"].as_str().and_then(|d| d.parse::<i64>().ok()).is_some_and(|at| at >= since - 10 * 60 * 1000))
            .filter(|v| !v["labelIds"].as_array().is_some_and(|l| l.iter().any(|x| x == "DRAFT" || x == "SPAM" || x == "TRASH")))
            .collect();
        let ids: Vec<String> = arrived.iter().map(|v| text(&v["id"])).collect();
        // A message a Gmail filter has already filed is announced in the folder it went to.
        let mut fresh: Vec<MessageSummary> = arrived
            .iter()
            .filter_map(|v| {
                let labels: Vec<&str> = v["labelIds"].as_array().map(|a| a.iter().filter_map(|l| l.as_str()).collect()).unwrap_or_default();
                let folder = if labels.contains(&"INBOX") { Some("INBOX") } else { labels.iter().copied().find(|l| l.starts_with("Label_")) };
                folder.map(|f| summary_from(v, f))
            })
            .collect();
        let moved = self.file_by_rules(rules, &mut fresh).await;
        if !ids.is_empty() {
            eprintln!("[gmail] new mail: {} arrived, {} read in full, {} rules, {} moved by a rule", ids.len(), fresh.len(), rules.len(), moved);
        }
        fresh
    }

    pub async fn events(&self, start: &str, end: &str) -> Res<Vec<CalendarEvent>> {
        google_calendar::events(&self.http, &self.token().await?, start, end).await
    }

    pub async fn create_event(&self, event: &NewEvent) -> Res<()> {
        google_calendar::create(&self.http, &self.token().await?, event).await
    }

    pub async fn update_event(&self, id: &str, event: &NewEvent) -> Res<()> {
        google_calendar::update(&self.http, &self.token().await?, id, event).await
    }

    pub async fn delete_event(&self, id: &str) -> Res<()> {
        google_calendar::delete(&self.http, &self.token().await?, id).await
    }

    pub async fn respond_event(&self, id: &str, response: &str) -> Res<()> {
        google_calendar::respond(&self.http, &self.token().await?, id, response).await
    }

    /// Gmail's own id for the draft behind a handle: either "draft:<id>" from
    /// an earlier save, or the id of a message listed in the Drafts folder.
    async fn draft_id(&self, handle: &str) -> Option<String> {
        if let Some(id) = handle.strip_prefix("draft:") {
            return Some(id.to_string());
        }
        let (gid, _) = split_id(handle).ok()?;
        let mut page: Option<String> = None;
        for _ in 0..5 {
            let mut query: Vec<(&str, &str)> = vec![("maxResults", "100"), ("fields", "drafts(id,message/id),nextPageToken")];
            if let Some(t) = page.as_deref() {
                query.push(("pageToken", t));
            }
            let v = self.call(Method::GET, "/drafts", &query, None).await.ok()?;
            if let Some(found) = v["drafts"].as_array().into_iter().flatten().find(|d| d["message"]["id"].as_str() == Some(gid)) {
                return Some(text(&found["id"]));
            }
            page = Some(v["nextPageToken"].as_str()?.to_string());
        }
        None
    }

    /// Keep an unfinished message in Gmail's Drafts. Returns a handle for the next save.
    pub async fn save_draft(&self, out: &Outgoing, existing: Option<&str>) -> Res<String> {
        let raw = draft_mime(&self.cfg.name, &self.cfg.email, out, &format!("tm-{:x}@postie", Utc::now().timestamp_nanos_opt().unwrap_or(0)));
        let mut message = json!({ "raw": URL_SAFE_NO_PAD.encode(raw) });
        if let Some(reply) = &out.reply_to_id {
            // Keep a reply in the conversation it answers.
            if let Ok((gid, _)) = split_id(reply) {
                if let Ok(v) = self.call(Method::GET, &format!("/messages/{gid}"), &[("format", "minimal"), ("fields", "threadId")], None).await {
                    message["threadId"] = v["threadId"].clone();
                }
            }
        }
        let body = json!({ "message": message });
        let known = match existing {
            Some(h) => self.draft_id(h).await,
            None => None,
        };
        if let Some(id) = known {
            if let Ok(v) = self.call(Method::PUT, &format!("/drafts/{id}"), &[], Some(body.clone())).await {
                return Ok(format!("draft:{}", text(&v["id"])));
            }
            // It was deleted somewhere else in the meantime: start a new one.
        }
        let v = self.call(Method::POST, "/drafts", &[], Some(body)).await?;
        Ok(format!("draft:{}", text(&v["id"])))
    }

    pub async fn delete_draft(&self, handle: &str) -> Res<()> {
        match self.draft_id(handle).await {
            Some(id) => self.call(Method::DELETE, &format!("/drafts/{id}"), &[], None).await.map(|_| ()),
            None => Ok(()),
        }
    }

    /// Save a rule as a Gmail filter, so Google applies it even when this app
    /// is closed. Gmail filters can't be edited, so an old one is replaced.
    /// Returns the new filter's id.
    pub async fn sync_filter(&self, rule: &Rule) -> Res<String> {
        if !rule.server_id.is_empty() {
            let _ = self.call(Method::DELETE, &format!("/settings/filters/{}", rule.server_id), &[], None).await;
        }
        if !rule.enabled {
            return Ok(String::new());
        }
        let created = self.call(Method::POST, "/settings/filters", &[], Some(filter_for(rule))).await?;
        Ok(text(&created["id"]))
    }

    pub async fn remove_filter(&self, id: &str) -> Res<()> {
        if id.is_empty() {
            return Ok(());
        }
        self.call(Method::DELETE, &format!("/settings/filters/{id}"), &[], None).await.map(|_| ())
    }

    // Rules for Google accounts are kept by the app itself (see lib.rs).
    pub async fn rules(&self) -> Res<Vec<Rule>> {
        unsupported("Server rules")
    }
    pub async fn save_rule(&self, _rule: Rule) -> Res<Rule> {
        unsupported("Server rules")
    }
    pub async fn delete_rule(&self, _id: &str) -> Res<()> {
        unsupported("Server rules")
    }
    /// Gmail's own "vacation responder", which Google runs whether or not this app is open.
    pub async fn auto_reply(&self) -> Res<AutoReply> {
        let v = self.call(Method::GET, "/settings/vacation", &[], None).await.map_err(needs_new_sign_in)?;
        Ok(AutoReply { enabled: v["enableAutoReply"].as_bool().unwrap_or(false), message: vacation_text(&v) })
    }

    pub async fn set_auto_reply(&self, reply: &AutoReply) -> Res<()> {
        // Everything is sent each time: Gmail replaces the whole setting, so
        // leaving the dates out also clears a start or end set elsewhere.
        let body = json!({
            "enableAutoReply": reply.enabled,
            "responseSubject": "Automatic reply",
            "responseBodyPlainText": reply.message,
            "restrictToContacts": false,
            "restrictToDomain": false,
        });
        self.call(Method::PUT, "/settings/vacation", &[], Some(body)).await.map(|_| ()).map_err(needs_new_sign_in)
    }
}

/// The reply text of Gmail's vacation setting; a reply written with
/// formatting on Gmail's site is shown here as plain text.
fn vacation_text(v: &Value) -> String {
    let plain = v["responseBodyPlainText"].as_str().unwrap_or("");
    if !plain.trim().is_empty() {
        return plain.to_string();
    }
    let html = v["responseBodyHtml"].as_str().unwrap_or("").replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n").replace("</p>", "\n").replace("</div>", "\n");
    let (mut out, mut inside) = (String::new(), false);
    for c in html.chars() {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").trim().to_string()
}

/// A sign-in made before this app asked to manage Gmail settings can't change them.
fn needs_new_sign_in(e: String) -> String {
    if e.contains("403") && e.to_ascii_lowercase().contains("scope") {
        "This Google sign-in was made before Postie asked for permission to change Gmail settings. Choose Add account, then Sign in with Google, and sign in with this address again to allow it. Your rules and settings are kept.".into()
    } else {
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vacation_reply_is_read_as_plain_text() {
        assert_eq!(vacation_text(&json!({ "responseBodyPlainText": "Back on Monday." })), "Back on Monday.");
        assert_eq!(vacation_text(&json!({ "responseBodyHtml": "<div>Away &amp; offline<br>until <b>Monday</b></div>" })), "Away & offline\nuntil Monday");
        assert_eq!(vacation_text(&json!({})), "");
    }

    #[test]
    fn an_old_sign_in_is_explained() {
        assert!(needs_new_sign_in("Gmail returned 403: Request had insufficient authentication scopes.".into()).contains("sign in with this address again"));
        assert_eq!(needs_new_sign_in("Gmail returned 500: oops".into()), "Gmail returned 500: oops");
    }

    fn b64(text: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(text)
    }

    #[test]
    fn listing_entry_becomes_a_summary() {
        let v = json!({
            "id": "18c", "labelIds": ["INBOX", "UNREAD", "STARRED"], "snippet": "Don&#39;t forget &amp; reply", "internalDate": "1798000000000",
            "payload": { "mimeType": "multipart/mixed", "headers": [
                { "name": "From", "value": "=?UTF-8?Q?Tom=C3=A1s_Ferreira?= <tomas@team.example>" },
                { "name": "To", "value": "you@postie.example, Priya Nair <priya@team.example>" },
                { "name": "Subject", "value": "=?UTF-8?B?U2NoZWR1bGUg4pyU?=" }
            ]}
        });
        let s = summary_from(&v, "INBOX");
        assert_eq!(s.id, "18c:INBOX");
        assert_eq!(s.from, Address { name: "Tomás Ferreira".into(), address: "tomas@team.example".into() });
        assert_eq!(s.to.len(), 2);
        assert_eq!(s.to[1].name, "Priya Nair");
        assert_eq!(s.subject, "Schedule ✔");
        assert_eq!(s.preview, "Don't forget & reply");
        assert!(!s.is_read && s.flagged && s.has_attachments);
        assert_eq!(s.received, "2026-12-23T04:26:40Z");
    }

    #[test]
    fn full_message_prefers_html_and_lists_files() {
        let v = json!({ "id": "m1", "labelIds": [], "payload": { "mimeType": "multipart/mixed", "headers": [{ "name": "Cc", "value": "helen@landlord.example" }], "parts": [
            { "partId": "0", "mimeType": "multipart/alternative", "filename": "", "parts": [
                { "partId": "0.0", "mimeType": "text/plain", "filename": "", "body": { "data": b64(b"plain") } },
                { "partId": "0.1", "mimeType": "text/html", "filename": "", "headers": [{ "name": "Content-Type", "value": "text/html; charset=\"ISO-8859-1\"" }], "body": { "data": b64(b"<p>caf\xe9</p>") } }
            ]},
            { "partId": "1", "mimeType": "application/pdf", "filename": "plan.pdf", "body": { "attachmentId": "A1", "size": 2048 } }
        ]}});
        let full = full_from(&v, "INBOX");
        assert_eq!(full.body_html, "<p>café</p>");
        assert_eq!(full.cc[0].address, "helen@landlord.example");
        assert_eq!(full.attachments.len(), 1);
        assert_eq!((full.attachments[0].id.as_str(), full.attachments[0].name.as_str(), full.attachments[0].size), ("1", "plan.pdf", 2048));
        assert!(full.summary.has_attachments);
        assert_eq!(find_part(&v["payload"], "1").unwrap()["body"]["attachmentId"], "A1");
        assert!(find_part(&v["payload"], "0.1").is_none());
    }

    #[test]
    fn plain_text_only_messages_are_escaped() {
        let v = json!({ "id": "m2", "payload": { "mimeType": "text/plain", "filename": "", "body": { "data": b64(b"1 < 2 & so on") } } });
        assert!(full_from(&v, "INBOX").body_html.contains("1 &lt; 2 &amp; so on"));
    }

    #[test]
    fn moves_become_label_changes() {
        assert_eq!(relabel("INBOX", "Label_7"), Some((vec!["Label_7".into()], vec!["INBOX".into()])));
        assert_eq!(relabel("INBOX", "ALL"), Some((vec![], vec!["INBOX".into()])));
        assert_eq!(relabel("Label_7", "ALL"), Some((vec![], vec!["INBOX".into(), "Label_7".into()])));
        assert_eq!(relabel("SENT", "Label_7"), Some((vec!["Label_7".into()], vec![])));
        assert_eq!(relabel("ALL", "INBOX"), Some((vec!["INBOX".into()], vec![])));
        assert_eq!(relabel("INBOX", "TRASH"), None);
        assert_eq!(relabel("INBOX", "deleteditems"), None);
    }

    #[test]
    fn remembered_messages_follow_label_changes() {
        let mut v = json!({ "id": "m", "labelIds": ["INBOX", "UNREAD"] });
        apply_labels(&mut v, &["STARRED".into()], &["UNREAD".into()]);
        assert_eq!(v["labelIds"], json!(["INBOX", "STARRED"]));
        apply_labels(&mut v, &["STARRED".into()], &[]);
        assert_eq!(v["labelIds"], json!(["INBOX", "STARRED"]));
        let s = summary_from(&v, "INBOX");
        assert!(s.is_read && s.flagged);
    }

    #[test]
    fn request_costs_and_rate_limit_replies_are_recognised() {
        assert_eq!(cost(&Method::GET, "/messages/abc"), 5.0);
        assert_eq!(cost(&Method::GET, "/labels/INBOX"), 1.0);
        assert_eq!(cost(&Method::POST, "/labels"), 5.0);
        assert_eq!(cost(&Method::POST, "/messages/send"), 100.0);
        assert!(is_rate_limit(403, "Quota exceeded for quota metric 'Total Query Cost' and limit 'Units per minute per user'"));
        assert!(is_rate_limit(429, ""));
        assert!(!is_rate_limit(403, "Insufficient Permission"));
        assert!(!is_rate_limit(404, "Not Found"));
    }

    #[test]
    fn the_app_paces_itself_once_its_allowance_is_spent() {
        tauri::async_runtime::block_on(async {
            let account = GmailAccount::new(AccountConfig::default(), Client::new(), Clients::default(), String::new(), None);
            let started = Instant::now();
            // A page of 40 messages fits inside the burst and is not held up.
            for _ in 0..40 {
                account.pace(5.0).await;
            }
            assert!(started.elapsed() < Duration::from_millis(100));
            // The next 12 units' worth has to wait for the allowance to refill.
            account.pace(12.0).await;
            let waited = started.elapsed();
            assert!(waited >= Duration::from_millis(80) && waited < Duration::from_millis(600), "waited {waited:?}");
        });
    }

    #[test]
    fn ids_carry_the_folder() {
        assert_eq!(split_id("18c:Label_7").unwrap(), ("18c", "Label_7"));
        assert!(split_id("18c").is_err());
        assert!(split_id(":INBOX").is_err());
    }

    #[test]
    fn a_rule_becomes_a_gmail_filter() {
        let rule = Rule {
            enabled: true,
            sender_contains: vec!["example.com".into(), " billing ".into()],
            subject_contains: vec!["invoice".into()],
            move_to_folder: Some("Label_4".into()),
            mark_read: true,
            flag: true,
            ..Default::default()
        };
        let f = filter_for(&rule);
        assert_eq!(f["criteria"]["query"], r#"from:("example.com" OR "billing") subject:("invoice")"#);
        assert_eq!(f["action"]["addLabelIds"], json!(["Label_4", "STARRED"]));
        assert_eq!(f["action"]["removeLabelIds"], json!(["INBOX", "UNREAD"]));
        let bin = filter_for(&Rule { delete: true, has_attachment: true, move_to_folder: Some("Label_4".into()), ..Default::default() });
        assert_eq!(bin["action"]["addLabelIds"], json!(["TRASH"]));
        assert_eq!(bin["criteria"]["hasAttachment"], json!(true));
    }
}
