//! Mail kept on this computer.
//!
//! Message lists, message texts and folder lists are saved in one small
//! database in the app's private data folder. The window reads from here
//! first, so folders open at once and already-seen mail can be read without
//! a connection; the mail services are then asked only for what changed.
//!
//! Nothing here is a password or sign-in: those stay in the desktop keyring.

use crate::model::{Folder, MessageFull, MessageSummary};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// Message texts kept at most; the oldest-read go first.
const BODIES_AT_MOST: i64 = 4000;
/// A single message text larger than this is not kept.
const BODY_BYTES_AT_MOST: usize = 3 * 1024 * 1024;

pub struct Store(Mutex<Connection>);

/// Which saved messages a server page speaks for, besides the ones it lists.
#[derive(Clone, Copy)]
pub enum Scope<'a> {
    /// The newest page: everything from its oldest message up to now.
    Head,
    /// A page on its own: only between its oldest and newest message.
    Own,
    /// A page that follows another when walking a folder downwards: from its
    /// oldest message up to (not including) the oldest of the page before.
    Below(&'a str),
}

static STORE: OnceLock<Store> = OnceLock::new();

/// The app's store, once `open` has run. Callers carry on without it if it
/// could not be opened: the app then simply asks the server every time.
pub fn get() -> Option<&'static Store> {
    STORE.get()
}

/// Open (or create) the database in `dir`, readable by this user only.
pub fn open(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    if !dir.exists() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| e.to_string())?;
    }
    let file = dir.join("mail.db");
    let store = Store::at(Connection::open(&file).map_err(|e| e.to_string())?)?;
    for name in ["mail.db", "mail.db-wal", "mail.db-shm"] {
        let _ = std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o600));
    }
    let _ = STORE.set(store);
    Ok(())
}

/// Gmail lists one message under several folders, as "<message>:<folder>".
/// This matches the same message's other listings; for other services'
/// ids it matches nothing.
fn copies(id: &str) -> String {
    match id.split_once(':') {
        Some((message, _)) if !message.is_empty() && message.chars().all(|c| c.is_ascii_hexdigit()) => format!("{message}:%"),
        _ => String::new(),
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Store {
    fn at(db: Connection) -> Result<Store, String> {
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS msgs (account TEXT NOT NULL, folder TEXT NOT NULL, id TEXT NOT NULL, received TEXT NOT NULL, json TEXT NOT NULL, PRIMARY KEY (account, folder, id));
             CREATE INDEX IF NOT EXISTS msgs_by_date ON msgs (account, folder, received DESC);
             CREATE TABLE IF NOT EXISTS bodies (account TEXT NOT NULL, id TEXT NOT NULL, json TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY (account, id));
             CREATE TABLE IF NOT EXISTS folders (account TEXT PRIMARY KEY, json TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS synced (account TEXT NOT NULL, folder TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY (account, folder));
             CREATE TABLE IF NOT EXISTS details (account TEXT NOT NULL, id TEXT NOT NULL, json TEXT NOT NULL, PRIMARY KEY (account, id));
             CREATE TABLE IF NOT EXISTS notes (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .map_err(|e| e.to_string())?;
        Ok(Store(Mutex::new(db)))
    }

    #[cfg(test)]
    fn in_memory() -> Store {
        Store::at(Connection::open_in_memory().expect("memory database")).expect("tables")
    }

    fn db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---- message lists ----

    /// A page of a folder as last seen, newest first.
    pub fn page(&self, account: &str, folder: &str, top: u32, skip: u32) -> Vec<MessageSummary> {
        let db = self.db();
        let Ok(mut q) = db.prepare_cached("SELECT json FROM msgs WHERE account = ?1 AND folder = ?2 ORDER BY received DESC, id LIMIT ?3 OFFSET ?4") else { return vec![] };
        let rows = q.query_map(params![account, folder, top, skip], |r| r.get::<_, String>(0));
        rows.map(|rows| rows.flatten().filter_map(|j| serde_json::from_str(&j).ok()).collect()).unwrap_or_default()
    }

    /// Bring the saved copy of a folder in line with a page the server just
    /// sent. Within the stretch of time the page covers, saved messages the
    /// server no longer lists are dropped (they were moved or deleted
    /// elsewhere); `head` means the page is the newest one, so anything saved
    /// that is newer than it goes too. Returns whether anything changed.
    pub fn reconcile(&self, account: &str, folder: &str, page: &[MessageSummary], scope: Scope) -> bool {
        let head = matches!(scope, Scope::Head);
        let mut db = self.db();
        let Ok(tx) = db.transaction() else { return false };
        let mut changed = false;
        {
            let oldest = page.iter().map(|m| m.received.as_str()).min();
            let newest = page.iter().map(|m| m.received.as_str()).max();
            let stale: Vec<String> = match (oldest, newest) {
                (Some(oldest), Some(newest)) => {
                    let mut q = match tx.prepare("SELECT id FROM msgs WHERE account = ?1 AND folder = ?2 AND received >= ?3 AND (?5 = 0 OR (?5 = 1 AND received <= ?4) OR (?5 = 2 AND received < ?4))") {
                        Ok(q) => q,
                        Err(_) => return false,
                    };
                    let (upper, kind) = match scope {
                        Scope::Head => (newest, 0),
                        Scope::Own => (newest, 1),
                        Scope::Below(before) => (before, 2),
                    };
                    let rows = q.query_map(params![account, folder, oldest, upper, kind], |r| r.get::<_, String>(0));
                    rows.map(|rows| rows.flatten().filter(|id| !page.iter().any(|m| &m.id == id)).collect()).unwrap_or_default()
                }
                // An empty newest page: the folder is empty now.
                _ if head => {
                    let mut q = match tx.prepare("SELECT id FROM msgs WHERE account = ?1 AND folder = ?2") {
                        Ok(q) => q,
                        Err(_) => return false,
                    };
                    let rows = q.query_map(params![account, folder], |r| r.get::<_, String>(0));
                    rows.map(|rows| rows.flatten().collect()).unwrap_or_default()
                }
                _ => vec![],
            };
            for id in &stale {
                changed |= tx.execute("DELETE FROM msgs WHERE account = ?1 AND folder = ?2 AND id = ?3", params![account, folder, id]).unwrap_or(0) > 0;
            }
            for m in page {
                let Ok(json) = serde_json::to_string(m) else { continue };
                let was: Option<String> = tx.query_row("SELECT json FROM msgs WHERE account = ?1 AND folder = ?2 AND id = ?3", params![account, folder, m.id], |r| r.get(0)).optional().unwrap_or(None);
                if was.as_deref() != Some(json.as_str()) {
                    changed = true;
                    let _ = tx.execute("INSERT OR REPLACE INTO msgs (account, folder, id, received, json) VALUES (?1, ?2, ?3, ?4, ?5)", params![account, folder, m.id, m.received, json]);
                }
            }
        }
        tx.commit().is_ok() && changed
    }

    /// Unread, flagged or with-files messages of a saved folder, newest first.
    pub fn filtered(&self, account: &str, folder: &str, filter: &str, top: u32, skip: u32) -> Vec<MessageSummary> {
        let test = match filter {
            "unread" => "json_extract(json, '$.isRead') = 0",
            "flagged" => "json_extract(json, '$.flagged') = 1",
            "files" => "json_extract(json, '$.hasAttachments') = 1",
            _ => return vec![],
        };
        let db = self.db();
        let Ok(mut q) = db.prepare_cached(&format!("SELECT json FROM msgs WHERE account = ?1 AND folder = ?2 AND {test} ORDER BY received DESC, id LIMIT ?3 OFFSET ?4")) else { return vec![] };
        let rows = q.query_map(params![account, folder, top, skip], |r| r.get::<_, String>(0));
        rows.map(|rows| rows.flatten().filter_map(|j| serde_json::from_str(&j).ok()).collect()).unwrap_or_default()
    }

    /// Saved messages of a folder whose sender, recipients, subject or
    /// opening words contain every one of `words`, newest first.
    pub fn search(&self, account: &str, folder: &str, words: &[String], limit: u32) -> Vec<MessageSummary> {
        if words.is_empty() {
            return vec![];
        }
        const HAY: &str = "lower(coalesce(json_extract(json, '$.subject'), '') || ' ' || coalesce(json_extract(json, '$.from.name'), '') || ' ' || coalesce(json_extract(json, '$.from.address'), '') || ' ' || coalesce(json_extract(json, '$.to'), '') || ' ' || coalesce(json_extract(json, '$.preview'), ''))";
        let tests: Vec<String> = (0..words.len()).map(|i| format!("instr({HAY}, ?{}) > 0", i + 4)).collect();
        let sql = format!("SELECT json FROM msgs WHERE account = ?1 AND folder = ?2 AND {} ORDER BY received DESC, id LIMIT ?3", tests.join(" AND "));
        let db = self.db();
        let Ok(mut q) = db.prepare(&sql) else { return vec![] };
        let mut values: Vec<rusqlite::types::Value> = vec![account.to_string().into(), folder.to_string().into(), (limit as i64).into()];
        values.extend(words.iter().map(|w| rusqlite::types::Value::from(w.to_lowercase())));
        let rows = q.query_map(rusqlite::params_from_iter(values), |r| r.get::<_, String>(0));
        rows.map(|rows| rows.flatten().filter_map(|j| serde_json::from_str(&j).ok()).collect()).unwrap_or_default()
    }

    /// Saved messages older than `oldest` are gone from the server: the
    /// folder was walked to its end and stops there.
    pub fn trim_older(&self, account: &str, folder: &str, oldest: &str) -> bool {
        self.db().execute("DELETE FROM msgs WHERE account = ?1 AND folder = ?2 AND received < ?3", params![account, folder, oldest]).unwrap_or(0) > 0
    }

    pub fn has_body(&self, account: &str, id: &str) -> bool {
        self.db().query_row("SELECT 1 FROM bodies WHERE account = ?1 AND id = ?2", params![account, id], |_| Ok(())).optional().unwrap_or(None).is_some()
    }

    /// Add or replace one message (new mail, as it arrives).
    pub fn put(&self, account: &str, m: &MessageSummary) {
        if let Ok(json) = serde_json::to_string(m) {
            let _ = self.db().execute("INSERT OR REPLACE INTO msgs (account, folder, id, received, json) VALUES (?1, ?2, ?3, ?4, ?5)", params![account, m.folder_id, m.id, m.received, json]);
        }
    }

    /// Change the saved copy of a message wherever it is listed.
    pub fn patch(&self, account: &str, id: &str, change: impl Fn(&mut MessageSummary)) {
        let db = self.db();
        let found: Vec<(String, String, String)> = {
            let Ok(mut q) = db.prepare_cached("SELECT folder, json, id FROM msgs WHERE account = ?1 AND (id = ?2 OR id LIKE ?3)") else { return };
            let rows = q.query_map(params![account, id, copies(id)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)));
            rows.map(|rows| rows.flatten().collect()).unwrap_or_default()
        };
        for (folder, json, id) in found {
            let Ok(mut m) = serde_json::from_str::<MessageSummary>(&json) else { continue };
            change(&mut m);
            if let Ok(json) = serde_json::to_string(&m) {
                let _ = db.execute("UPDATE msgs SET json = ?1 WHERE account = ?2 AND folder = ?3 AND id = ?4", params![json, account, folder, id]);
            }
        }
    }

    /// Forget a message that was moved out of a folder.
    pub fn remove(&self, account: &str, id: &str) {
        let db = self.db();
        let _ = db.execute("DELETE FROM msgs WHERE account = ?1 AND id = ?2", params![account, id]);
        let _ = db.execute("DELETE FROM bodies WHERE account = ?1 AND id = ?2", params![account, id]);
    }

    /// Forget a deleted message, in every folder it was listed in.
    pub fn remove_everywhere(&self, account: &str, id: &str) {
        let db = self.db();
        let _ = db.execute("DELETE FROM msgs WHERE account = ?1 AND (id = ?2 OR id LIKE ?3)", params![account, id, copies(id)]);
        let _ = db.execute("DELETE FROM bodies WHERE account = ?1 AND id = ?2", params![account, id]);
    }

    // ---- when a folder was last compared with the server ----

    /// Seconds since this folder's newest page was last checked with the
    /// server; `None` if it never was.
    pub fn age(&self, account: &str, folder: &str) -> Option<i64> {
        let at: Option<i64> = self.db().query_row("SELECT at FROM synced WHERE account = ?1 AND folder = ?2", params![account, folder], |r| r.get(0)).optional().unwrap_or(None);
        at.map(|at| (now() - at).max(0))
    }

    pub fn mark_synced(&self, account: &str, folder: &str) {
        let _ = self.db().execute("INSERT OR REPLACE INTO synced (account, folder, at) VALUES (?1, ?2, ?3)", params![account, folder, now()]);
    }

    /// Something changed this account's mail outside the usual paths: check
    /// every folder with the server the next time it is opened.
    pub fn mark_stale(&self, account: &str) {
        let _ = self.db().execute("DELETE FROM synced WHERE account = ?1", params![account]);
    }

    // ---- message texts ----

    pub fn body(&self, account: &str, id: &str) -> Option<MessageFull> {
        let db = self.db();
        let json: String = db.query_row("SELECT json FROM bodies WHERE account = ?1 AND id = ?2", params![account, id], |r| r.get(0)).optional().unwrap_or(None)?;
        let _ = db.execute("UPDATE bodies SET at = ?1 WHERE account = ?2 AND id = ?3", params![now(), account, id]);
        serde_json::from_str(&json).ok()
    }

    pub fn put_body(&self, account: &str, full: &MessageFull) {
        let Ok(json) = serde_json::to_string(full) else { return };
        if json.len() > BODY_BYTES_AT_MOST {
            return;
        }
        let db = self.db();
        let _ = db.execute("INSERT OR REPLACE INTO bodies (account, id, json, at) VALUES (?1, ?2, ?3, ?4)", params![account, full.summary.id, json, now()]);
        let kept: i64 = db.query_row("SELECT COUNT(*) FROM bodies", [], |r| r.get(0)).unwrap_or(0);
        if kept > BODIES_AT_MOST + 200 {
            let _ = db.execute("DELETE FROM bodies WHERE rowid IN (SELECT rowid FROM bodies ORDER BY at LIMIT ?1)", params![kept - BODIES_AT_MOST]);
        }
    }

    // ---- folder lists ----

    pub fn folders(&self, account: &str) -> Option<Vec<Folder>> {
        let json: String = self.db().query_row("SELECT json FROM folders WHERE account = ?1", params![account], |r| r.get(0)).optional().unwrap_or(None)?;
        serde_json::from_str(&json).ok()
    }

    pub fn put_folders(&self, account: &str, folders: &[Folder]) {
        if let Ok(json) = serde_json::to_string(folders) {
            let _ = self.db().execute("INSERT OR REPLACE INTO folders (account, json) VALUES (?1, ?2)", params![account, json]);
        }
    }

    pub fn forget_folders(&self, account: &str) {
        let _ = self.db().execute("DELETE FROM folders WHERE account = ?1", params![account]);
    }

    // ---- a mail service's own per-message details (Gmail) ----

    pub fn detail(&self, account: &str, id: &str) -> Option<serde_json::Value> {
        let json: String = self.db().query_row("SELECT json FROM details WHERE account = ?1 AND id = ?2", params![account, id], |r| r.get(0)).optional().unwrap_or(None)?;
        serde_json::from_str(&json).ok()
    }

    pub fn put_detail(&self, account: &str, id: &str, value: &serde_json::Value) {
        let _ = self.db().execute("INSERT OR REPLACE INTO details (account, id, json) VALUES (?1, ?2, ?3)", params![account, id, value.to_string()]);
    }

    pub fn forget_detail(&self, account: &str, id: &str) {
        let _ = self.db().execute("DELETE FROM details WHERE account = ?1 AND id = ?2", params![account, id]);
    }

    pub fn forget_details(&self, account: &str) {
        let _ = self.db().execute("DELETE FROM details WHERE account = ?1", params![account]);
    }

    // ---- small remembered values (such as how far changes were followed) ----

    pub fn note(&self, key: &str) -> Option<String> {
        self.db().query_row("SELECT value FROM notes WHERE key = ?1", params![key], |r| r.get(0)).optional().unwrap_or(None)
    }

    pub fn set_note(&self, key: &str, value: &str) {
        let _ = self.db().execute("INSERT OR REPLACE INTO notes (key, value) VALUES (?1, ?2)", params![key, value]);
    }

    // ---- clearing ----

    /// Everything saved for one account (when it is removed).
    pub fn forget_account(&self, account: &str) {
        let db = self.db();
        for table in ["msgs", "bodies", "folders", "synced", "details"] {
            let _ = db.execute(&format!("DELETE FROM {table} WHERE account = ?1"), params![account]);
        }
        let _ = db.execute("DELETE FROM notes WHERE key LIKE ?1", params![format!("%:{account}")]);
    }

    /// Everything, for every account.
    pub fn clear(&self) {
        let db = self.db();
        for table in ["msgs", "bodies", "folders", "synced", "details", "notes"] {
            let _ = db.execute(&format!("DELETE FROM {table}"), []);
        }
        let _ = db.execute_batch("VACUUM;");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str, received: &str) -> MessageSummary {
        MessageSummary { id: id.into(), folder_id: "inbox".into(), received: received.into(), subject: format!("subject {id}"), ..Default::default() }
    }

    fn ids(list: &[MessageSummary]) -> Vec<&str> {
        list.iter().map(|m| m.id.as_str()).collect()
    }

    #[test]
    fn a_saved_folder_comes_back_newest_first_in_pages() {
        let s = Store::in_memory();
        assert!(s.reconcile("a", "inbox", &[m("3", "2026-01-03"), m("2", "2026-01-02"), m("1", "2026-01-01")], Scope::Head));
        assert_eq!(ids(&s.page("a", "inbox", 2, 0)), ["3", "2"]);
        assert_eq!(ids(&s.page("a", "inbox", 2, 2)), ["1"]);
        assert!(s.page("b", "inbox", 2, 0).is_empty());
    }

    #[test]
    fn the_newest_page_adds_new_mail_and_drops_what_left_the_folder() {
        let s = Store::in_memory();
        s.reconcile("a", "inbox", &[m("3", "2026-01-03"), m("2", "2026-01-02"), m("1", "2026-01-01")], Scope::Head);
        // "3" was deleted on a phone and "4" arrived; the server page reaches back to "2".
        assert!(s.reconcile("a", "inbox", &[m("4", "2026-01-04"), m("2", "2026-01-02")], Scope::Head));
        // "1" is older than the page covers, so it is kept.
        assert_eq!(ids(&s.page("a", "inbox", 10, 0)), ["4", "2", "1"]);
        // The same page again changes nothing.
        assert!(!s.reconcile("a", "inbox", &[m("4", "2026-01-04"), m("2", "2026-01-02")], Scope::Head));
    }

    #[test]
    fn an_older_page_only_touches_its_own_stretch_of_time() {
        let s = Store::in_memory();
        s.reconcile("a", "inbox", &[m("5", "2026-01-05"), m("4", "2026-01-04"), m("3", "2026-01-03"), m("2", "2026-01-02"), m("1", "2026-01-01")], Scope::Head);
        assert!(s.reconcile("a", "inbox", &[m("3", "2026-01-03"), m("1", "2026-01-01")], Scope::Own));
        assert_eq!(ids(&s.page("a", "inbox", 10, 0)), ["5", "4", "3", "1"]);
    }

    #[test]
    fn walking_down_a_folder_clears_what_fell_between_pages_and_past_the_end() {
        let s = Store::in_memory();
        s.reconcile("a", "inbox", &[m("6", "2026-01-06"), m("5", "2026-01-05"), m("4", "2026-01-04"), m("3", "2026-01-03"), m("2", "2026-01-02"), m("1", "2026-01-01")], Scope::Head);
        // The server now has only 6, 5, 3 and 2, sent as two pages.
        s.reconcile("a", "inbox", &[m("6", "2026-01-06"), m("5", "2026-01-05")], Scope::Head);
        assert!(s.reconcile("a", "inbox", &[m("3", "2026-01-03"), m("2", "2026-01-02")], Scope::Below("2026-01-05")));
        assert!(s.trim_older("a", "inbox", "2026-01-02"));
        assert_eq!(ids(&s.page("a", "inbox", 10, 0)), ["6", "5", "3", "2"]);
    }

    #[test]
    fn unread_flagged_and_search_are_answered_from_the_saved_copy() {
        let s = Store::in_memory();
        let mut read = m("1", "2026-01-01");
        read.is_read = true;
        let mut starred = m("2", "2026-01-02");
        starred.flagged = true;
        starred.subject = "AWS bill for January".into();
        let mut files = m("3", "2026-01-03");
        files.has_attachments = true;
        files.from = crate::model::Address { name: "Dana".into(), address: "dana@example.com".into() };
        s.reconcile("a", "inbox", &[files, starred, read], Scope::Head);
        assert_eq!(ids(&s.filtered("a", "inbox", "unread", 10, 0)), ["3", "2"]);
        assert_eq!(ids(&s.filtered("a", "inbox", "unread", 10, 1)), ["2"]);
        assert_eq!(ids(&s.filtered("a", "inbox", "flagged", 10, 0)), ["2"]);
        assert_eq!(ids(&s.filtered("a", "inbox", "files", 10, 0)), ["3"]);
        assert_eq!(ids(&s.search("a", "inbox", &["aws".into(), "JANUARY".into()], 10)), ["2"]);
        assert_eq!(ids(&s.search("a", "inbox", &["dana@example".into()], 10)), ["3"]);
        assert!(s.search("a", "inbox", &["nothing-like-this".into()], 10).is_empty());
        assert!(!s.has_body("a", "1"));
    }

    #[test]
    fn an_empty_newest_page_empties_the_folder() {
        let s = Store::in_memory();
        s.reconcile("a", "inbox", &[m("1", "2026-01-01")], Scope::Head);
        assert!(s.reconcile("a", "inbox", &[], Scope::Head));
        assert!(s.page("a", "inbox", 10, 0).is_empty());
    }

    #[test]
    fn changes_made_in_the_app_show_in_the_saved_copy() {
        let s = Store::in_memory();
        s.reconcile("a", "inbox", &[m("2", "2026-01-02"), m("1", "2026-01-01")], Scope::Head);
        s.patch("a", "1", |m| m.is_read = true);
        assert!(s.page("a", "inbox", 10, 0).iter().find(|m| m.id == "1").unwrap().is_read);
        s.remove("a", "2");
        assert_eq!(ids(&s.page("a", "inbox", 10, 0)), ["1"]);
        // One Gmail message listed in two folders changes, and goes, in both.
        s.put("a", &MessageSummary { id: "18f:INBOX".into(), folder_id: "INBOX".into(), received: "2026-01-05".into(), ..Default::default() });
        s.put("a", &MessageSummary { id: "18f:Label_1".into(), folder_id: "Label_1".into(), received: "2026-01-05".into(), ..Default::default() });
        s.patch("a", "18f:INBOX", |m| m.is_read = true);
        assert!(s.page("a", "Label_1", 10, 0)[0].is_read);
        s.remove_everywhere("a", "18f:INBOX");
        assert!(s.page("a", "Label_1", 10, 0).is_empty() && s.page("a", "INBOX", 10, 0).is_empty());
        s.put("a", &m("9", "2026-01-09"));
        assert_eq!(ids(&s.page("a", "inbox", 10, 0)), ["9", "1"]);
    }

    #[test]
    fn message_texts_folders_and_notes_are_kept_per_account() {
        let s = Store::in_memory();
        let full = MessageFull { summary: m("1", "2026-01-01"), body_html: "<p>hello</p>".into(), ..Default::default() };
        s.put_body("a", &full);
        assert_eq!(s.body("a", "1").unwrap().body_html, "<p>hello</p>");
        assert!(s.body("b", "1").is_none());
        s.put_folders("a", &[Folder { id: "inbox".into(), name: "Inbox".into(), parent_id: None, depth: 0, unread: 3, total: 9, well_known: Some("inbox".into()) }]);
        assert_eq!(s.folders("a").unwrap()[0].unread, 3);
        s.put_detail("a", "x", &serde_json::json!({ "id": "x" }));
        s.set_note("history:a", "42");
        assert!(s.age("a", "inbox").is_none());
        s.mark_synced("a", "inbox");
        assert!(s.age("a", "inbox").unwrap() < 5);
        s.forget_account("a");
        assert!(s.body("a", "1").is_none() && s.folders("a").is_none() && s.detail("a", "x").is_none() && s.note("history:a").is_none() && s.age("a", "inbox").is_none());
    }
}
