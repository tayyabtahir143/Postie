//! Microsoft 365 backend: device-code sign-in and Microsoft Graph mail calls.

use crate::model::*;
use crate::secrets;
use base64::Engine;
use reqwest::{Client, Method};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::Mutex;

const GRAPH: &str = "https://graph.microsoft.com/v1.0";
pub const SCOPES: &str = "offline_access User.Read Mail.ReadWrite Mail.Send MailboxSettings.ReadWrite Calendars.ReadWrite";
const SELECT: &str =
    "id,parentFolderId,subject,from,toRecipients,receivedDateTime,isRead,bodyPreview,hasAttachments,flag,conversationId";
/// Microsoft Graph accepts about 3 MB of attachments in a single request.
const SEND_LIMIT: u64 = 3_000_000;
const WELL_KNOWN: [&str; 6] = ["inbox", "drafts", "sentitems", "archive", "junkemail", "deleteditems"];
const RULES: &str = "/me/mailFolders/inbox/messageRules";

fn enc(s: &str) -> String {
    urlencoding::encode(s).into_owned()
}

fn authority(tenant: &str) -> String {
    format!("https://login.microsoftonline.com/{}/oauth2/v2.0", enc(tenant))
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn oauth_error(v: &Value) -> String {
    let desc = v["error_description"].as_str().unwrap_or("");
    let first_line = desc.lines().next().unwrap_or("");
    format!("Microsoft sign-in failed ({}): {}", s(&v["error"]), first_line)
}

pub struct TokenSet {
    pub access: String,
    pub refresh: String,
    pub expires_in: u64,
}

pub fn token_set(v: &Value) -> Res<TokenSet> {
    let access = s(&v["access_token"]);
    let refresh = s(&v["refresh_token"]);
    if access.is_empty() || refresh.is_empty() {
        return Err("Microsoft did not return the expected tokens.".into());
    }
    Ok(TokenSet { access, refresh, expires_in: v["expires_in"].as_u64().unwrap_or(3600) })
}

pub async fn refresh(http: &Client, client_id: &str, tenant: &str, refresh_token: &str) -> Res<TokenSet> {
    let resp = http
        .post(format!("{}/token", authority(tenant)))
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", client_id),
            ("refresh_token", refresh_token),
            ("scope", SCOPES),
        ])
        .send()
        .await
        .map_err(err)?;
    let ok = resp.status().is_success();
    let v: Value = resp.json().await.map_err(err)?;
    if !ok {
        return Err(oauth_error(&v));
    }
    token_set(&v)
}

struct Tok {
    access: String,
    refresh: String,
    /// Wall-clock time: it keeps counting while the computer sleeps.
    expires_at: std::time::SystemTime,
}

pub struct GraphClient {
    account: String,
    last_poll: std::sync::Mutex<String>,
    /// Ids already reported as new, so a message is never announced twice.
    announced: std::sync::Mutex<std::collections::HashSet<String>>,
    http: Client,
    client_id: String,
    tenant: String,
    token: Mutex<Tok>,
    /// Microsoft allows only four requests to one mailbox at a time; stay under it.
    gate: tokio::sync::Semaphore,
    pub me: Address,
    /// folder id -> well-known name
    well_known: HashMap<String, String>,
}

/// How long to wait before asking again: what the server said (up to 20 s),
/// or a little longer each time.
fn retry_wait(asked_seconds: Option<u64>, attempt: u32) -> Duration {
    match asked_seconds {
        Some(s) => Duration::from_secs(s.clamp(1, 20)),
        None => Duration::from_millis(400 * 2u64.pow(attempt.min(5))),
    }
}

/// The server-side condition for a list filter. The date has to come first:
/// Microsoft only sorts by date when the condition starts with it.
fn filter_clause(filter: &str) -> Option<String> {
    let only = match filter {
        "unread" => "isRead eq false",
        "flagged" => "flag/flagStatus eq 'flagged'",
        "files" => "hasAttachments eq true",
        _ => return None,
    };
    Some(format!("receivedDateTime ge 1900-01-01T00:00:00Z and {only}"))
}

fn address(v: &Value) -> Address {
    let e = &v["emailAddress"];
    Address { name: s(&e["name"]), address: s(&e["address"]) }
}

fn addresses(v: &Value) -> Vec<Address> {
    v.as_array().map(|a| a.iter().map(address).collect()).unwrap_or_default()
}

fn recipients(list: &[String]) -> Value {
    Value::Array(list.iter().map(|a| json!({ "emailAddress": { "address": a } })).collect())
}

fn summary(v: &Value) -> MessageSummary {
    MessageSummary {
        id: s(&v["id"]),
        folder_id: s(&v["parentFolderId"]),
        subject: s(&v["subject"]),
        from: address(&v["from"]),
        to: addresses(&v["toRecipients"]),
        received: s(&v["receivedDateTime"]),
        is_read: v["isRead"].as_bool().unwrap_or(true),
        flagged: v["flag"]["flagStatus"].as_str() == Some("flagged"),
        preview: s(&v["bodyPreview"]),
        has_attachments: v["hasAttachments"].as_bool().unwrap_or(false),
        thread_id: s(&v["conversationId"]),
    }
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().map(s).collect()).unwrap_or_default()
}

pub fn rule_from_graph(v: &Value) -> Rule {
    let known_conditions = ["senderContains", "subjectContains", "recipientContains", "hasAttachments"];
    let known_actions = ["moveToFolder", "markAsRead", "stopProcessingRules", "delete"];
    let has_other = |obj: &Value, known: &[&str]| {
        obj.as_object()
            .map(|o| o.iter().any(|(k, val)| !known.contains(&k.as_str()) && !val.is_null()))
            .unwrap_or(false)
    };
    let c = &v["conditions"];
    let a = &v["actions"];
    Rule {
        id: s(&v["id"]),
        name: s(&v["displayName"]),
        enabled: v["isEnabled"].as_bool().unwrap_or(false),
        sender_contains: strings(&c["senderContains"]),
        subject_contains: strings(&c["subjectContains"]),
        move_to_folder: a["moveToFolder"].as_str().map(String::from),
        mark_read: a["markAsRead"].as_bool().unwrap_or(false),
        stop_processing: a["stopProcessingRules"].as_bool().unwrap_or(false),
        extra: has_other(c, &known_conditions) || has_other(a, &known_actions) || !v["exceptions"].is_null(),
        recipient_contains: strings(&c["recipientContains"]),
        has_attachment: c["hasAttachments"].as_bool().unwrap_or(false),
        match_any: false,
        // Microsoft's rules have no "flag" action.
        flag: false,
        delete: a["delete"].as_bool().unwrap_or(false),
        server_id: String::new(),
    }
}

pub fn rule_to_graph(rule: &Rule) -> Value {
    let clean = |list: &[String]| -> Vec<String> {
        list.iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect()
    };
    let mut conditions = serde_json::Map::new();
    let sender = clean(&rule.sender_contains);
    let subject = clean(&rule.subject_contains);
    if !sender.is_empty() {
        conditions.insert("senderContains".into(), json!(sender));
    }
    if !subject.is_empty() {
        conditions.insert("subjectContains".into(), json!(subject));
    }
    let recipient = clean(&rule.recipient_contains);
    if !recipient.is_empty() {
        conditions.insert("recipientContains".into(), json!(recipient));
    }
    if rule.has_attachment {
        conditions.insert("hasAttachments".into(), json!(true));
    }
    let mut actions = serde_json::Map::new();
    if rule.delete {
        actions.insert("delete".into(), json!(true));
    }
    if let Some(folder) = rule.move_to_folder.as_deref().filter(|f| !f.is_empty()) {
        actions.insert("moveToFolder".into(), json!(folder));
    }
    if rule.mark_read {
        actions.insert("markAsRead".into(), json!(true));
    }
    actions.insert("stopProcessingRules".into(), json!(rule.stop_processing));
    json!({
        "displayName": rule.name.trim(),
        "isEnabled": rule.enabled,
        "conditions": conditions,
        "actions": actions,
    })
}

impl GraphClient {
    pub async fn connect(http: Client, account: String, client_id: String, tenant: String, t: TokenSet) -> Res<Self> {
        let mut c = GraphClient {
            account,
            last_poll: std::sync::Mutex::new(now_iso()),
            announced: Default::default(),
            http,
            client_id,
            tenant,
            token: Mutex::new(Tok {
                access: t.access,
                refresh: t.refresh,
                expires_at: std::time::SystemTime::now() + Duration::from_secs(t.expires_in),
            }),
            gate: tokio::sync::Semaphore::new(3),
            me: Address::default(),
            well_known: HashMap::new(),
        };
        let me = c.call(Method::GET, "/me?$select=displayName,mail,userPrincipalName", None).await?;
        let mail = me["mail"].as_str().filter(|m| !m.is_empty()).unwrap_or(me["userPrincipalName"].as_str().unwrap_or(""));
        c.me = Address { name: s(&me["displayName"]), address: mail.to_string() };
        for name in WELL_KNOWN {
            // Not every mailbox has every folder (archive is optional).
            if let Ok(v) = c.call(Method::GET, &format!("/me/mailFolders/{name}?$select=id"), None).await {
                c.well_known.insert(s(&v["id"]), name.to_string());
            }
        }
        Ok(c)
    }

    pub async fn current_refresh_token(&self) -> String {
        self.token.lock().await.refresh.clone()
    }

    async fn access(&self) -> Res<String> {
        let mut t = self.token.lock().await;
        if t.expires_at <= std::time::SystemTime::now() + Duration::from_secs(60) {
            let n = refresh(&self.http, &self.client_id, &self.tenant, &t.refresh).await?;
            t.access = n.access;
            t.refresh = n.refresh;
            t.expires_at = std::time::SystemTime::now() + Duration::from_secs(n.expires_in);
            let _ = secrets::save(self.account.clone(), t.refresh.clone()).await;
        }
        Ok(t.access.clone())
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Res<Value> {
        let _turn = self.gate.acquire().await.map_err(err)?;
        let mut tries = 0;
        let (status, text) = loop {
            let token = self.access().await?;
            let mut rq = self.http.request(method.clone(), format!("{GRAPH}{path}")).bearer_auth(token);
            if let Some(b) = &body {
                rq = rq.json(b);
            }
            let resp = rq.send().await.map_err(err)?;
            let status = resp.status();
            // "Too many requests" and "busy" are passing: wait as long as asked, then try again.
            if matches!(status.as_u16(), 429 | 503 | 504) && tries < 5 {
                tries += 1;
                let asked = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
                let wait = retry_wait(asked, tries);
                eprintln!("[graph] {} from Microsoft, trying again in {} ms", status.as_u16(), wait.as_millis());
                tokio::time::sleep(wait).await;
                continue;
            }
            break (status, resp.text().await.map_err(err)?);
        };
        if !status.is_success() {
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            let msg = v["error"]["message"].as_str().unwrap_or(&text).to_string();
            return Err(format!("Microsoft 365 returned {}: {}", status.as_u16(), msg));
        }
        if text.trim().is_empty() {
            Ok(Value::Null)
        } else {
            serde_json::from_str(&text).map_err(err)
        }
    }

    /// The whole message exactly as it was delivered, for saving as a file.
    pub async fn raw(&self, id: &str) -> Res<Vec<u8>> {
        let _turn = self.gate.acquire().await.map_err(err)?;
        let token = self.access().await?;
        let resp = self.http.get(format!("{GRAPH}/me/messages/{}/$value", enc(id))).bearer_auth(token).send().await.map_err(err)?;
        if !resp.status().is_success() {
            return Err(format!("Microsoft 365 returned {} for that message.", resp.status().as_u16()));
        }
        Ok(resp.bytes().await.map_err(err)?.to_vec())
    }

    /// Add a message from a file to `folder`. Microsoft only takes a whole
    /// mail file as a draft, so the message is rebuilt from its parts and
    /// marked as received mail with its own date.
    pub async fn import(&self, folder: &str, raw: &[u8], read: bool, flagged: bool) -> Res<()> {
        /// The most Microsoft takes in one ordinary request.
        const SMALL: usize = 3_000_000;
        /// Larger files go up in pieces of this size (a multiple of 320 KiB).
        const PIECE: usize = 3_276_800;
        let people = |list: Vec<Address>| -> Vec<Value> { list.into_iter().filter(|p| !p.address.is_empty()).map(|p| json!({ "emailAddress": { "name": p.name, "address": p.address } })).collect() };
        let (message, files) = {
            let msg = mail_parser::MessageParser::default().parse(raw).ok_or("This message couldn't be read.")?;
            let (kind, content) = match msg.body_html(0) {
                Some(html) => ("html", html.into_owned()),
                None => ("text", msg.body_text(0).map(|t| t.into_owned()).unwrap_or_default()),
            };
            let mut props = vec![json!({ "id": "Integer 0x0E07", "value": "1" })];
            if let Some(when) = msg.date().map(|d| d.to_rfc3339()).and_then(|d| chrono::DateTime::parse_from_rfc3339(&d).ok()) {
                let stamp = when.with_timezone(&chrono::Utc).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                props.push(json!({ "id": "SystemTime 0x0E06", "value": stamp }));
                props.push(json!({ "id": "SystemTime 0x0039", "value": stamp }));
            }
            let mut message = json!({
                "subject": msg.subject().unwrap_or(""),
                "body": { "contentType": kind, "content": content },
                "toRecipients": people(crate::imap_backend::addresses(msg.to())),
                "ccRecipients": people(crate::imap_backend::addresses(msg.cc())),
                "bccRecipients": people(crate::imap_backend::addresses(msg.bcc())),
                "isRead": read,
                "singleValueExtendedProperties": props,
            });
            if let Some(from) = people(crate::imap_backend::addresses(msg.from())).into_iter().next() {
                message["from"] = from.clone();
                message["sender"] = from;
            }
            if let Some(id) = msg.message_id() {
                message["internetMessageId"] = json!(format!("<{id}>"));
            }
            if flagged {
                message["flag"] = json!({ "flagStatus": "flagged" });
            }
            let files: Vec<(String, String, Option<String>, Vec<u8>)> = msg
                .attachments()
                .map(|p| {
                    let mime = p.content_type().map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream"))).unwrap_or_else(|| "application/octet-stream".into());
                    (p.attachment_name().unwrap_or("attachment").to_string(), mime, p.content_id().map(|c| c.trim_matches(['<', '>']).to_string()), p.decoded().into_owned())
                })
                .collect();
            (message, files)
        };
        let made = self.call(Method::POST, &format!("/me/mailFolders/{}/messages", enc(folder)), Some(message)).await?;
        let id = made["id"].as_str().ok_or("Microsoft 365 didn't confirm the new message.")?.to_string();
        let attach = async {
            for (name, mime, cid, bytes) in &files {
                if bytes.len() <= SMALL {
                    let mut file = json!({ "@odata.type": "#microsoft.graph.fileAttachment", "name": name, "contentType": mime, "contentBytes": base64::engine::general_purpose::STANDARD.encode(bytes) });
                    if let Some(cid) = cid {
                        file["contentId"] = json!(cid);
                        file["isInline"] = json!(true);
                    }
                    self.call(Method::POST, &format!("/me/messages/{}/attachments", enc(&id)), Some(file)).await?;
                    continue;
                }
                let item = json!({ "AttachmentItem": { "attachmentType": "file", "name": name, "size": bytes.len(), "contentType": mime } });
                let session = self.call(Method::POST, &format!("/me/messages/{}/attachments/createUploadSession", enc(&id)), Some(item)).await?;
                let url = session["uploadUrl"].as_str().ok_or("Microsoft 365 didn't open an upload for a large file.")?;
                for (n, piece) in bytes.chunks(PIECE).enumerate() {
                    let start = n * PIECE;
                    let range = format!("bytes {}-{}/{}", start, start + piece.len() - 1, bytes.len());
                    let resp = self.http.put(url).header("Content-Range", range).header("Content-Type", "application/octet-stream").body(piece.to_vec()).send().await.map_err(err)?;
                    if !resp.status().is_success() {
                        return Err(format!("Microsoft 365 returned {} while a large file was going up.", resp.status().as_u16()));
                    }
                }
            }
            Ok(())
        };
        let done: Res<()> = attach.await;
        if done.is_err() {
            // Half a message is worse than none.
            let _ = self.call(Method::DELETE, &format!("/me/messages/{}", enc(&id)), None).await;
        }
        done
    }

    pub fn well_known(&self, folder_id: &str) -> Option<String> {
        self.well_known.get(folder_id).cloned()
    }

    pub fn inbox_id(&self) -> Res<String> {
        self.well_known
            .iter()
            .find(|(_, name)| name.as_str() == "inbox")
            .map(|(id, _)| id.clone())
            .ok_or_else(|| "Inbox not found.".to_string())
    }

    fn folder(&self, v: &Value, depth: u8, parent: Option<String>) -> Folder {
        let id = s(&v["id"]);
        Folder {
            well_known: self.well_known(&id),
            id,
            name: s(&v["displayName"]),
            parent_id: parent,
            depth,
            unread: v["unreadItemCount"].as_u64().unwrap_or(0) as u32,
            total: v["totalItemCount"].as_u64().unwrap_or(0) as u32,
        }
    }

    pub async fn folders(&self) -> Res<Vec<Folder>> {
        let v = self.call(Method::GET, "/me/mailFolders?$top=100&$expand=childFolders", None).await?;
        let rank = |f: &Folder| {
            f.well_known
                .as_deref()
                .and_then(|w| WELL_KNOWN.iter().position(|k| *k == w))
                .unwrap_or(WELL_KNOWN.len())
        };
        let mut top: Vec<(Folder, Vec<Folder>)> = v["value"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|f| {
                        let parent = self.folder(f, 0, None);
                        let mut kids: Vec<Folder> = f["childFolders"]
                            .as_array()
                            .map(|c| c.iter().map(|k| self.folder(k, 1, Some(parent.id.clone()))).collect())
                            .unwrap_or_default();
                        kids.sort_by_key(|k| k.name.to_lowercase());
                        (parent, kids)
                    })
                    .collect()
            })
            .unwrap_or_default();
        top.sort_by_key(|(f, _)| (rank(f), f.name.to_lowercase()));
        Ok(top.into_iter().flat_map(|(f, kids)| std::iter::once(f).chain(kids)).collect())
    }

    pub async fn folder_counts(&self) -> Res<Vec<Folder>> {
        self.folders().await
    }

    pub async fn create_folder(&self, name: &str, parent: Option<&str>) -> Res<()> {
        let path = match parent {
            Some(p) => format!("/me/mailFolders/{}/childFolders", enc(p)),
            None => "/me/mailFolders".to_string(),
        };
        self.call(Method::POST, &path, Some(json!({ "displayName": name }))).await.map(|_| ())
    }

    pub async fn delete_folder(&self, id: &str) -> Res<()> {
        self.call(Method::DELETE, &format!("/me/mailFolders/{}", enc(id)), None).await.map(|_| ())
    }

    pub async fn messages(&self, folder: &str, top: u32, skip: u32) -> Res<Vec<MessageSummary>> {
        let path = format!(
            "/me/mailFolders/{}/messages?$top={top}&$skip={skip}&$orderby=receivedDateTime%20desc&$select={SELECT}",
            enc(folder)
        );
        let v = self.call(Method::GET, &path, None).await?;
        Ok(v["value"].as_array().map(|a| a.iter().map(summary).collect()).unwrap_or_default())
    }

    /// One page of a folder's unread, flagged or with-files messages, picked
    /// out by the server so old ones are found without loading everything.
    pub async fn messages_where(&self, folder: &str, filter: &str, top: u32, skip: u32) -> Res<Option<Vec<MessageSummary>>> {
        let Some(only) = filter_clause(filter) else { return Ok(None) };
        let path = format!(
            "/me/mailFolders/{}/messages?$top={top}&$skip={skip}&$filter={}&$orderby=receivedDateTime%20desc&$select={SELECT}",
            enc(folder),
            enc(&only)
        );
        let v = self.call(Method::GET, &path, None).await?;
        Ok(Some(v["value"].as_array().map(|a| a.iter().map(summary).collect()).unwrap_or_default()))
    }

    pub async fn message(&self, id: &str) -> Res<MessageFull> {
        let path = format!("/me/messages/{}?$select={SELECT},ccRecipients,replyTo,body,internetMessageHeaders", enc(id));
        let v = self.call(Method::GET, &path, None).await?;
        let content = s(&v["body"]["content"]);
        let mut body_html = if v["body"]["contentType"].as_str().unwrap_or("").eq_ignore_ascii_case("html") {
            content
        } else {
            format!("<pre style=\"white-space:pre-wrap;font-family:inherit\">{}</pre>", escape_html(&content))
        };
        let mut attachments = vec![];
        if v["hasAttachments"].as_bool().unwrap_or(false) {
            let path = format!("/me/messages/{}/attachments?$select=id,name,contentType,size,isInline", enc(id));
            if let Ok(a) = self.call(Method::GET, &path, None).await {
                attachments = a["value"]
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .filter(|x| !x["isInline"].as_bool().unwrap_or(false))
                            .map(|x| AttachmentInfo {
                                id: s(&x["id"]),
                                name: s(&x["name"]),
                                content_type: s(&x["contentType"]),
                                size: x["size"].as_u64().unwrap_or(0),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
            }
        }
        if body_html.contains("cid:") {
            // Small pictures inside the text come with their contents.
            let path = format!("/me/messages/{}/attachments", enc(id));
            if let Ok(a) = self.call(Method::GET, &path, None).await {
                for x in a["value"].as_array().into_iter().flatten().filter(|x| x["isInline"].as_bool().unwrap_or(false)).take(20) {
                    use base64::Engine;
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(x["contentBytes"].as_str().unwrap_or("")) {
                        embed_inline(&mut body_html, x["contentId"].as_str().unwrap_or(""), x["contentType"].as_str().unwrap_or(""), &bytes);
                    }
                }
            }
        }
        let summary = summary(&v);
        let auth = v["internetMessageHeaders"]
            .as_array()
            .and_then(|h| h.iter().find(|x| x["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case("Authentication-Results"))))
            .and_then(|x| x["value"].as_str())
            .unwrap_or("");
        let reply_to = addresses(&v["replyTo"]).into_iter().next().map(|a| a.address).unwrap_or_default();
        let warnings = sender_warnings(&summary.from, &reply_to, auth);
        let head = |name: &str| {
            v["internetMessageHeaders"]
                .as_array()
                .and_then(|h| h.iter().find(|x| x["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))))
                .and_then(|x| x["value"].as_str())
                .unwrap_or("")
        };
        let unsubscribe = parse_unsubscribe(head("List-Unsubscribe"), head("List-Unsubscribe-Post"));
        Ok(MessageFull { summary, cc: addresses(&v["ccRecipients"]), body_html, attachments, warnings, unsubscribe })
    }

    pub async fn send(&self, out: &Outgoing) -> Res<()> {
        let (body_html, pictures) = lift_inline_pictures(&out.body_html);
        let mut files: Vec<Value> = read_attachments(&out.attachments, SEND_LIMIT)?
            .into_iter()
            .map(|f| {
                json!({
                    "@odata.type": "#microsoft.graph.fileAttachment",
                    "name": f.name,
                    "contentType": f.content_type,
                    "contentBytes": base64::engine::general_purpose::STANDARD.encode(f.bytes),
                })
            })
            .collect();
        for p in pictures {
            files.push(json!({
                "@odata.type": "#microsoft.graph.fileAttachment",
                "name": p.cid.split('@').next().unwrap_or("picture"),
                "contentType": p.content_type,
                "contentBytes": base64::engine::general_purpose::STANDARD.encode(p.bytes),
                "contentId": p.cid,
                "isInline": true,
            }));
        }
        let mut message = json!({
            "subject": out.subject,
            "body": { "contentType": "HTML", "content": body_html },
            "toRecipients": recipients(&out.to),
            "ccRecipients": recipients(&out.cc),
            "importance": if out.important { "high" } else { "normal" },
            "isReadReceiptRequested": out.request_receipt,
        });
        if !files.is_empty() {
            message["attachments"] = Value::Array(files);
        }
        // Replying or forwarding through the original keeps the conversation
        // threaded, and a forward carries the original's attachments.
        let (path, body) = if let Some(id) = &out.reply_to_id {
            (format!("/me/messages/{}/reply", enc(id)), json!({ "message": message }))
        } else if let Some(id) = &out.forward_of_id {
            let to = message["toRecipients"].take();
            (format!("/me/messages/{}/forward", enc(id)), json!({ "message": message, "toRecipients": to }))
        } else {
            ("/me/sendMail".to_string(), json!({ "message": message, "saveToSentItems": true }))
        };
        self.call(Method::POST, &path, Some(body)).await.map(|_| ())
    }

    pub async fn search(&self, folder: &str, query: &str) -> Res<Vec<MessageSummary>> {
        let path = format!(
            "/me/mailFolders/{}/messages?$search=%22{}%22&$top=50&$select={SELECT}",
            enc(folder),
            enc(&query.replace('"', " "))
        );
        let v = self.call(Method::GET, &path, None).await?;
        Ok(v["value"].as_array().map(|a| a.iter().map(summary).collect()).unwrap_or_default())
    }

    pub async fn set_flag(&self, id: &str, on: bool) -> Res<()> {
        let status = if on { "flagged" } else { "notFlagged" };
        self.call(Method::PATCH, &format!("/me/messages/{}", enc(id)), Some(json!({ "flag": { "flagStatus": status } })))
            .await
            .map(|_| ())
    }

    pub async fn attachment(&self, id: &str, attachment: &str) -> Res<(String, Vec<u8>)> {
        let v = self
            .call(Method::GET, &format!("/me/messages/{}/attachments/{}", enc(id), enc(attachment)), None)
            .await?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(v["contentBytes"].as_str().ok_or("This kind of attachment can't be saved yet.")?)
            .map_err(err)?;
        Ok((s(&v["name"]), bytes))
    }

    pub async fn events(&self, start: &str, end: &str) -> Res<Vec<CalendarEvent>> {
        let path = format!(
            "/me/calendarView?startDateTime={}&endDateTime={}&$orderby=start/dateTime&$top=200&$select=id,subject,start,end,isAllDay,location,organizer,attendees,responseStatus,bodyPreview,isOrganizer,onlineMeeting,onlineMeetingUrl",
            enc(start),
            enc(end)
        );
        let v = self.call(Method::GET, &path, None).await?;
        // Graph returns these times in UTC without a zone marker.
        let utc = |t: &Value| format!("{}Z", t["dateTime"].as_str().unwrap_or("").chars().take(19).collect::<String>());
        Ok(v["value"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|e| CalendarEvent {
                        id: s(&e["id"]),
                        subject: s(&e["subject"]),
                        start: utc(&e["start"]),
                        end: utc(&e["end"]),
                        all_day: e["isAllDay"].as_bool().unwrap_or(false),
                        location: s(&e["location"]["displayName"]),
                        organizer: s(&e["organizer"]["emailAddress"]["name"]),
                        notes: s(&e["bodyPreview"]),
                        attendees: e["attendees"].as_array().map(|a| a.iter().map(|x| s(&x["emailAddress"]["address"])).filter(|x| !x.is_empty()).collect()).unwrap_or_default(),
                        my_response: match e["responseStatus"]["response"].as_str() {
                            _ if e["isOrganizer"].as_bool() == Some(true) => "",
                            Some("accepted") => "accepted",
                            Some("declined") => "declined",
                            Some("tentativelyAccepted") => "tentative",
                            Some("notResponded") => "waiting",
                            _ => "",
                        }
                        .to_string(),
                        join_url: meeting_link(
                            &[e["onlineMeeting"]["joinUrl"].as_str().unwrap_or(""), e["onlineMeetingUrl"].as_str().unwrap_or("")],
                            &[e["location"]["displayName"].as_str().unwrap_or(""), e["bodyPreview"].as_str().unwrap_or("")],
                        ),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn event_body(e: &NewEvent) -> Value {
        let strip = |t: &str| t.trim_end_matches('Z').to_string();
        let attendees: Vec<Value> = e
            .attendees
            .iter()
            .map(|a| json!({ "emailAddress": { "address": a }, "type": "required" }))
            .collect();
        json!({
            "subject": e.subject,
            "start": { "dateTime": strip(&e.start), "timeZone": "UTC" },
            "end": { "dateTime": strip(&e.end), "timeZone": "UTC" },
            "location": { "displayName": e.location },
            "attendees": attendees,
            "body": { "contentType": "text", "content": e.notes },
        })
    }

    pub async fn create_event(&self, e: &NewEvent) -> Res<()> {
        self.call(Method::POST, "/me/events", Some(Self::event_body(e))).await.map(|_| ())
    }

    pub async fn update_event(&self, id: &str, e: &NewEvent) -> Res<()> {
        self.call(Method::PATCH, &format!("/me/events/{}", enc(id)), Some(Self::event_body(e))).await.map(|_| ())
    }

    pub async fn delete_event(&self, id: &str) -> Res<()> {
        self.call(Method::DELETE, &format!("/me/events/{}", enc(id)), None).await.map(|_| ())
    }

    pub async fn respond_event(&self, id: &str, response: &str) -> Res<()> {
        let action = match response {
            "accepted" => "accept",
            "declined" => "decline",
            _ => "tentativelyAccept",
        };
        self.call(Method::POST, &format!("/me/events/{}/{action}", enc(id)), Some(json!({ "sendResponse": true }))).await.map(|_| ())
    }

    pub async fn auto_reply(&self) -> Res<AutoReply> {
        let v = self.call(Method::GET, "/me/mailboxSettings/automaticRepliesSetting", None).await?;
        Ok(AutoReply {
            enabled: v["status"].as_str().is_some_and(|st| st != "disabled"),
            message: s(&v["internalReplyMessage"]),
        })
    }

    pub async fn set_auto_reply(&self, reply: &AutoReply) -> Res<()> {
        let body = json!({ "automaticRepliesSetting": {
            "status": if reply.enabled { "alwaysEnabled" } else { "disabled" },
            "internalReplyMessage": reply.message,
            "externalReplyMessage": reply.message,
            "externalAudience": "all",
        }});
        self.call(Method::PATCH, "/me/mailboxSettings", Some(body)).await.map(|_| ())
    }

    /// Moving gives the message a new id, which is returned.
    pub async fn move_message(&self, id: &str, dest: &str) -> Res<String> {
        let v = self
            .call(Method::POST, &format!("/me/messages/{}/move", enc(id)), Some(json!({ "destinationId": dest })))
            .await?;
        Ok(s(&v["id"]))
    }

    pub async fn set_read(&self, id: &str, read: bool) -> Res<()> {
        self.call(Method::PATCH, &format!("/me/messages/{}", enc(id)), Some(json!({ "isRead": read })))
            .await
            .map(|_| ())
    }

    /// Keep an unfinished message in the mailbox's Drafts. Returns its id.
    pub async fn save_draft(&self, out: &Outgoing, existing: Option<&str>) -> Res<String> {
        let body = json!({
            "subject": out.subject,
            "body": { "contentType": "HTML", "content": out.body_html },
            "toRecipients": recipients(&out.to),
            "ccRecipients": recipients(&out.cc),
        });
        if let Some(id) = existing {
            if let Ok(v) = self.call(Method::PATCH, &format!("/me/messages/{}", enc(id)), Some(body.clone())).await {
                return Ok(s(&v["id"]));
            }
        }
        let v = self.call(Method::POST, "/me/messages", Some(body)).await?;
        Ok(s(&v["id"]))
    }

    pub async fn delete_draft(&self, id: &str) -> Res<()> {
        self.call(Method::DELETE, &format!("/me/messages/{}", enc(id)), None).await.map(|_| ())
    }

    pub async fn delete_message(&self, id: &str, permanent: bool) -> Res<()> {
        if permanent {
            self.call(Method::DELETE, &format!("/me/messages/{}", enc(id)), None).await.map(|_| ())
        } else {
            self.move_message(id, "deleteditems").await.map(|_| ())
        }
    }

    pub async fn rules(&self) -> Res<Vec<Rule>> {
        let v = self.call(Method::GET, RULES, None).await?;
        Ok(v["value"].as_array().map(|a| a.iter().map(rule_from_graph).collect()).unwrap_or_default())
    }

    pub async fn save_rule(&self, rule: Rule) -> Res<Rule> {
        let mut body = rule_to_graph(&rule);
        let v = if rule.id.is_empty() {
            let next = self.rules().await?.len() as u64 + 1;
            body["sequence"] = json!(next);
            self.call(Method::POST, RULES, Some(body)).await?
        } else {
            self.call(Method::PATCH, &format!("{RULES}/{}", enc(&rule.id)), Some(body)).await?
        };
        Ok(rule_from_graph(&v))
    }

    pub async fn delete_rule(&self, id: &str) -> Res<()> {
        self.call(Method::DELETE, &format!("{RULES}/{}", enc(id)), None).await.map(|_| ())
    }

    /// Mail received since the last check, across all folders. Rules run on
    /// the server for these accounts, so `_rules` is not used.
    pub async fn poll(&self, _rules: &[Rule]) -> Vec<MessageSummary> {
        let since = self.last_poll.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let path = format!(
            "/me/messages?$filter=receivedDateTime%20gt%20{}&$orderby=receivedDateTime%20desc&$top=25&$select={SELECT},isDraft",
            enc(&since)
        );
        let Ok(v) = self.call(Method::GET, &path, None).await else { return vec![] };
        let found: Vec<MessageSummary> = v["value"]
            .as_array()
            .map(|a| a.iter().filter(|m| !m["isDraft"].as_bool().unwrap_or(false)).map(summary).collect())
            .unwrap_or_default();
        // The server keeps times to a fraction of a second but reports whole
        // seconds, so "later than the last one" can return the last one again.
        let new = not_yet_announced(&mut self.announced.lock().unwrap_or_else(|e| e.into_inner()), found);
        if let Some(latest) = new.iter().map(|m| m.received.clone()).max() {
            *self.last_poll.lock().unwrap_or_else(|e| e.into_inner()) = latest;
        }
        new
    }
}

/// Keeps only messages not reported before, and remembers them.
fn not_yet_announced(seen: &mut std::collections::HashSet<String>, found: Vec<MessageSummary>) -> Vec<MessageSummary> {
    if seen.len() > 5000 {
        seen.clear();
        seen.extend(found.iter().map(|m| m.id.clone()));
        return vec![];
    }
    found.into_iter().filter(|m| seen.insert(m.id.clone())).collect()
}

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    #[test]
    fn a_message_is_reported_as_new_only_once() {
        let mut seen = std::collections::HashSet::new();
        let m = |id: &str| MessageSummary { id: id.into(), ..Default::default() };
        assert_eq!(not_yet_announced(&mut seen, vec![m("a")]).len(), 1);
        assert_eq!(not_yet_announced(&mut seen, vec![m("a")]).len(), 0);
        let both = not_yet_announced(&mut seen, vec![m("b"), m("a")]);
        assert_eq!(both.len(), 1);
        assert_eq!(both[0].id, "b");
    }

    #[test]
    fn list_filters_lead_with_the_date() {
        assert_eq!(filter_clause("unread").unwrap(), "receivedDateTime ge 1900-01-01T00:00:00Z and isRead eq false");
        assert!(filter_clause("flagged").unwrap().ends_with("flag/flagStatus eq 'flagged'"));
        assert!(filter_clause("all").is_none());
    }

    #[test]
    fn waits_as_asked_within_reason_or_backs_off() {
        assert_eq!(retry_wait(Some(3), 1), Duration::from_secs(3));
        assert_eq!(retry_wait(Some(600), 1), Duration::from_secs(20));
        assert_eq!(retry_wait(Some(0), 1), Duration::from_secs(1));
        assert_eq!(retry_wait(None, 1), Duration::from_millis(800));
        assert!(retry_wait(None, 3) > retry_wait(None, 2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_round_trips_through_graph_shape() {
        let rule = Rule {
            name: " Alerts ".into(),
            enabled: true,
            sender_contains: vec!["monitoring.example".into(), " ".into()],
            move_to_folder: Some("folder-1".into()),
            mark_read: true,
            stop_processing: true,
            ..Default::default()
        };
        let g = rule_to_graph(&rule);
        assert_eq!(g["displayName"], "Alerts");
        assert_eq!(g["conditions"]["senderContains"], json!(["monitoring.example"]));
        assert!(g["conditions"].get("subjectContains").is_none());
        assert_eq!(g["actions"]["moveToFolder"], "folder-1");

        let mut stored = g.clone();
        stored["id"] = json!("abc");
        let back = rule_from_graph(&stored);
        assert_eq!(back.id, "abc");
        assert_eq!(back.sender_contains, vec!["monitoring.example"]);
        assert_eq!(back.move_to_folder.as_deref(), Some("folder-1"));
        assert!(back.mark_read && back.stop_processing && !back.extra);
    }

    #[test]
    fn rules_with_unknown_parts_are_flagged() {
        let v = json!({
            "id": "x", "displayName": "From boss", "isEnabled": true,
            "conditions": { "fromAddresses": [{ "emailAddress": { "address": "b@x.example" } }] },
            "actions": { "markAsRead": true }
        });
        assert!(rule_from_graph(&v).extra);
    }

    #[test]
    fn plain_text_is_escaped() {
        assert_eq!(escape_html("<b>&"), "&lt;b&gt;&amp;");
    }
}
