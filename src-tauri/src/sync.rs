//! Downloading mail ahead of time.
//!
//! In the background, slowly, each folder of each account is walked from its
//! newest message downwards and saved on this computer (see `store`). After
//! that a folder is walked again only when its message counts change, and
//! then only as far as something actually differs. The pace is deliberately
//! gentle so the mail services never see a burst.

use super::{AppState, Backend};
use crate::model::Folder;
use crate::store::{self, Scope};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

/// Messages kept per folder, counted from the newest.
const KEEP_PER_FOLDER: u32 = 2000;
const PAGE: u32 = 50;
/// Rest between two pages of one folder.
const BETWEEN_PAGES: Duration = Duration::from_millis(2000);
/// Rest between two rounds over all accounts.
const BETWEEN_ROUNDS: Duration = Duration::from_secs(240);
/// A folder whose counts never change is still walked in full this often.
const FULL_WALK_EVERY_SECONDS: i64 = 6 * 3600;
/// Message texts fetched ahead per account in one round (newest Inbox mail).
const TEXTS_PER_ROUND: usize = 40;

/// How far a folder has been saved.
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Walk {
    /// "total/unread" as the folder stood when it was last walked.
    counts: String,
    full_at: i64,
    /// Messages saved, from the newest down, without gaps.
    pub depth: u32,
    /// The walk reached the folder's last message.
    pub complete: bool,
}

fn key(account: &str, folder: &str) -> String {
    format!("walk|{folder}:{account}")
}

/// How far this folder is saved, if it has been walked at all.
pub fn coverage(account: &str, folder: &str) -> Option<Walk> {
    serde_json::from_str(&store::get()?.note(&key(account, folder))?).ok()
}

/// Whether the saved copy reaches at least `upto` messages into the folder.
pub fn covers(account: &str, folder: &str, upto: u32) -> bool {
    coverage(account, folder).is_some_and(|w| w.complete || w.depth >= upto)
}

/// The order folders are downloaded in: what people open first, first.
fn rank(f: &Folder) -> u8 {
    match f.well_known.as_deref() {
        Some("inbox") => 0,
        Some("sentitems") => 1,
        Some("drafts") => 2,
        None => 3,
        Some("archive") => 4,
        Some("junkemail") => 5,
        _ => 6,
    }
}

pub async fn run(app: AppHandle) {
    tokio::time::sleep(Duration::from_secs(45)).await;
    loop {
        round(&app).await;
        tokio::time::sleep(BETWEEN_ROUNDS).await;
    }
}

async fn round(app: &AppHandle) {
    let Some(kept) = store::get() else { return };
    let state = app.state::<AppState>();
    let backends: Vec<(String, Arc<Backend>)> = state.backends.read().await.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (account, backend) in backends {
        let folders = match kept.folders(&account) {
            Some(list) => list,
            None => match each!(&*backend, b => b.folder_counts().await) {
                Ok(list) => {
                    kept.put_folders(&account, &list);
                    list
                }
                Err(_) => continue,
            },
        };
        // Gmail's "All Mail" repeats every other folder; it is left to the server.
        let mut order: Vec<&Folder> = folders.iter().filter(|f| !(f.well_known.as_deref() == Some("archive") && f.total == 0)).collect();
        order.sort_by_key(|f| rank(f));
        let (mut walked, mut pages) = (0, 0);
        for f in order {
            match walk(app, &backend, &account, f).await {
                Ok(0) => {}
                Ok(n) => {
                    walked += 1;
                    pages += n;
                }
                // Refused or offline: leave this account until the next round.
                Err(e) => {
                    eprintln!("[sync] paused for one account: {e}");
                    break;
                }
            }
        }
        if walked > 0 {
            eprintln!("[sync] {walked} folders brought up to date ({pages} pages)");
        }
        texts(&backend, &account, &folders).await;
    }
}

/// Save one folder, newest first. Returns how many pages were asked for.
async fn walk(app: &AppHandle, backend: &Arc<Backend>, account: &str, f: &Folder) -> Result<u32, String> {
    let Some(kept) = store::get() else { return Ok(0) };
    let now = chrono::Utc::now().timestamp();
    let counts = format!("{}/{}", f.total, f.unread);
    let was = coverage(account, &f.id).unwrap_or_default();
    let full = was.full_at == 0 || now - was.full_at > FULL_WALK_EVERY_SECONDS;
    if !full && was.counts == counts {
        return Ok(0);
    }
    // New Inbox mail goes past the account's rules before it is saved here,
    // so mail a rule files elsewhere is never shown in the Inbox first.
    if f.well_known.as_deref() == Some("inbox") && app.state::<AppState>().uses_local_rules(account) {
        super::poll_one(app, account, backend).await;
    }
    let (mut skip, mut pages, mut quiet, mut changed, mut complete) = (0u32, 0u32, 0u32, false, false);
    let mut above: Option<String> = None;
    while skip < KEEP_PER_FOLDER {
        if pages > 0 {
            tokio::time::sleep(BETWEEN_PAGES).await;
        }
        let page = each!(&**backend, b => b.messages(&f.id, PAGE, skip).await)?;
        pages += 1;
        if page.is_empty() {
            match above.as_deref() {
                // The folder ends here: anything saved beyond is gone.
                Some(oldest) => changed |= kept.trim_older(account, &f.id, oldest),
                None => changed |= kept.reconcile(account, &f.id, &[], Scope::Head),
            }
            complete = true;
            break;
        }
        let differs = kept.reconcile(account, &f.id, &page, above.as_deref().map_or(Scope::Head, Scope::Below));
        if skip == 0 {
            kept.mark_synced(account, &f.id);
        }
        changed |= differs;
        quiet = if differs { 0 } else { quiet + 1 };
        above = page.iter().map(|m| m.received.clone()).min();
        skip += PAGE;
        // Between full walks, stop once the server and the saved copy agree
        // for a few pages running: the rest is very likely unchanged too.
        if !full && quiet >= 3 {
            break;
        }
    }
    let finished = complete || skip >= KEEP_PER_FOLDER;
    let next = Walk {
        counts,
        full_at: if full && finished { now } else { was.full_at },
        depth: if full || complete { skip } else { was.depth.max(skip) },
        complete: if full || complete { complete } else { was.complete },
    };
    if let Ok(json) = serde_json::to_string(&next) {
        kept.set_note(&key(account, &f.id), &json);
    }
    if changed {
        let _ = app.emit("mail:synced", serde_json::json!({ "account": account, "folderId": f.id }));
    }
    Ok(pages)
}

/// Fetch the text of the newest Inbox messages that are not saved yet, so
/// they open at once and can be read without a connection.
async fn texts(backend: &Arc<Backend>, account: &str, folders: &[Folder]) {
    let Some(kept) = store::get() else { return };
    let Some(inbox) = folders.iter().find(|f| f.well_known.as_deref() == Some("inbox")) else { return };
    // Asked for once per run: a text too large to keep is not fetched again and again.
    static TRIED: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);
    let tried = |id: &str| TRIED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).contains(&format!("{account}/{id}"));
    let wanted: Vec<String> = kept.page(account, &inbox.id, 150, 0).into_iter().map(|m| m.id).filter(|id| !kept.has_body(account, id) && !tried(id)).take(TEXTS_PER_ROUND).collect();
    for id in wanted {
        TRIED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(format!("{account}/{id}"));
        match each!(&**backend, b => b.message(&id).await) {
            Ok(full) => kept.put_body(account, &full),
            Err(_) => return,
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
}
