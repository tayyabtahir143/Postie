use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub type Res<T> = Result<T, String>;

pub fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

pub fn unsupported<T>(what: &str) -> Res<T> {
    Err(format!("{what} isn't available for this type of account."))
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Address {
    pub name: String,
    pub address: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub depth: u8,
    pub unread: u32,
    pub total: u32,
    /// inbox, drafts, sentitems, archive, junkemail, deleteditems
    pub well_known: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MessageSummary {
    pub id: String,
    pub folder_id: String,
    pub subject: String,
    pub from: Address,
    pub to: Vec<Address>,
    pub received: String,
    pub is_read: bool,
    pub flagged: bool,
    pub preview: String,
    pub has_attachments: bool,
    /// Messages that belong to one conversation share this.
    pub thread_id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct AttachmentInfo {
    pub id: String,
    pub name: String,
    pub content_type: String,
    pub size: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MessageFull {
    #[serde(flatten)]
    pub summary: MessageSummary,
    pub cc: Vec<Address>,
    pub body_html: String,
    pub attachments: Vec<AttachmentInfo>,
    /// Reasons to be careful with this message (possible forgery and the like).
    pub warnings: Vec<String>,
    /// How to leave the mailing list this came from, when the sender says how.
    pub unsubscribe: Option<Unsubscribe>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Unsubscribe {
    /// A web address to visit, or to tell directly when `one_click` is set.
    pub url: String,
    /// An address to email instead.
    pub mailto: String,
    /// The sender accepts a direct request, with no web page to click through.
    pub one_click: bool,
}

/// Read a message's List-Unsubscribe headers.
pub fn parse_unsubscribe(list: &str, post: &str) -> Option<Unsubscribe> {
    let mut out = Unsubscribe::default();
    for part in list.split(',') {
        let link = part.trim().trim_start_matches('<').trim_end_matches('>').trim();
        if link.to_ascii_lowercase().starts_with("https://") && out.url.is_empty() {
            out.url = link.to_string();
        } else if link.to_ascii_lowercase().starts_with("mailto:") && out.mailto.is_empty() {
            out.mailto = link[7..].to_string();
        }
    }
    out.one_click = !out.url.is_empty() && post.to_ascii_lowercase().contains("one-click");
    (!out.url.is_empty() || !out.mailto.is_empty()).then_some(out)
}

/// A picture placed inside the text of a message being sent.
pub struct InlinePicture {
    pub cid: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// Pictures pasted into a message arrive embedded in its HTML, which many
/// mail apps refuse to show. Lift them out as proper inline attachments and
/// point the HTML at them instead.
pub fn lift_inline_pictures(html: &str) -> (String, Vec<InlinePicture>) {
    use base64::Engine;
    let mut out = String::with_capacity(html.len());
    let mut pictures = vec![];
    let mut rest = html;
    while let Some(at) = rest.find("src=\"data:image/") {
        let start = at + 5;
        let Some(len) = rest[start..].find('"') else { break };
        let uri = &rest[start..start + len];
        let decoded = uri.split_once(";base64,").and_then(|(head, data)| {
            let mime = head.trim_start_matches("data:").to_string();
            base64::engine::general_purpose::STANDARD.decode(data.trim()).ok().map(|bytes| (mime, bytes))
        });
        out.push_str(&rest[..start]);
        match decoded {
            Some((mime, bytes)) if !mime.contains("svg") => {
                let cid = format!("picture{}@postie", pictures.len() + 1);
                out.push_str(&format!("cid:{cid}"));
                pictures.push(InlinePicture { cid, content_type: mime, bytes });
            }
            _ => out.push_str(uri),
        }
        rest = &rest[start + len..];
    }
    out.push_str(rest);
    (out, pictures)
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub sender_contains: Vec<String>,
    pub subject_contains: Vec<String>,
    pub move_to_folder: Option<String>,
    pub mark_read: bool,
    pub stop_processing: bool,
    /// The rule has conditions or actions set elsewhere that this app does not edit.
    pub extra: bool,
    /// Matches when any "To" address contains one of these.
    pub recipient_contains: Vec<String>,
    /// Matches only messages with files attached.
    pub has_attachment: bool,
    /// One filled-in condition is enough (otherwise all of them must match).
    pub match_any: bool,
    pub flag: bool,
    /// Send matching mail to the bin.
    pub delete: bool,
    /// The matching filter kept by the mail service itself (Gmail), when there is one.
    pub server_id: String,
}

/// A named block of text: used for both signatures and message templates.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Snippet {
    pub id: String,
    pub name: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Prefs {
    pub notifications_enabled: bool,
    /// Entries are "accountId/folderId".
    pub muted_folders: Vec<String>,
    pub signatures: Vec<Snippet>,
    pub default_signature_new: Option<String>,
    pub default_signature_reply: Option<String>,
    pub templates: Vec<Snippet>,
    /// auto | normal | light | dark
    pub theme: String,
    pub accent: String,
    /// compact | cozy | roomy
    pub density: String,
    /// right | bottom | off
    pub reading_pane: String,
    /// Show a notification shortly before calendar events.
    pub event_reminders: bool,
    pub reminder_minutes: u32,
    /// Play a sound with new-mail notifications.
    pub sound_enabled: bool,
    /// A stock sound's name, or the path of a sound file.
    pub sound: String,
    /// 10 to 200 (percent).
    pub sound_volume: u32,
    /// Keep running in the tray when the window is closed.
    pub close_to_tray: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            notifications_enabled: true,
            muted_folders: vec![],
            signatures: vec![],
            default_signature_new: None,
            default_signature_reply: None,
            templates: vec![],
            theme: "normal".into(),
            accent: "rust".into(),
            density: "cozy".into(),
            reading_pane: "right".into(),
            event_reminders: true,
            reminder_minutes: 10,
            sound_enabled: true,
            sound: "complete".into(),
            sound_volume: 140,
            close_to_tray: true,
        }
    }
}

/// kind: microsoft | imap | demo.  provider: office365 | outlook | gmail | imap | demo.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct AccountConfig {
    pub id: String,
    pub kind: String,
    pub provider: String,
    pub name: String,
    pub email: String,
    pub client_id: String,
    pub tenant: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub username: String,
    /// How an IMAP account signs in: "password" (default) or "google".
    pub auth: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AccountInfo {
    #[serde(flatten)]
    pub config: AccountConfig,
    pub connected: bool,
    pub error: String,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ImapSetup {
    pub provider: String,
    pub name: String,
    pub email: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub username: String,
    pub password: String,
}

/// Everything kept on disk. Secrets are not here; they live in the keyring.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Store {
    pub prefs: Prefs,
    pub accounts: Vec<AccountConfig>,
    /// Rules for accounts whose server has no rules of its own (IMAP).
    pub local_rules: HashMap<String, Vec<Rule>>,
    /// The app's own sign-in registrations, if set in Settings.
    pub oauth: crate::oauth::Clients,
    /// Messages waiting for their time to be sent.
    pub scheduled: Vec<Scheduled>,
    /// AI access (the local MCP server).
    pub mcp: crate::mcp::McpSettings,
    /// Where the local copy of mail is kept, when not in the standard place.
    pub mail_dir: Option<String>,
}

/// A message waiting to be sent at a set time (also how "undo send" works).
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Scheduled {
    pub id: String,
    pub account: String,
    /// ISO 8601 UTC
    pub send_at: String,
    pub message: Outgoing,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Outgoing {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub subject: String,
    pub body_html: String,
    pub reply_to_id: Option<String>,
    pub forward_of_id: Option<String>,
    /// Paths of files to attach.
    pub attachments: Vec<String>,
    pub important: bool,
    pub request_receipt: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub account: String,
    pub folder_id: String,
    pub subject: String,
    pub notified: bool,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    pub id: String,
    pub subject: String,
    pub start: String,
    pub end: String,
    pub all_day: bool,
    pub location: String,
    pub organizer: String,
    pub notes: String,
    pub attendees: Vec<String>,
    /// Your answer to an invitation: accepted | declined | tentative | waiting, or "" when it is your own event.
    pub my_response: String,
    /// Link to join the online meeting (Meet, Teams, Zoom ...), or "" when there is none.
    pub join_url: String,
}

/// Hosts whose links are treated as "join the meeting" when a link is only
/// found in the text of an invitation.
const MEETING_HOSTS: &[&str] = &[
    "meet.google.com",
    "teams.microsoft.com",
    "teams.live.com",
    "zoom.us",
    "zoom.com",
    "webex.com",
    "gotomeeting.com",
    "goto.com",
    "whereby.com",
    "meet.jit.si",
    "bluejeans.com",
    "chime.aws",
    "slack.com/huddle",
];

/// The link to join with. A link the calendar service names itself comes
/// first; otherwise the first link to a known meeting service found in the
/// given texts (location, notes). Only https links are ever returned.
pub fn meeting_link(given: &[&str], texts: &[&str]) -> String {
    if let Some(u) = given.iter().find(|u| u.starts_with("https://")) {
        return u.to_string();
    }
    for t in texts {
        let mut rest = *t;
        while let Some(at) = rest.find("https://") {
            let url: String = rest[at..].chars().take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '<' | '>' | ')' | ']')).collect();
            rest = &rest[at + url.len()..];
            let url = url.trim_end_matches(['.', ',', ';']);
            let after = &url["https://".len()..];
            let host = after.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
            let known = MEETING_HOSTS.iter().any(|h| match h.split_once('/') {
                Some((domain, path)) => (host == domain || host.ends_with(&format!(".{domain}"))) && after[host.len()..].starts_with(&format!("/{path}")),
                None => host == *h || host.ends_with(&format!(".{h}")),
            });
            if known {
                return url.to_string();
            }
        }
    }
    String::new()
}

#[cfg(test)]
mod meeting_tests {
    use super::meeting_link;

    #[test]
    fn the_services_own_link_wins() {
        assert_eq!(meeting_link(&["", "https://meet.google.com/abc-defg-hij"], &["https://zoom.us/j/1"]), "https://meet.google.com/abc-defg-hij");
    }

    #[test]
    fn a_link_is_found_in_the_notes() {
        let notes = "Agenda at https://example.com/agenda.\nJoin: <https://acme.zoom.us/j/123456?pwd=x>.";
        assert_eq!(meeting_link(&[""], &["Room 4", notes]), "https://acme.zoom.us/j/123456?pwd=x");
    }

    #[test]
    fn other_links_and_lookalike_hosts_are_not_meetings() {
        assert_eq!(meeting_link(&["http://meet.google.com/x"], &["https://example.com/zoom.us/j/1 https://notzoom.us/j/1 https://zoom.us.evil.test/j/1"]), "");
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct NewEvent {
    pub subject: String,
    /// ISO 8601 UTC
    pub start: String,
    pub end: String,
    pub location: String,
    pub attendees: Vec<String>,
    pub notes: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct AutoReply {
    pub enabled: bool,
    pub message: String,
}

/// A file read from disk, ready to attach.
pub struct FileToSend {
    pub name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

pub fn read_attachments(paths: &[String], limit: u64) -> Res<Vec<FileToSend>> {
    let mut total = 0u64;
    let mut out = vec![];
    for p in paths {
        let path = std::path::Path::new(p);
        let bytes = std::fs::read(path).map_err(|e| format!("Couldn't read {p}: {e}"))?;
        total += bytes.len() as u64;
        if total > limit {
            return Err(format!(
                "Attachments are too large for this account ({} MB at most).",
                limit / 1_000_000
            ));
        }
        out.push(FileToSend {
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "attachment".into()),
            content_type: mime_guess::from_path(path).first_or_octet_stream().to_string(),
            bytes,
        });
    }
    Ok(out)
}

/// A header value that may hold non-ASCII text, written the way mail expects.
fn encoded_word(text: &str) -> String {
    use base64::Engine;
    let clean = text.replace(['\r', '\n'], " ");
    if clean.is_ascii() {
        return clean;
    }
    // Short pieces, so no header line grows too long.
    let chars: Vec<char> = clean.chars().collect();
    chars
        .chunks(12)
        .map(|c| format!("=?UTF-8?B?{}?=", base64::engine::general_purpose::STANDARD.encode(c.iter().collect::<String>())))
        .collect::<Vec<_>>()
        .join("\r\n ")
}

/// An unfinished message as a mail file, for the Drafts folder. Unlike a
/// message being sent, a draft may have no recipients yet. Attached files
/// are not included; they stay on this computer until the message is sent.
pub fn draft_mime(name: &str, email: &str, out: &Outgoing, message_id: &str) -> Vec<u8> {
    use base64::Engine;
    let safe = |a: &String| a.replace(['\r', '\n', ','], "");
    let mut text = String::new();
    let from = if name.is_empty() { email.to_string() } else { format!("{} <{email}>", encoded_word(&name.replace(['"', '<', '>'], ""))) };
    text.push_str(&format!("From: {from}\r\n"));
    if !out.to.is_empty() {
        text.push_str(&format!("To: {}\r\n", out.to.iter().map(safe).collect::<Vec<_>>().join(", ")));
    }
    if !out.cc.is_empty() {
        text.push_str(&format!("Cc: {}\r\n", out.cc.iter().map(safe).collect::<Vec<_>>().join(", ")));
    }
    text.push_str(&format!("Subject: {}\r\n", encoded_word(&out.subject)));
    text.push_str(&format!("Date: {}\r\n", chrono::Utc::now().to_rfc2822()));
    text.push_str(&format!("Message-ID: <{message_id}>\r\n"));
    text.push_str("MIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n");
    let body = base64::engine::general_purpose::STANDARD.encode(out.body_html.as_bytes());
    for line in body.as_bytes().chunks(76) {
        text.push_str(std::str::from_utf8(line).unwrap_or(""));
        text.push_str("\r\n");
    }
    text.into_bytes()
}

/// A conversation key for mail services that don't provide one: the subject
/// without its "Re:" and "Fwd:" prefixes.
pub fn thread_key(subject: &str) -> String {
    let mut s = subject.trim();
    loop {
        let lower = s.to_ascii_lowercase();
        let cut = ["re:", "fwd:", "fw:", "aw:", "sv:"].iter().find(|p| lower.starts_with(**p)).map(|p| p.len());
        match cut {
            Some(n) => s = s[n..].trim_start(),
            None => break,
        }
    }
    format!("subject:{}", s.to_lowercase())
}

fn domain_of(address: &str) -> String {
    address.rsplit('@').next().unwrap_or("").trim().trim_end_matches('>').to_lowercase()
}

/// The part of a domain that an organisation registers ("mail.example.com" -> "example.com").
/// Approximate, which is enough to avoid crying wolf over subdomains.
fn org_domain(domain: &str) -> String {
    let parts: Vec<&str> = domain.split('.').collect();
    let keep = if parts.len() >= 3 && parts[parts.len() - 2].len() <= 3 && parts[parts.len() - 1].len() == 2 { 3 } else { 2 };
    parts[parts.len().saturating_sub(keep)..].join(".")
}

/// Signs that a message may not be from who it says. `auth_results` is the
/// receiving server's Authentication-Results header, if there is one.
pub fn sender_warnings(from: &Address, reply_to: &str, auth_results: &str) -> Vec<String> {
    let mut out = vec![];
    let auth = auth_results.to_lowercase();
    let failed: Vec<&str> = ["spf", "dkim", "dmarc"].into_iter().filter(|check| auth.contains(&format!("{check}=fail"))).collect();
    if !failed.is_empty() {
        out.push(format!(
            "This message failed the sender checks ({}). The sender's address may be forged.",
            failed.iter().map(|c| c.to_uppercase()).collect::<Vec<_>>().join(", ")
        ));
    }
    let from_domain = domain_of(&from.address);
    // A name that itself looks like an address from somewhere else is a classic trick.
    if let Some(shown) = from.name.split_whitespace().find(|w| w.contains('@') && w.contains('.')) {
        let shown_domain = domain_of(shown.trim_matches(|c: char| !c.is_alphanumeric() && c != '@' && c != '.' && c != '-'));
        if !shown_domain.is_empty() && !from_domain.is_empty() && org_domain(&shown_domain) != org_domain(&from_domain) {
            out.push(format!("The sender's name shows an address at {shown_domain}, but the message came from {from_domain}."));
        }
    }
    let reply_domain = domain_of(reply_to.trim());
    if reply_to.contains('@') && !from_domain.is_empty() && org_domain(&reply_domain) != org_domain(&from_domain) {
        out.push(format!("Replies to this message go to a different place ({reply_domain}) than it came from ({from_domain})."));
    }
    out
}

/// Put a picture that came inside the message where the message refers to it.
pub fn embed_inline(html: &mut String, content_id: &str, mime: &str, bytes: &[u8]) {
    use base64::Engine;
    let cid = content_id.trim().trim_start_matches('<').trim_end_matches('>');
    if cid.is_empty() || !mime.starts_with("image/") || mime.contains("svg") || bytes.len() > 3_000_000 {
        return;
    }
    let needle = format!("cid:{cid}");
    if html.contains(&needle) {
        let data = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
        *html = html.replace(&needle, &data);
    }
}

pub fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from(name: &str, address: &str) -> Address {
        Address { name: name.into(), address: address.into() }
    }

    #[test]
    fn a_draft_needs_no_recipient_and_survives_a_round_trip() {
        let out = Outgoing { subject: "Größe für Ø-Träger prüfen, bitte bald".into(), body_html: "<p>Hallo — 你好</p>".repeat(20), cc: vec!["b@example.com".into()], ..Default::default() };
        let raw = draft_mime("Ana Müller", "ana@example.com", &out, "tm-1@postie");
        let text = String::from_utf8(raw.clone()).unwrap();
        assert!(!text.contains("\r\nTo:"));
        assert!(text.lines().all(|l| l.len() <= 78), "no over-long lines");
        let msg = mail_parser::MessageParser::default().parse(&raw).unwrap();
        assert_eq!(msg.subject(), Some("Größe für Ø-Träger prüfen, bitte bald"));
        assert_eq!(msg.body_html(0).unwrap(), out.body_html);
        assert_eq!(msg.message_id(), Some("tm-1@postie"));
        assert_eq!(msg.from().and_then(|f| f.first().and_then(|a| a.name().map(String::from))), Some("Ana Müller".to_string()));
    }

    #[test]
    fn unsubscribe_headers_are_understood() {
        let u = parse_unsubscribe("<mailto:leave@list.example?subject=off>, <https://list.example/u/123>", "List-Unsubscribe=One-Click").unwrap();
        assert_eq!(u, Unsubscribe { url: "https://list.example/u/123".into(), mailto: "leave@list.example?subject=off".into(), one_click: true });
        assert!(!parse_unsubscribe("<https://list.example/u>", "").unwrap().one_click);
        assert!(parse_unsubscribe("<http://plain.example/u>", "").is_none(), "only secure links are offered");
        assert!(parse_unsubscribe("", "").is_none());
    }

    #[test]
    fn pasted_pictures_become_inline_attachments() {
        let html = r#"<p>Hi</p><img src="data:image/png;base64,YWJj" alt="a"><img src="https://x.example/y.png"><img src="data:image/jpeg;base64,ZGVm">"#;
        let (out, pictures) = lift_inline_pictures(html);
        assert_eq!(pictures.len(), 2);
        assert_eq!(pictures[0].bytes, b"abc");
        assert_eq!(pictures[1].content_type, "image/jpeg");
        assert!(out.contains(r#"src="cid:picture1@postie" alt="a""#));
        assert!(out.contains("https://x.example/y.png"));
        assert!(!out.contains("base64"));
        assert_eq!(lift_inline_pictures("<p>plain</p>").0, "<p>plain</p>");
    }

    #[test]
    fn replies_and_forwards_share_a_conversation() {
        assert_eq!(thread_key("Re: RE: Fwd: Budget 2027"), thread_key("budget 2027"));
        assert_ne!(thread_key("Budget"), thread_key("Budget 2027"));
        assert_eq!(thread_key("Regarding lunch"), "subject:regarding lunch");
    }

    #[test]
    fn honest_mail_raises_no_warning() {
        assert!(sender_warnings(&from("Ana", "ana@example.com"), "", "mx.example; spf=pass; dkim=pass; dmarc=pass").is_empty());
        assert!(sender_warnings(&from("Ana", "ana@mail.example.com"), "help@example.com", "").is_empty());
        assert!(sender_warnings(&from("Shop", "a@shop.co.uk"), "b@news.shop.co.uk", "").is_empty());
    }

    #[test]
    fn forgery_signs_are_reported() {
        let w = sender_warnings(&from("Bank", "x@bank.example"), "", "spf=fail smtp.mailfrom=x; dkim=pass; dmarc=fail");
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("SPF, DMARC"));
        assert_eq!(sender_warnings(&from("ceo@bigcorp.com", "ceo@evil.example"), "", "").len(), 1);
        assert_eq!(sender_warnings(&from("Ana", "ana@example.com"), "ana@other.example", "").len(), 1);
    }

    #[test]
    fn inline_pictures_are_embedded_only_where_referenced() {
        let mut html = String::from(r#"<img src="cid:logo@x"><img src="cid:other">"#);
        embed_inline(&mut html, "<logo@x>", "image/png", b"abc");
        assert!(html.contains("data:image/png;base64,YWJj"));
        assert!(html.contains("cid:other"));
        let before = html.clone();
        embed_inline(&mut html, "other", "text/html", b"<script>");
        assert_eq!(html, before);
    }
}
