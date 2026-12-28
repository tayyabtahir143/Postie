//! IMAP + SMTP backend: Gmail (with an app password) and any other provider
//! that offers IMAP over TLS. Calls block, so each runs on a worker thread.

use crate::model::*;
use crate::rules;
use chrono::{SecondsFormat, Utc};
use imap::types::{Fetch, Flag, NameAttribute};
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{SmtpTransport, Transport};
use mail_parser::{AddressList, MessageParser};
use std::collections::HashMap;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

type Sess = imap::Session<native_tls::TlsStream<TcpStream>>;

/// Only the few header lines a message list shows, not the whole header.
const LIST_ITEMS: &str = "(UID FLAGS INTERNALDATE BODY.PEEK[HEADER.FIELDS (FROM TO CC SUBJECT DATE CONTENT-TYPE)])";
/// For reading: the first part of the message, which holds the text. Large
/// attachments after it are left on the server until they are saved.
const VIEW_ITEMS: &str = "(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[]<0.131072>)";
const FULL_ITEMS: &str = "(UID FLAGS INTERNALDATE BODY.PEEK[])";
const ORDER: [&str; 6] = ["inbox", "drafts", "sentitems", "archive", "junkemail", "deleteditems"];
const SEND_LIMIT: u64 = 20_000_000;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn special_use(attr: &str) -> Option<&'static str> {
    match attr.to_ascii_lowercase().as_str() {
        "\\sent" => Some("sentitems"),
        "\\trash" => Some("deleteditems"),
        "\\drafts" => Some("drafts"),
        "\\junk" => Some("junkemail"),
        "\\archive" | "\\all" => Some("archive"),
        _ => None,
    }
}

fn guess_by_name(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "sent" | "sent items" | "sent mail" | "sent messages" => Some("sentitems"),
        "trash" | "deleted items" | "deleted messages" | "bin" => Some("deleteditems"),
        "drafts" => Some("drafts"),
        "junk" | "spam" | "junk email" => Some("junkemail"),
        "archive" => Some("archive"),
        _ => None,
    }
}

/// Build an outgoing message. `reply_to` is the Message-ID being answered;
/// `files` are the attachments, already read.
pub fn build_email(cfg: &AccountConfig, out: &Outgoing, reply_to: Option<String>, files: Vec<FileToSend>) -> Res<lettre::Message> {
    let parse = |a: &String| a.parse::<Mailbox>().map_err(|_| format!("Not a valid address: {a}"));
    let from_addr = cfg.email.parse().map_err(|_| "This account's own address isn't valid.")?;
    let from = Mailbox::new(Some(cfg.name.clone()).filter(|n| !n.is_empty()), from_addr);
    let mut b = lettre::Message::builder().from(from).subject(out.subject.clone());
    for a in &out.to {
        b = b.to(parse(a)?);
    }
    for a in &out.cc {
        b = b.cc(parse(a)?);
    }
    if let Some(mid) = reply_to {
        let mid = format!("<{}>", mid.trim_matches(['<', '>']));
        b = b.in_reply_to(mid.clone()).references(mid);
    }
    // Pictures placed in the text travel with it as inline parts.
    let (html, pictures) = lift_inline_pictures(&out.body_html);
    let mut text = MultiPart::related().singlepart(SinglePart::html(html));
    for p in pictures {
        let ctype = ContentType::parse(&p.content_type).or_else(|_| ContentType::parse("application/octet-stream")).map_err(err)?;
        text = text.singlepart(Attachment::new_inline(p.cid).body(p.bytes, ctype));
    }
    let mut body = MultiPart::mixed().multipart(text);
    for f in files {
        let ctype = ContentType::parse(&f.content_type).or_else(|_| ContentType::parse("application/octet-stream")).map_err(err)?;
        body = body.singlepart(Attachment::new(f.name).body(f.bytes, ctype));
    }
    b.multipart(body).map_err(err)
}

pub fn addresses(list: Option<AddressList<'_>>) -> Vec<Address> {
    list.map(|l| {
        l.mailboxes()
            .map(|m| Address { name: m.name().unwrap_or("").to_string(), address: m.address().unwrap_or("").to_string() })
            .collect()
    })
    .unwrap_or_default()
}

pub fn split_id(id: &str) -> Res<(u32, &str)> {
    let (uid, folder) = id.split_once(':').ok_or("Unrecognised message id.")?;
    Ok((uid.parse().map_err(|_| "Unrecognised message id.")?, folder))
}

fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"").replace(['\r', '\n'], " "))
}

fn summarize(folder: &str, f: &Fetch, msg: &mail_parser::Message<'_>, headers_only: bool) -> Option<(u32, MessageSummary)> {
    let uid = f.uid?;
    let received = f
        .internal_date()
        .map(|d| d.with_timezone(&Utc).to_rfc3339_opts(SecondsFormat::Secs, true))
        .or_else(|| msg.date().map(|d| d.to_rfc3339()))
        .unwrap_or_default();
    Some((
        uid,
        MessageSummary {
            id: format!("{uid}:{folder}"),
            folder_id: folder.to_string(),
            subject: msg.subject().unwrap_or("").to_string(),
            from: addresses(msg.from()).into_iter().next().unwrap_or_default(),
            to: addresses(msg.to()),
            received,
            is_read: f.flags().iter().any(|x| matches!(x, Flag::Seen)),
            flagged: f.flags().iter().any(|x| matches!(x, Flag::Flagged)),
            preview: if headers_only { String::new() } else { msg.body_preview(140).map(|p| p.into_owned()).unwrap_or_default() },
            has_attachments: if headers_only { msg.is_content_type("multipart", "mixed") } else { msg.attachments().len() > 0 },
            thread_id: thread_key(msg.subject().unwrap_or("")),
        },
    ))
}

fn summaries<'a>(folder: &str, fetches: impl Iterator<Item = &'a Fetch>) -> Vec<MessageSummary> {
    let mut list: Vec<(u32, MessageSummary)> = fetches
        .filter_map(|f| {
            let msg = MessageParser::default().parse_headers(f.header()?)?;
            summarize(folder, f, &msg, true)
        })
        .collect();
    list.sort_by(|a, b| b.0.cmp(&a.0));
    list.into_iter().map(|(_, m)| m).collect()
}

struct Original {
    message_id: Option<String>,
    files: Vec<FileToSend>,
}

/// A server connection that remembers which folder is selected, so repeat
/// work in the same folder skips a round trip.
struct Conn {
    s: Sess,
    selected: Option<String>,
}

impl std::ops::Deref for Conn {
    type Target = Sess;
    fn deref(&self) -> &Sess {
        &self.s
    }
}

impl std::ops::DerefMut for Conn {
    fn deref_mut(&mut self) -> &mut Sess {
        &mut self.s
    }
}

impl Conn {
    /// Select a folder and return its current state (message count and so on).
    fn select(&mut self, folder: &str) -> imap::error::Result<imap::types::Mailbox> {
        self.selected = None;
        let mailbox = self.s.select(folder)?;
        self.selected = Some(folder.to_string());
        Ok(mailbox)
    }

    /// Make sure a folder is selected, without asking again if it already is.
    fn ensure(&mut self, folder: &str) -> Res<()> {
        if self.selected.as_deref() != Some(folder) {
            self.select(folder).map_err(err)?;
        }
        Ok(())
    }
}

pub struct Inner {
    cfg: AccountConfig,
    password: String,
    /// Connection for what the person is doing right now.
    session: Mutex<Option<Conn>>,
    /// Second connection for background work (unread counts, new-mail
    /// checks), so it never holds up a click.
    background: Mutex<Option<Conn>>,
    /// Last known (unread, total) per folder.
    counts: Mutex<HashMap<String, (u32, u32)>>,
    well_known: Mutex<HashMap<String, String>>,
    delimiter: Mutex<String>,
    last_uid: Mutex<Option<u32>>,
}

impl Inner {
    fn open(&self) -> Res<Conn> {
        let host = self.cfg.imap_host.as_str();
        let addr = (host, self.cfg.imap_port)
            .to_socket_addrs()
            .map_err(|e| format!("Couldn't find {host}: {e}"))?
            .next()
            .ok_or_else(|| format!("Couldn't find {host}."))?;
        let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(20)).map_err(|e| format!("Couldn't reach {host}: {e}"))?;
        let _ = tcp.set_read_timeout(Some(Duration::from_secs(60)));
        let _ = tcp.set_write_timeout(Some(Duration::from_secs(60)));
        let tls = native_tls::TlsConnector::new().map_err(err)?;
        let stream = tls.connect(host, tcp).map_err(|e| format!("Secure connection to {host} failed: {e}"))?;
        let mut client = imap::Client::new(stream);
        client.read_greeting().map_err(err)?;
        let s = client
            .login(&self.cfg.username, &self.password)
            .map_err(|(e, _)| format!("{host} refused the sign-in: {e}. Check the username and password."))?;
        Ok(Conn { s, selected: None })
    }

    /// Run `f` on the cached connection, reconnecting once if it has gone stale.
    fn with<T>(&self, f: impl Fn(&mut Conn) -> Res<T>) -> Res<T> {
        self.on(&self.session, f)
    }

    fn with_background<T>(&self, f: impl Fn(&mut Conn) -> Res<T>) -> Res<T> {
        self.on(&self.background, f)
    }

    fn on<T>(&self, slot: &Mutex<Option<Conn>>, f: impl Fn(&mut Conn) -> Res<T>) -> Res<T> {
        let mut guard = lock(slot);
        if guard.is_none() {
            *guard = Some(self.open()?);
        }
        match f(guard.as_mut().expect("session set above")) {
            Ok(v) => Ok(v),
            Err(first) => {
                *guard = None;
                let Ok(mut fresh) = self.open() else { return Err(first) };
                let again = f(&mut fresh);
                *guard = Some(fresh);
                again
            }
        }
    }

    pub fn check(&self) -> Res<()> {
        self.with(|s| s.noop().map_err(err))
    }

    /// List folders. With `count`, also ask the server for each folder's
    /// unread and total numbers (one question per folder, so it runs on the
    /// background connection); without it, the last known numbers are used.
    fn folders(&self, count: bool) -> Res<Vec<Folder>> {
        let known = lock(&self.counts).clone();
        let slot = if count { &self.background } else { &self.session };
        let (folders, wk, delim) = self.on(slot, |s| {
            let names = s.list(Some(""), Some("*")).map_err(err)?;
            let mut wk: HashMap<String, String> = HashMap::new();
            let mut delim = "/".to_string();
            let mut out: Vec<Folder> = vec![];
            for n in names.iter() {
                if let Some(d) = n.delimiter() {
                    delim = d.to_string();
                }
                if n.attributes().iter().any(|a| matches!(a, NameAttribute::NoSelect)) {
                    continue;
                }
                let id = n.name().to_string();
                let leaf = id.rsplit(delim.as_str()).next().unwrap_or(&id).to_string();
                let well = if id.eq_ignore_ascii_case("INBOX") {
                    Some("inbox")
                } else {
                    n.attributes()
                        .iter()
                        .find_map(|a| match a {
                            NameAttribute::Custom(c) => special_use(c),
                            _ => None,
                        })
                        .or_else(|| guess_by_name(&leaf))
                }
                .filter(|w| !wk.values().any(|used| used == w));
                if let Some(w) = well {
                    wk.insert(id.clone(), w.to_string());
                }
                let (unread, total) = if count {
                    // Some servers answer a status question wrongly (or not at
                    // all) for the folder that is open, which is the Inbox
                    // here; so the Inbox is opened and its unread mail counted.
                    let asked = if well == Some("inbox") { None } else { s.status(&id, "(MESSAGES UNSEEN)").ok().and_then(|m| m.unseen.map(|u| (u, m.exists))) };
                    match asked {
                        Some(numbers) => numbers,
                        None => match s.examine(&id).map(|m| m.exists).and_then(|total| s.search("UNSEEN").map(|found| (found.len() as u32, total))) {
                            Ok(numbers) => numbers,
                            Err(_) => {
                                eprintln!("[mail] a folder's unread count could not be read");
                                known.get(&id).copied().unwrap_or((0, 0))
                            }
                        },
                    }
                } else {
                    known.get(&id).copied().unwrap_or((0, 0))
                };
                out.push(Folder {
                    name: if well == Some("inbox") { "Inbox".into() } else { leaf },
                    parent_id: None,
                    depth: 0,
                    unread,
                    total,
                    well_known: well.map(String::from),
                    id,
                });
            }
            Ok((out, wk, delim))
        })?;
        let mut folders = folders;
        let ids: Vec<String> = folders.iter().map(|f| f.id.clone()).collect();
        for f in folders.iter_mut() {
            // Only count ancestors that are real folders ("[Gmail]" is not).
            let mut depth = 0u8;
            let mut path = f.id.as_str();
            while let Some((parent, _)) = path.rsplit_once(delim.as_str()) {
                if ids.iter().any(|i| i == parent) {
                    depth += 1;
                    if f.parent_id.is_none() {
                        f.parent_id = Some(parent.to_string());
                    }
                }
                path = parent;
            }
            f.depth = depth.min(4);
        }
        let rank = |f: &Folder| {
            if f.depth > 0 {
                return ORDER.len();
            }
            f.well_known.as_deref().and_then(|w| ORDER.iter().position(|k| *k == w)).unwrap_or(ORDER.len())
        };
        folders.sort_by_key(|f| (rank(f), f.id.to_lowercase()));
        *lock(&self.well_known) = wk;
        *lock(&self.delimiter) = delim;
        if count {
            *lock(&self.counts) = folders.iter().map(|f| (f.id.clone(), (f.unread, f.total))).collect();
        }
        Ok(folders)
    }

    fn special(&self, name: &str) -> Res<String> {
        if lock(&self.well_known).is_empty() {
            self.folders(false)?;
        }
        lock(&self.well_known)
            .iter()
            .find(|(_, w)| w.as_str() == name)
            .map(|(id, _)| id.clone())
            .ok_or_else(|| "This mailbox has no folder for that.".to_string())
    }

    fn messages(&self, folder: &str, top: u32, skip: u32) -> Res<Vec<MessageSummary>> {
        self.with(|s| {
            let total = s.select(folder).map_err(err)?.exists;
            if skip >= total || top == 0 {
                return Ok(vec![]);
            }
            let hi = total - skip;
            let lo = hi.saturating_sub(top - 1).max(1);
            let fetches = s.fetch(format!("{lo}:{hi}"), LIST_ITEMS).map_err(err)?;
            Ok(summaries(folder, fetches.iter()))
        })
    }

    /// One page of a folder's unread or flagged messages, newest first.
    fn messages_where(&self, folder: &str, key: &str, top: u32, skip: u32) -> Res<Vec<MessageSummary>> {
        self.with(|s| {
            s.select(folder).map_err(err)?;
            let mut uids: Vec<u32> = s.uid_search(key).map_err(err)?.into_iter().collect();
            uids.sort_unstable_by(|a, b| b.cmp(a));
            let page: Vec<String> = uids.iter().skip(skip as usize).take(top as usize).map(u32::to_string).collect();
            if page.is_empty() {
                return Ok(vec![]);
            }
            let fetches = s.uid_fetch(page.join(","), LIST_ITEMS).map_err(err)?;
            Ok(summaries(folder, fetches.iter()))
        })
    }

    fn search(&self, folder: &str, query: &str) -> Res<Vec<MessageSummary>> {
        self.with(|s| {
            s.select(folder).map_err(err)?;
            let charset = if query.is_ascii() { "" } else { "CHARSET UTF-8 " };
            let mut uids: Vec<u32> = s.uid_search(format!("{charset}TEXT {}", quote(query))).map_err(err)?.into_iter().collect();
            uids.sort_unstable_by(|a, b| b.cmp(a));
            uids.truncate(50);
            if uids.is_empty() {
                return Ok(vec![]);
            }
            let set = uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
            let fetches = s.uid_fetch(set, LIST_ITEMS).map_err(err)?;
            Ok(summaries(folder, fetches.iter()))
        })
    }

    /// Fetch one whole message and hand its raw bytes to `f`.
    fn with_raw<T>(&self, id: &str, items: &str, f: impl Fn(&Fetch, &[u8]) -> Res<T>) -> Res<T> {
        let (uid, folder) = split_id(id)?;
        self.with(|s| {
            s.ensure(folder)?;
            let fetches = s.uid_fetch(uid.to_string(), items).map_err(err)?;
            let fetch = fetches.iter().next().ok_or("That message is no longer in this folder.")?;
            f(fetch, fetch.body().ok_or("The server sent no message content.")?)
        })
    }

    fn message(&self, id: &str) -> Res<MessageFull> {
        let (_, folder) = split_id(id)?;
        let read = |fetch: &Fetch, raw: &[u8]| -> Res<(MessageFull, bool)> {
            let cut_short = fetch.size.is_some_and(|size| size as usize > raw.len());
            let msg = MessageParser::default().parse(raw).ok_or("This message couldn't be read.")?;
            let (_, summary) = summarize(folder, fetch, &msg, false).ok_or("This message couldn't be read.")?;
            let mut attachments: Vec<AttachmentInfo> = msg
                .attachments()
                .enumerate()
                .map(|(i, p)| AttachmentInfo {
                    id: i.to_string(),
                    name: p.attachment_name().unwrap_or("attachment").to_string(),
                    content_type: p
                        .content_type()
                        .map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream")))
                        .unwrap_or_else(|| "application/octet-stream".into()),
                    size: p.decoded_len() as u64,
                })
                .collect();
            if cut_short {
                // The last attachment was only partly downloaded; its real size isn't known yet.
                if let Some(last) = attachments.last_mut() {
                    last.size = 0;
                }
            }
            let mut body_html = msg.body_html(0).map(|b| b.into_owned()).unwrap_or_default();
            if body_html.contains("cid:") {
                for part in msg.parts().take(200) {
                    if let (Some(cid), Some(ctype)) = (part.content_id(), part.content_type()) {
                        let mime = format!("{}/{}", ctype.ctype(), ctype.subtype().unwrap_or(""));
                        embed_inline(&mut body_html, cid, &mime, &part.decoded());
                    }
                }
            }
            let reply_to = addresses(msg.reply_to()).into_iter().next().map(|a| a.address).unwrap_or_default();
            let auth = msg.headers().value("Authentication-Results").and_then(|v| v.as_text()).unwrap_or("");
            let warnings = sender_warnings(&summary.from, &reply_to, auth);
            let head = |name: &'static str| msg.headers().value(name).and_then(|v| v.as_text()).unwrap_or("");
            let unsubscribe = parse_unsubscribe(head("List-Unsubscribe"), head("List-Unsubscribe-Post"));
            let full = MessageFull { summary, cc: addresses(msg.cc()), body_html, attachments, warnings, unsubscribe };
            Ok((full, cut_short))
        };
        let (full, cut_short) = self.with_raw(id, VIEW_ITEMS, read)?;
        // A long message with nothing attached was cut in the middle of its
        // own text, so get all of it.
        if cut_short && full.attachments.is_empty() {
            return Ok(self.with_raw(id, FULL_ITEMS, read)?.0);
        }
        Ok(full)
    }

    fn attachment(&self, id: &str, attachment: &str) -> Res<(String, Vec<u8>)> {
        let index: usize = attachment.parse().map_err(|_| "Unrecognised attachment.")?;
        self.with_raw(id, FULL_ITEMS, |_, raw| {
            let msg = MessageParser::default().parse(raw).ok_or("This message couldn't be read.")?;
            let part = msg.attachments().nth(index).ok_or("Attachment not found.")?;
            Ok((part.attachment_name().unwrap_or("attachment").to_string(), part.decoded().into_owned()))
        })
    }

    fn store(&self, id: &str, change: &str) -> Res<()> {
        let (uid, folder) = split_id(id)?;
        self.with(|s| {
            s.ensure(folder)?;
            s.uid_store(uid.to_string(), change).map_err(err)?;
            Ok(())
        })
    }

    fn move_message(&self, id: &str, dest: &str) -> Res<String> {
        let (uid, folder) = split_id(id)?;
        let dest = if dest == "deleteditems" { self.special("deleteditems")? } else { dest.to_string() };
        if dest == folder {
            return Ok(id.to_string());
        }
        self.with(|s| {
            s.ensure(folder)?;
            let uid = uid.to_string();
            if s.uid_mv(&uid, &dest).is_err() {
                // Servers without MOVE: copy, then remove the original.
                s.uid_copy(&uid, &dest).map_err(err)?;
                s.uid_store(&uid, "+FLAGS (\\Deleted)").map_err(err)?;
                if s.uid_expunge(&uid).is_err() {
                    s.expunge().map_err(err)?;
                }
            }
            Ok(())
        })?;
        // The server gives the message a new number in the new folder.
        Ok(String::new())
    }

    fn delete_message(&self, id: &str, permanent: bool) -> Res<()> {
        if !permanent {
            return self.move_message(id, "deleteditems").map(|_| ());
        }
        let (uid, folder) = split_id(id)?;
        self.with(|s| {
            s.ensure(folder)?;
            let uid = uid.to_string();
            s.uid_store(&uid, "+FLAGS (\\Deleted)").map_err(err)?;
            if s.uid_expunge(&uid).is_err() {
                s.expunge().map_err(err)?;
            }
            Ok(())
        })
    }

    /// Add a message from a file to `folder`, keeping its own date.
    fn import(&self, folder: &str, raw: &[u8], read: bool, flagged: bool) -> Res<()> {
        let date = MessageParser::default().parse_headers(raw).and_then(|m| m.date().map(|d| d.to_rfc3339())).and_then(|d| chrono::DateTime::parse_from_rfc3339(&d).ok());
        let mut flags = Vec::new();
        if read {
            flags.push(Flag::Seen);
        }
        if flagged {
            flags.push(Flag::Flagged);
        }
        self.with(|s| s.append_with_flags_and_date(folder, raw, &flags, date).map_err(err))
    }

    /// Keep an unfinished message in the Drafts folder. A mail file can't be
    /// changed in place, so the new copy is added first and the old one removed.
    fn save_draft(&self, out: &Outgoing, existing: Option<&str>) -> Res<String> {
        let drafts = self.special("drafts").map_err(|_| "This account has no Drafts folder to save to.".to_string())?;
        let stamp = format!("tm-{:x}@postie", Utc::now().timestamp_nanos_opt().unwrap_or(0));
        let raw = draft_mime(&self.cfg.name, &self.cfg.email, out, &stamp);
        let uid = self.with(|s| {
            s.append_with_flags(&drafts, &raw, &[Flag::Draft, Flag::Seen]).map_err(err)?;
            s.ensure(&drafts)?;
            // Selecting again makes the server show the message just added.
            s.select(&drafts).map_err(err)?;
            let found = s.uid_search(format!("HEADER Message-ID {}", quote(&stamp))).map_err(err)?;
            found.into_iter().max().ok_or_else(|| "The draft was saved but couldn't be found again.".to_string())
        })?;
        if let Some(old) = existing {
            let _ = self.delete_message(old, true);
        }
        Ok(format!("{uid}:{drafts}"))
    }

    fn create_folder(&self, name: &str, parent: Option<&str>) -> Res<()> {
        let delim = lock(&self.delimiter).clone();
        if name.contains(delim.as_str()) {
            return Err(format!("Folder names can't contain \"{delim}\"."));
        }
        let path = match parent {
            Some(p) => format!("{p}{delim}{name}"),
            None => name.to_string(),
        };
        self.with(|s| s.create(&path).map_err(err))
    }

    fn delete_folder(&self, id: &str) -> Res<()> {
        self.with(|s| {
            // A selected folder can't be deleted on some servers.
            let _ = s.select("INBOX");
            s.delete(id).map_err(err)
        })
    }

    fn original(&self, id: &str, with_files: bool) -> Res<Original> {
        self.with_raw(id, FULL_ITEMS, |_, raw| {
            let msg = MessageParser::default().parse(raw).ok_or("The original message couldn't be read.")?;
            let files = if with_files {
                msg.attachments()
                    .map(|p| FileToSend {
                        name: p.attachment_name().unwrap_or("attachment").to_string(),
                        content_type: p
                            .content_type()
                            .map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream")))
                            .unwrap_or_else(|| "application/octet-stream".into()),
                        bytes: p.decoded().into_owned(),
                    })
                    .collect()
            } else {
                vec![]
            };
            Ok(Original { message_id: msg.message_id().map(String::from), files })
        })
    }

    fn send(&self, out: &Outgoing) -> Res<()> {
        let mut files = read_attachments(&out.attachments, SEND_LIMIT)?;
        let mut reply_to = None;
        if let Some(id) = &out.reply_to_id {
            reply_to = self.original(id, false)?.message_id;
        }
        if let Some(id) = &out.forward_of_id {
            files.extend(self.original(id, true)?.files);
        }

        let email = build_email(&self.cfg, out, reply_to, files)?;

        let host = self.cfg.smtp_host.as_str();
        let builder = if self.cfg.smtp_port == 465 { SmtpTransport::relay(host) } else { SmtpTransport::starttls_relay(host) }.map_err(err)?;
        let transport = builder
            .port(self.cfg.smtp_port)
            .credentials(Credentials::new(self.cfg.username.clone(), self.password.clone()))
            .timeout(Some(Duration::from_secs(60)))
            .build();
        transport.send(&email).map_err(|e| format!("{host} didn't accept the message: {e}"))?;

        // Gmail files sent mail itself; other servers need a copy saved.
        if !self.cfg.imap_host.to_ascii_lowercase().contains("gmail") {
            if let Ok(sent) = self.special("sentitems") {
                let raw = email.formatted();
                let _ = self.with(|s| s.append(&sent, &raw).map_err(err));
            }
        }
        Ok(())
    }

    /// New Inbox mail since the last check, after running the local rules.
    fn poll(&self, rules: &[Rule]) -> Res<Vec<MessageSummary>> {
        let known = *lock(&self.last_uid);
        let catching_up = known.is_none() && rules.iter().any(|r| r.enabled);
        let (newest, mut fresh) = self.with_background(|s| {
            let newest = s.select("INBOX").map_err(err)?.uid_next.unwrap_or(1).saturating_sub(1);
            // First check: nothing is announced, but recent Inbox mail that
            // arrived while the app was not watching still gets the rules.
            let last = match known {
                Some(last) => last,
                None if catching_up && newest > 0 => newest.saturating_sub(100),
                None => return Ok((newest, vec![])),
            };
            if newest <= last {
                return Ok((newest, vec![]));
            }
            let fetches = s.uid_fetch(format!("{}:*", last + 1), LIST_ITEMS).map_err(err)?;
            let list = summaries("INBOX", fetches.iter().filter(|f| f.uid.is_some_and(|u| u > last)));
            Ok((newest, list))
        })?;
        *lock(&self.last_uid) = Some(newest);
        for m in fresh.iter_mut() {
            let outcome = rules::evaluate(rules, m);
            if outcome.mark_read && self.store(&m.id, "+FLAGS (\\Seen)").is_ok() {
                m.is_read = true;
            }
            if outcome.flag && self.store(&m.id, "+FLAGS (\\Flagged)").is_ok() {
                m.flagged = true;
            }
            if outcome.delete {
                if let Ok(bin) = self.special("deleteditems") {
                    if self.move_message(&m.id, &bin).is_ok() {
                        m.folder_id = bin;
                    }
                }
                continue;
            }
            if let Some(dest) = outcome.move_to {
                if self.move_message(&m.id, &dest).is_ok() {
                    m.folder_id = dest;
                }
            }
        }
        if known.is_none() {
            return Ok(vec![]);
        }
        Ok(fresh)
    }
}

#[derive(Clone)]
pub struct ImapAccount(Arc<Inner>);

impl ImapAccount {
    pub fn new(cfg: AccountConfig, password: String) -> Self {
        ImapAccount(Arc::new(Inner {
            cfg,
            password,
            session: Mutex::new(None),
            background: Mutex::new(None),
            counts: Mutex::new(HashMap::new()),
            well_known: Mutex::new(HashMap::new()),
            delimiter: Mutex::new("/".into()),
            last_uid: Mutex::new(None),
        }))
    }

    async fn run<T: Send + 'static>(&self, what: &'static str, f: impl FnOnce(&Inner) -> Res<T> + Send + 'static) -> Res<T> {
        let inner = self.0.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let started = Instant::now();
            let out = f(&inner);
            // Timings only (no addresses or content), to find slow steps.
            eprintln!("[mail] {what}: {} ms{}", started.elapsed().as_millis(), if out.is_err() { " (failed)" } else { "" });
            out
        })
        .await
        .map_err(err)?
    }

    pub async fn check(&self) -> Res<()> {
        self.run("check", |i| i.check()).await
    }
    pub fn well_known(&self, folder: &str) -> Option<String> {
        lock(&self.0.well_known).get(folder).cloned()
    }
    pub fn inbox_id(&self) -> Res<String> {
        Ok("INBOX".into())
    }
    pub async fn folders(&self) -> Res<Vec<Folder>> {
        self.run("folders", |i| i.folders(false)).await
    }
    /// Folders with fresh unread counts. Slower, and safe to run while the
    /// person keeps working.
    pub async fn folder_counts(&self) -> Res<Vec<Folder>> {
        self.run("folder_counts", |i| i.folders(true)).await
    }
    pub async fn create_folder(&self, name: &str, parent: Option<&str>) -> Res<()> {
        let (name, parent) = (name.to_string(), parent.map(String::from));
        self.run("create_folder", move |i| i.create_folder(&name, parent.as_deref())).await
    }
    pub async fn delete_folder(&self, id: &str) -> Res<()> {
        let id = id.to_string();
        self.run("delete_folder", move |i| i.delete_folder(&id)).await
    }
    pub async fn messages(&self, folder: &str, top: u32, skip: u32) -> Res<Vec<MessageSummary>> {
        let folder = folder.to_string();
        self.run("messages", move |i| i.messages(&folder, top, skip)).await
    }
    /// Mail servers can pick out unread and flagged mail, but not mail with files.
    pub async fn messages_where(&self, folder: &str, filter: &str, top: u32, skip: u32) -> Res<Option<Vec<MessageSummary>>> {
        let key = match filter {
            "unread" => "UNSEEN",
            "flagged" => "FLAGGED",
            _ => return Ok(None),
        };
        let folder = folder.to_string();
        self.run("messages", move |i| i.messages_where(&folder, key, top, skip)).await.map(Some)
    }
    pub async fn search(&self, folder: &str, query: &str) -> Res<Vec<MessageSummary>> {
        let (folder, query) = (folder.to_string(), query.to_string());
        self.run("search", move |i| i.search(&folder, &query)).await
    }
    pub async fn message(&self, id: &str) -> Res<MessageFull> {
        let id = id.to_string();
        self.run("message", move |i| i.message(&id)).await
    }
    pub async fn attachment(&self, id: &str, attachment: &str) -> Res<(String, Vec<u8>)> {
        let (id, attachment) = (id.to_string(), attachment.to_string());
        self.run("attachment", move |i| i.attachment(&id, &attachment)).await
    }
    pub async fn send(&self, out: &Outgoing) -> Res<()> {
        let out = out.clone();
        self.run("send", move |i| i.send(&out)).await
    }
    pub async fn import(&self, folder: &str, raw: &[u8], read: bool, flagged: bool) -> Res<()> {
        let (folder, raw) = (folder.to_string(), raw.to_vec());
        self.run("import", move |i| i.import(&folder, &raw, read, flagged)).await
    }
    /// The whole message exactly as it was delivered, for saving as a file.
    pub async fn raw(&self, id: &str) -> Res<Vec<u8>> {
        let id = id.to_string();
        self.run("raw", move |i| i.with_raw(&id, FULL_ITEMS, |_, raw| Ok(raw.to_vec()))).await
    }
    pub async fn move_message(&self, id: &str, dest: &str) -> Res<String> {
        let (id, dest) = (id.to_string(), dest.to_string());
        self.run("move_message", move |i| i.move_message(&id, &dest)).await
    }
    pub async fn set_read(&self, id: &str, read: bool) -> Res<()> {
        let id = id.to_string();
        self.run("set_read", move |i| i.store(&id, if read { "+FLAGS (\\Seen)" } else { "-FLAGS (\\Seen)" })).await
    }
    pub async fn set_flag(&self, id: &str, on: bool) -> Res<()> {
        let id = id.to_string();
        self.run("set_flag", move |i| i.store(&id, if on { "+FLAGS (\\Flagged)" } else { "-FLAGS (\\Flagged)" })).await
    }
    pub async fn delete_message(&self, id: &str, permanent: bool) -> Res<()> {
        let id = id.to_string();
        self.run("delete_message", move |i| i.delete_message(&id, permanent)).await
    }
    pub async fn save_draft(&self, out: &Outgoing, existing: Option<&str>) -> Res<String> {
        let (out, existing) = (out.clone(), existing.map(String::from));
        self.run("save_draft", move |i| i.save_draft(&out, existing.as_deref())).await
    }
    pub async fn delete_draft(&self, id: &str) -> Res<()> {
        let id = id.to_string();
        self.run("delete_draft", move |i| i.delete_message(&id, true)).await
    }
    pub async fn poll(&self, rules: &[Rule]) -> Vec<MessageSummary> {
        let rules = rules.to_vec();
        self.run("poll", move |i| i.poll(&rules)).await.unwrap_or_default()
    }

    // Rules for IMAP accounts are kept by the app itself (see lib.rs), and
    // IMAP has no calendar or automatic replies.
    pub async fn rules(&self) -> Res<Vec<Rule>> {
        unsupported("Server rules")
    }
    pub async fn save_rule(&self, _rule: Rule) -> Res<Rule> {
        unsupported("Server rules")
    }
    pub async fn delete_rule(&self, _id: &str) -> Res<()> {
        unsupported("Server rules")
    }
    pub async fn events(&self, _start: &str, _end: &str) -> Res<Vec<CalendarEvent>> {
        unsupported("The calendar")
    }
    pub async fn create_event(&self, _event: &NewEvent) -> Res<()> {
        unsupported("The calendar")
    }
    pub async fn update_event(&self, _id: &str, _event: &NewEvent) -> Res<()> {
        unsupported("The calendar")
    }
    pub async fn delete_event(&self, _id: &str) -> Res<()> {
        unsupported("The calendar")
    }
    pub async fn respond_event(&self, _id: &str, _response: &str) -> Res<()> {
        unsupported("The calendar")
    }
    pub async fn auto_reply(&self) -> Res<AutoReply> {
        unsupported("Automatic replies")
    }
    pub async fn set_auto_reply(&self, _reply: &AutoReply) -> Res<()> {
        unsupported("Automatic replies")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_carry_uid_and_folder() {
        assert_eq!(split_id("42:[Gmail]/Sent Mail").unwrap(), (42, "[Gmail]/Sent Mail"));
        assert_eq!(split_id("7:Work:2026").unwrap(), (7, "Work:2026"));
        assert!(split_id("nope").is_err());
        assert!(split_id("x:INBOX").is_err());
    }

    #[test]
    fn search_text_is_quoted_safely() {
        assert_eq!(quote(r#"say "hi" \ now"#), r#""say \"hi\" \\ now""#);
        assert_eq!(quote("a\r\nLOGOUT"), "\"a  LOGOUT\"");
    }

    #[test]
    fn folders_are_recognised_by_flag_or_name() {
        assert_eq!(special_use("\\Sent"), Some("sentitems"));
        assert_eq!(special_use("\\All"), Some("archive"));
        assert_eq!(special_use("\\HasNoChildren"), None);
        assert_eq!(guess_by_name("Deleted Items"), Some("deleteditems"));
        assert_eq!(guess_by_name("Receipts"), None);
    }

    #[test]
    fn headers_become_a_summary() {
        let raw = b"From: =?UTF-8?Q?Tom=C3=A1s_Ferreira?= <tomas@team.example>\r\nTo: you@postie.example\r\nSubject: Draft schedule\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n";
        let msg = MessageParser::default().parse_headers(raw).unwrap();
        assert_eq!(msg.subject(), Some("Draft schedule"));
        let from = addresses(msg.from());
        assert_eq!(from[0].name, "Tomás Ferreira");
        assert_eq!(from[0].address, "tomas@team.example");
        assert!(msg.is_content_type("multipart", "mixed"));
    }
}
