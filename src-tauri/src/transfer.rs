//! Mail in and out of a file.
//!
//! Export writes whole messages, exactly as the server holds them, into one
//! mailbox file (mbox), the format Thunderbird and most other mail apps read.
//! Import reads such a file (or a single .eml message) and uploads every
//! message into an account, so it then lives on the server like other mail.
//!
//! Each exported message carries a few extra header lines saying which folder
//! it came from and whether it was read or flagged, so an import can put
//! everything back where it was.

use super::*;
use std::collections::HashSet;
use std::io::{BufRead, BufReader, BufWriter, Write};

const FOLDER: &str = "X-Postie-Folder";
const KIND: &str = "X-Postie-Folder-Kind";

// ---- the file format ----

/// One message read from a file.
#[derive(Debug, Default, PartialEq)]
pub struct Entry {
    /// The folder path it was exported from, when the file says.
    pub folder: Option<String>,
    /// inbox, sentitems, archive… when the folder was one of those.
    pub kind: Option<String>,
    pub read: bool,
    pub flagged: bool,
    /// The message itself, with network line endings.
    pub raw: Vec<u8>,
}

/// Header values are kept to plain characters; anything else is written as %XX.
fn enc(value: &str) -> String {
    value.bytes().map(|b| if b.is_ascii_graphic() && b != b'%' || b == b' ' { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn dec(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%' && i + 2 < bytes.len()).then(|| value.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A line that would be mistaken for the start of the next message.
fn looks_like_separator(line: &[u8]) -> bool {
    let rest = &line[line.iter().take_while(|b| **b == b'>').count()..];
    rest.starts_with(b"From ")
}

/// Add one message to a mailbox file.
pub fn write_entry(out: &mut impl Write, folder: &str, kind: Option<&str>, read: bool, flagged: bool, received: &str, raw: &[u8]) -> std::io::Result<()> {
    let when = chrono::DateTime::parse_from_rfc3339(received).map(|d| d.with_timezone(&chrono::Utc)).unwrap_or_else(|_| chrono::Utc::now());
    writeln!(out, "From MAILER-DAEMON {}", when.format("%a %b %e %H:%M:%S %Y"))?;
    writeln!(out, "{FOLDER}: {}", enc(folder))?;
    if let Some(kind) = kind {
        writeln!(out, "{KIND}: {}", enc(kind))?;
    }
    writeln!(out, "Status: {}", if read { "RO" } else { "O" })?;
    if flagged {
        writeln!(out, "X-Status: F")?;
    }
    for line in raw.split(|b| *b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if looks_like_separator(line) {
            out.write_all(b">")?;
        }
        out.write_all(line)?;
        out.write_all(b"\n")?;
    }
    // `split` yields a last empty piece when the message ends in a newline,
    // which already wrote the blank line that closes a message.
    if !raw.ends_with(b"\n") {
        out.write_all(b"\n")?;
    }
    Ok(())
}

/// Reads the messages of a mailbox file one at a time, so a file of any size
/// can be imported without holding it in memory.
pub struct Reader<R: BufRead> {
    src: R,
    /// Whether the file is a mailbox (several messages) or one bare message.
    mailbox: Option<bool>,
    done: bool,
}

impl<R: BufRead> Reader<R> {
    pub fn new(src: R) -> Self {
        Reader { src, mailbox: None, done: false }
    }
}

impl<R: BufRead> Iterator for Reader<R> {
    type Item = std::io::Result<Entry>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let mut lines: Vec<Vec<u8>> = Vec::new();
        loop {
            let mut line = Vec::new();
            match self.src.read_until(b'\n', &mut line) {
                Err(e) => {
                    self.done = true;
                    return Some(Err(e));
                }
                Ok(0) => {
                    self.done = true;
                    break;
                }
                Ok(_) => {}
            }
            while matches!(line.last(), Some(b'\n' | b'\r')) {
                line.pop();
            }
            let mailbox = *self.mailbox.get_or_insert_with(|| line.starts_with(b"From "));
            if mailbox && line.starts_with(b"From ") {
                if lines.is_empty() {
                    continue;
                }
                break;
            }
            if mailbox && looks_like_separator(&line) {
                line.remove(0);
            }
            lines.push(line);
        }
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        if lines.is_empty() {
            return if self.done { None } else { self.next() };
        }
        match entry_from(lines) {
            Some(entry) => Some(Ok(entry)),
            // Marked as deleted by the app that wrote the file.
            None => self.next(),
        }
    }
}

/// Take the bookkeeping header lines out of a message and note what they said.
fn entry_from(lines: Vec<Vec<u8>>) -> Option<Entry> {
    let mut entry = Entry { read: true, ..Default::default() };
    let mut raw = Vec::with_capacity(lines.iter().map(|l| l.len() + 2).sum());
    let (mut in_headers, mut dropping, mut status_seen) = (true, false, false);
    for line in &lines {
        if in_headers {
            if line.is_empty() {
                in_headers = false;
            } else if line[0] == b' ' || line[0] == b'\t' {
                if dropping {
                    continue;
                }
            } else {
                let text = String::from_utf8_lossy(line);
                let (name, value) = text.split_once(':').map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_string())).unwrap_or_default();
                dropping = true;
                match name.as_str() {
                    "x-postie-folder" => entry.folder = entry.folder.take().or_else(|| Some(dec(&value)).filter(|v| !v.is_empty())),
                    "x-postie-folder-kind" => entry.kind = entry.kind.take().or_else(|| Some(dec(&value)).filter(|v| !v.is_empty())),
                    "status" if !status_seen => {
                        status_seen = true;
                        entry.read = value.contains('R');
                    }
                    "status" => {}
                    "x-status" => entry.flagged |= value.contains('F'),
                    // Thunderbird's own marks: 1 read, 4 flagged, 8 deleted.
                    "x-mozilla-status" => {
                        let bits = u32::from_str_radix(&value, 16).unwrap_or(1);
                        if bits & 8 != 0 {
                            return None;
                        }
                        status_seen = true;
                        entry.read = bits & 1 != 0;
                        entry.flagged |= bits & 4 != 0;
                    }
                    "x-mozilla-status2" | "x-mozilla-keys" => {}
                    _ => dropping = false,
                }
                if dropping {
                    continue;
                }
            }
        }
        raw.extend_from_slice(line);
        raw.extend_from_slice(b"\r\n");
    }
    entry.raw = raw;
    Some(entry)
}

/// How many messages a file holds, for the progress bar.
fn count(mut src: impl BufRead) -> std::io::Result<u32> {
    let (mut n, mut first, mut line) = (0u32, true, Vec::new());
    loop {
        line.clear();
        if src.read_until(b'\n', &mut line)? == 0 {
            return Ok(n);
        }
        if first && !line.starts_with(b"From ") {
            return Ok(1);
        }
        first = false;
        if line.starts_with(b"From ") {
            n += 1;
        }
    }
}

// ---- files protected by a password ----
//
// A protected file is an ordinary mailbox file encrypted in the open "age"
// format, so it can also be opened without Postie, with the age tool.

const AGE_MARK: &[u8] = b"age-encryption.org/v1";

enum Sink {
    Plain(BufWriter<std::fs::File>),
    Locked(age::stream::StreamWriter<BufWriter<std::fs::File>>),
}

impl Sink {
    fn new(file: std::fs::File, password: Option<&str>) -> std::io::Result<Sink> {
        let out = BufWriter::new(file);
        Ok(match password {
            Some(p) => Sink::Locked(age::Encryptor::with_user_passphrase(age::secrecy::SecretString::from(p.to_string())).wrap_output(out)?),
            None => Sink::Plain(out),
        })
    }

    /// A protected file is only complete once this has run.
    fn finish(self) -> std::io::Result<()> {
        match self {
            Sink::Plain(mut out) => out.flush(),
            Sink::Locked(out) => out.finish()?.flush(),
        }
    }
}

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Sink::Plain(out) => out.write(buf),
            Sink::Locked(out) => out.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Sink::Plain(out) => out.flush(),
            Sink::Locked(out) => out.flush(),
        }
    }
}

/// Open a mail file for reading, unlocking it first if it is protected.
fn source(path: &Path, password: Option<&str>) -> Res<Box<dyn BufRead + Send>> {
    let mut file = BufReader::new(std::fs::File::open(path).map_err(|e| format!("The file couldn't be read: {e}"))?);
    if !file.fill_buf().map_err(|e| format!("The file couldn't be read: {e}"))?.starts_with(AGE_MARK) {
        return Ok(Box::new(file));
    }
    let password = password.ok_or("This file is protected by a password. Type it in the password box and try again.")?;
    let identity = age::scrypt::Identity::new(age::secrecy::SecretString::from(password.to_string()));
    let locked = age::Decryptor::new_buffered(file).map_err(|_| "This protected file is damaged or was not made by Postie.".to_string())?;
    match locked.decrypt(std::iter::once(&identity as &dyn age::Identity)) {
        Ok(plain) => Ok(Box::new(BufReader::new(plain))),
        Err(age::DecryptError::Io(e)) => Err(format!("The file couldn't be read: {e}")),
        Err(_) => Err("That password doesn't open this file.".into()),
    }
}

// ---- running a transfer ----

static BUSY: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

/// Only one export or import runs at a time.
struct Turn;

impl Turn {
    fn take() -> Res<Turn> {
        if BUSY.swap(true, Ordering::SeqCst) {
            return Err("An export or import is already running.".into());
        }
        STOP.store(false, Ordering::SeqCst);
        Ok(Turn)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

#[derive(serde::Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    done: u32,
    skipped: u32,
    stopped: bool,
    /// The first thing that went wrong, when messages were skipped.
    problem: String,
}

fn progress(app: &AppHandle, done: u32, total: u32, note: &str) {
    let _ = app.emit("transfer:progress", serde_json::json!({ "done": done, "total": total.max(done), "note": note }));
}

/// "Projects/2024" for a folder nested under another.
fn path_of(folders: &[Folder], id: &str) -> String {
    let mut parts = Vec::new();
    let mut at = folders.iter().find(|f| f.id == id);
    while let Some(f) = at {
        parts.push(f.name.clone());
        at = f.parent_id.as_deref().and_then(|p| folders.iter().find(|x| x.id == p));
        if parts.len() > 20 {
            break;
        }
    }
    parts.reverse();
    parts.join("/")
}

#[tauri::command]
pub async fn stop_transfer() -> Res<()> {
    STOP.store(true, Ordering::SeqCst);
    Ok(())
}

/// Write one folder, or every folder of an account, into a mailbox file.
#[tauri::command]
pub async fn export_mail(app: AppHandle, state: State<'_, AppState>, account: String, folder_id: Option<String>, path: String, password: Option<String>) -> Res<Outcome> {
    use std::os::unix::fs::OpenOptionsExt;
    let _turn = Turn::take()?;
    let backend = state.backend(&account).await?;
    let folders = each!(&*backend, b => b.folders().await)?;
    let mut chosen: Vec<&Folder> = match &folder_id {
        Some(id) => folders.iter().filter(|f| &f.id == id).collect(),
        // Junk and deleted mail stay behind. Catch-all folders go last, so a
        // message also filed elsewhere is recorded under its real folder.
        None => folders.iter().filter(|f| !matches!(f.well_known.as_deref(), Some("junkemail" | "deleteditems"))).collect(),
    };
    if chosen.is_empty() {
        return Err("That folder is no longer there.".into());
    }
    chosen.sort_by_key(|f| (f.well_known.as_deref() == Some("archive")) as u8 * 2 + (f.id == "STARRED") as u8);
    let total: u32 = chosen.iter().map(|f| f.total).sum();
    // Gmail lists one message under each of its labels, as "<message>:<label>".
    let one_per_message = matches!(&*backend, Backend::Gmail(_));

    let file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path).map_err(|e| format!("The file couldn't be created: {e}"))?;
    let password = password.filter(|p| !p.is_empty());
    let mut out = Sink::new(file, password.as_deref()).map_err(|e| format!("The file couldn't be created: {e}"))?;
    let mut result = Outcome::default();
    let mut seen: HashSet<String> = HashSet::new();
    'folders: for folder in chosen {
        let name = path_of(&folders, &folder.id);
        let mut skip = 0u32;
        loop {
            let page = match each!(&*backend, b => b.messages(&folder.id, 100, skip).await) {
                Ok(page) => page,
                Err(e) => {
                    if result.problem.is_empty() {
                        result.problem = format!("{name}: {e}");
                    }
                    result.skipped += folder.total.saturating_sub(skip);
                    break;
                }
            };
            if page.is_empty() {
                break;
            }
            skip += page.len() as u32;
            for m in &page {
                if STOP.load(Ordering::SeqCst) {
                    result.stopped = true;
                    break 'folders;
                }
                let key = if one_per_message { m.id.split(':').next().unwrap_or(&m.id).to_string() } else { m.id.clone() };
                if !seen.insert(key) {
                    continue;
                }
                match each!(&*backend, b => b.raw(&m.id).await) {
                    Ok(raw) => {
                        write_entry(&mut out, &name, folder.well_known.as_deref(), m.is_read, m.flagged, &m.received, &raw).map_err(|e| format!("Writing the file failed: {e}"))?;
                        result.done += 1;
                    }
                    Err(e) => {
                        result.skipped += 1;
                        if result.problem.is_empty() {
                            result.problem = e;
                        }
                    }
                }
                progress(&app, result.done + result.skipped, total, &name);
            }
        }
    }
    out.finish().map_err(|e| format!("Writing the file failed: {e}"))?;
    Ok(result)
}

/// The folder an imported message goes to when folders are being put back:
/// the account's own Inbox, Sent… for those, otherwise the folder of the same
/// path, made if it is missing.
async fn place(backend: &Backend, folders: &mut Vec<Folder>, entry: &Entry) -> Res<Option<String>> {
    if let Some(kind) = entry.kind.as_deref().filter(|k| *k != "drafts") {
        if let Some(f) = folders.iter().find(|f| f.well_known.as_deref() == Some(kind)) {
            return Ok(Some(f.id.clone()));
        }
    }
    let Some(path) = entry.folder.as_deref() else { return Ok(None) };
    let mut parent: Option<String> = None;
    let mut so_far = String::new();
    for part in path.split('/').map(str::trim).filter(|p| !p.is_empty()) {
        if !so_far.is_empty() {
            so_far.push('/');
        }
        so_far.push_str(part);
        let find = |folders: &[Folder]| folders.iter().find(|f| path_of(folders, &f.id).eq_ignore_ascii_case(&so_far)).map(|f| f.id.clone());
        let id = match find(folders) {
            Some(id) => id,
            None => {
                each!(backend, b => b.create_folder(part, parent.as_deref()).await)?;
                *folders = each!(backend, b => b.folders().await)?;
                find(folders).ok_or_else(|| format!("The folder \"{so_far}\" couldn't be made."))?
            }
        };
        parent = Some(id);
    }
    Ok(parent)
}

/// Upload the messages of a mailbox file (or one .eml message) into an account.
#[tauri::command]
pub async fn import_mail(app: AppHandle, state: State<'_, AppState>, account: String, folder_id: String, path: String, keep_folders: bool, password: Option<String>) -> Res<Outcome> {
    let _turn = Turn::take()?;
    let backend = state.backend(&account).await?;
    let file = Path::new(&path);
    let password = password.filter(|p| !p.is_empty());
    let total = count(source(file, password.as_deref())?).map_err(|e| format!("The file couldn't be read: {e}"))?;
    let reader = Reader::new(source(file, password.as_deref())?);
    let mut folders = each!(&*backend, b => b.folders().await)?;
    let mut result = Outcome::default();
    for entry in reader {
        if STOP.load(Ordering::SeqCst) {
            result.stopped = true;
            break;
        }
        let entry = entry.map_err(|e| format!("The file couldn't be read: {e}"))?;
        let target = if keep_folders { place(&backend, &mut folders, &entry).await } else { Ok(None) };
        let sent = match target {
            Ok(target) => {
                let target = target.unwrap_or_else(|| folder_id.clone());
                each!(&*backend, b => b.import(&target, &entry.raw, entry.read, entry.flagged).await)
            }
            Err(e) => Err(e),
        };
        match sent {
            Ok(()) => result.done += 1,
            Err(e) => {
                result.skipped += 1;
                if result.problem.is_empty() {
                    result.problem = e;
                }
            }
        }
        progress(&app, result.done + result.skipped, total, entry.folder.as_deref().unwrap_or(""));
    }
    if let Some(kept) = store::get() {
        kept.forget_folders(&account);
        kept.mark_stale(&account);
    }
    let _ = app.emit("mail:changed", &account);
    Ok(result)
}

// ---- where the local copy is kept ----

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Storage {
    /// The folder in use now.
    dir: String,
    standard: String,
    is_standard: bool,
    bytes: u64,
    encrypted: bool,
    /// A chosen folder that couldn't be opened at start-up, if any.
    unreachable: Option<String>,
}

#[tauri::command]
pub async fn mail_storage(app: AppHandle, state: State<'_, AppState>) -> Res<Storage> {
    let standard = app.path().app_data_dir().map_err(err)?;
    let dir = store::folder().unwrap_or_else(|| standard.clone());
    let bytes = ["mail.db", "mail.db-wal"].iter().filter_map(|n| std::fs::metadata(dir.join(n)).ok()).map(|m| m.len()).sum();
    let wanted = lock(&state.store).mail_dir.clone().filter(|w| Path::new(w) != dir);
    Ok(Storage { is_standard: dir == standard, dir: dir.to_string_lossy().into_owned(), standard: standard.to_string_lossy().into_owned(), bytes, encrypted: store::encrypted(), unreachable: wanted })
}

/// Move the local copy of mail to another folder (`None` puts it back in the
/// standard place) and keep using it there from now on.
#[tauri::command]
pub async fn set_mail_dir(app: AppHandle, state: State<'_, AppState>, dir: Option<String>) -> Res<()> {
    let standard = app.path().app_data_dir().map_err(err)?;
    let target = dir.as_deref().map(PathBuf::from).unwrap_or_else(|| standard.clone());
    if !target.is_absolute() {
        return Err("Choose a folder by its full path.".into());
    }
    let moved = target.clone();
    tauri::async_runtime::spawn_blocking(move || store::relocate(&moved)).await.map_err(err)??;
    let keep = (target != standard).then(|| target.to_string_lossy().into_owned());
    state.update(|s| s.mail_dir = keep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all(bytes: &[u8]) -> Vec<Entry> {
        Reader::new(bytes).map(|e| e.unwrap()).collect()
    }

    #[test]
    fn a_message_survives_a_round_trip() {
        let raw = b"From: Ana <ana@example.com>\r\nSubject: Hello\r\n\r\nFirst line\r\nFrom here on it gets tricky\r\n>From an older reply\r\n";
        let mut file = Vec::new();
        write_entry(&mut file, "Projects/Caf\u{e9} 100%", Some("inbox"), false, true, "2024-03-05T10:20:30Z", raw).unwrap();
        write_entry(&mut file, "Sent", None, true, false, "2024-03-06T10:20:30Z", b"Subject: Two\r\n\r\nBody").unwrap();
        let text = String::from_utf8_lossy(&file).into_owned();
        assert!(text.starts_with("From MAILER-DAEMON Tue Mar  5 10:20:30 2024\n"));
        assert!(text.contains("\n>From here on"));
        assert!(text.contains("\n>>From an older"));

        let back = read_all(&file);
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].folder.as_deref(), Some("Projects/Caf\u{e9} 100%"));
        assert_eq!(back[0].kind.as_deref(), Some("inbox"));
        assert!(!back[0].read && back[0].flagged);
        assert_eq!(back[0].raw, raw);
        assert_eq!(back[1].folder.as_deref(), Some("Sent"));
        assert!(back[1].read && !back[1].flagged);
        assert_eq!(back[1].raw, b"Subject: Two\r\n\r\nBody\r\n");
    }

    #[test]
    fn a_protected_file_opens_only_with_its_password() {
        let path = std::env::temp_dir().join(format!("postie-locked-{}.mbox.age", std::process::id()));
        let mut out = Sink::new(std::fs::File::create(&path).unwrap(), Some("correct horse")).unwrap();
        write_entry(&mut out, "Inbox", Some("inbox"), true, false, "2024-03-05T10:20:30Z", b"Subject: Secret plans\r\n\r\nBody").unwrap();
        out.finish().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(AGE_MARK) && !bytes.windows(12).any(|w| w == b"Secret plans"));

        assert!(source(&path, None).is_err_and(|e| e.contains("protected")));
        assert!(source(&path, Some("wrong")).is_err_and(|e| e.contains("password doesn't")));
        assert_eq!(count(source(&path, Some("correct horse")).unwrap()).unwrap(), 1);
        let back: Vec<Entry> = Reader::new(source(&path, Some("correct horse")).unwrap()).map(|e| e.unwrap()).collect();
        assert_eq!(back[0].raw, b"Subject: Secret plans\r\n\r\nBody\r\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_single_message_file_is_one_message() {
        let back = read_all(b"Subject: Alone\n\nFrom the top\nBye\n");
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].raw, b"Subject: Alone\r\n\r\nFrom the top\r\nBye\r\n");
        assert!(back[0].read && back[0].folder.is_none());
    }

    #[test]
    fn mailboxes_from_other_apps_are_understood() {
        let file = b"From - Mon Jan  1 00:00:00 2024\nX-Mozilla-Status: 0000\nX-Mozilla-Status2: 00000000\nSubject: Unread\n\nA\n\nFrom - Mon Jan  1 00:00:00 2024\nX-Mozilla-Status: 0009\nSubject: Deleted\n\nB\n\nFrom - Mon Jan  1 00:00:00 2024\nX-Mozilla-Status: 0005\nSubject: Starred\n folded\n\nC\n";
        let back = read_all(file);
        assert_eq!(back.len(), 2);
        assert!(!back[0].read);
        assert_eq!(back[0].raw, b"Subject: Unread\r\n\r\nA\r\n");
        assert!(back[1].read && back[1].flagged);
        assert_eq!(back[1].raw, b"Subject: Starred\r\n folded\r\n\r\nC\r\n");
    }

    #[test]
    fn status_words_in_the_text_are_left_alone() {
        let back = read_all(b"From x\nSubject: S\n\nStatus: fine\nX-Status: F\n");
        assert_eq!(back[0].raw, b"Subject: S\r\n\r\nStatus: fine\r\nX-Status: F\r\n");
        assert!(!back[0].flagged);
    }
}
