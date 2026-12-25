//! How the app fits into the desktop: its alert sound, starting on login,
//! being the default mail app, the app lock, and PGP through the system's gpg.

use crate::model::{err, Prefs, Res};
use serde::Serialize;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const SOUND_DIR: &str = "/usr/share/sounds/freedesktop/stereo";

/// The sound file a preference names: a stock sound, or a file of the person's own.
pub fn sound_path(choice: &str) -> PathBuf {
    if choice.starts_with('/') {
        return PathBuf::from(choice);
    }
    let clean: String = choice.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    PathBuf::from(format!("{SOUND_DIR}/{}.oga", if clean.is_empty() { "complete" } else { &clean }))
}

/// The stock sounds worth offering as a mail alert.
pub fn stock_sounds() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(SOUND_DIR)
        .map(|dir| dir.flatten().filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".oga").map(String::from)).collect())
        .unwrap_or_default();
    names.retain(|n| !n.starts_with("audio-") && !n.starts_with("phone-") && n != "alarm-clock-elapsed");
    names.sort();
    names
}

/// Play the alert. The file is played directly: asking the desktop for an
/// "event sound" can succeed without making any noise.
pub fn play_sound(prefs: &Prefs) {
    if !prefs.sound_enabled {
        return;
    }
    let file = sound_path(&prefs.sound).to_string_lossy().into_owned();
    let volume = format!("{:.2}", prefs.sound_volume.clamp(10, 200) as f32 / 100.0);
    std::thread::spawn(move || {
        let pulse = ((volume.parse::<f32>().unwrap_or(1.0) * 65536.0) as u32).to_string();
        let tries: [(&str, Vec<&str>); 2] = [("pw-play", vec!["--volume", &volume, &file]), ("paplay", vec!["--volume", &pulse, &file])];
        for (program, args) in tries {
            match Command::new(program).args(&args).output() {
                Ok(out) if out.status.success() => return,
                Ok(out) => eprintln!("[mail] {program} could not play the alert sound: {}", String::from_utf8_lossy(&out.stderr).trim()),
                Err(e) => eprintln!("[mail] {program} could not be started: {e}"),
            }
        }
    });
}

// ---- starting on login, and being the default mail app ----

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Integration {
    pub autostart: bool,
    pub default_mail: bool,
    pub gpg: bool,
    /// Addresses that have a private key, so can sign and decrypt.
    pub gpg_keys: Vec<String>,
}

const ICON_512: &str = ".local/share/icons/hicolor/512x512/apps/postie.png";

fn home() -> Res<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| "Couldn't find your home folder.".to_string())
}

fn autostart_file() -> Res<PathBuf> {
    Ok(home()?.join(".config/autostart/postie.desktop"))
}

fn launcher_file() -> Res<PathBuf> {
    Ok(home()?.join(".local/share/applications/postie.desktop"))
}

fn desktop_entry(extra: &str) -> Res<String> {
    let exe = std::env::current_exe().map_err(err)?;
    // The picture is named by its full path, so it shows even when the
    // desktop's list of icons is out of date.
    let icon = home()?.join(ICON_512);
    let icon = if icon.exists() { icon.display().to_string() } else { "postie".to_string() };
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=Postie\nComment=Mail client\nExec=\"{}\" %u\nIcon={icon}\nStartupWMClass=postie\nTerminal=false\nCategories=Network;Email;\n{extra}",
        exe.display()
    ))
}

/// Put the app's picture where the desktop looks for icons, so the launcher
/// and the window list show it rather than a placeholder.
fn install_icon() -> Res<()> {
    let icons = home()?.join(".local/share/icons/hicolor");
    let mut added = false;
    for (size, bytes) in [("256x256", &include_bytes!("../icons/128x128@2x.png")[..]), ("512x512", &include_bytes!("../icons/icon.png")[..])] {
        let path = icons.join(size).join("apps/postie.png");
        if std::fs::read(&path).is_ok_and(|have| have == bytes) {
            continue;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        std::fs::write(&path, bytes).map_err(err)?;
        added = true;
    }
    // An icon list older than our picture doesn't know about it yet.
    let age = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let behind = match (age(icons.join("icon-theme.cache")), age(icons.join("512x512/apps/postie.png"))) {
        (Some(list), Some(picture)) => list < picture,
        _ => false,
    };
    if added || behind {
        // The desktop keeps a list of the icons in this folder; bring it up to
        // date, or at least mark it as old so it is read again.
        if !Command::new("gtk-update-icon-cache").args(["-f", "-t"]).arg(&icons).output().is_ok_and(|o| o.status.success()) {
            let mark = icons.join(".postie-refresh");
            let _ = std::fs::write(&mark, b"");
            let _ = std::fs::remove_file(&mark);
        }
    }
    Ok(())
}

/// The app used to be called Tayyabmail. The first time it starts under its
/// new name, copy the accounts and settings across and clear away what the
/// old name left behind. The old settings folder itself is kept as a backup.
pub fn bring_over_old_settings(new_file: &std::path::Path) {
    let (Ok(home), Some(new_dir)) = (home(), new_file.parent()) else { return };
    let old_dir = home.join(".config/dev.tayyabmail.app");
    if !new_file.exists() && old_dir.join("tayyabmail.json").exists() {
        let copy = || -> std::io::Result<()> {
            use std::os::unix::fs::PermissionsExt;
            std::fs::create_dir_all(new_dir)?;
            for (from, to) in [("tayyabmail.json", "postie.json"), ("tayyabmail-ui.json", "postie-ui.json")] {
                if old_dir.join(from).exists() {
                    std::fs::copy(old_dir.join(from), new_dir.join(to))?;
                    std::fs::set_permissions(new_dir.join(to), std::fs::Permissions::from_mode(0o600))?;
                }
            }
            Ok(())
        };
        match copy() {
            Ok(()) => eprintln!("[desktop] settings brought over from the old name"),
            Err(e) => return eprintln!("[desktop] couldn't bring the old settings over: {e}"),
        }
    }
    if !new_file.exists() {
        return;
    }
    // Saved copies of mail and web data under the old name are no longer used.
    for stale in [".cache/dev.tayyabmail.app", ".local/share/dev.tayyabmail.app"] {
        let _ = std::fs::remove_dir_all(home.join(stale));
    }
}

/// Replace the old name's launcher, autostart entry and icons with new ones.
fn retire_old_name() -> Res<()> {
    let home = home()?;
    let old_launcher = home.join(".local/share/applications/tayyabmail.desktop");
    if old_launcher.exists() {
        let opened_mail_links = std::fs::read_to_string(&old_launcher).is_ok_and(|t| t.contains("x-scheme-handler/mailto"));
        let _ = std::fs::remove_file(&old_launcher);
        if opened_mail_links {
            set_default_mail()?;
        }
    }
    let old_autostart = home.join(".config/autostart/tayyabmail.desktop");
    if old_autostart.exists() {
        let _ = std::fs::remove_file(&old_autostart);
        set_autostart(true)?;
    }
    for size in ["256x256", "512x512"] {
        let _ = std::fs::remove_file(home.join(".local/share/icons/hicolor").join(size).join("apps/tayyabmail.png"));
    }
    Ok(())
}

/// When the app runs from a folder rather than an installed package, give it
/// a launcher entry with its icon. An installed package brings its own.
pub fn ensure_launcher() {
    if let Err(e) = retire_old_name() {
        eprintln!("[desktop] couldn't replace the old name's launcher: {e}");
    }
    if std::env::current_exe().is_ok_and(|p| p.starts_with("/usr")) {
        return;
    }
    let work = || -> Res<()> {
        install_icon()?;
        let path = launcher_file()?;
        // Keep "opens email links" if that was switched on earlier.
        let had = std::fs::read_to_string(&path).unwrap_or_default();
        let extra = if had.contains("x-scheme-handler/mailto") { "MimeType=x-scheme-handler/mailto;\n" } else { "" };
        let want = desktop_entry(extra)?;
        if had != want {
            write_file(&path, &want)?;
        }
        Ok(())
    };
    if let Err(e) = work() {
        eprintln!("[desktop] couldn't set up the launcher icon: {e}");
    }
}

fn write_file(path: &PathBuf, text: &str) -> Res<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    std::fs::write(path, text).map_err(err)
}

pub fn set_autostart(on: bool) -> Res<()> {
    let path = autostart_file()?;
    if on {
        write_file(&path, &desktop_entry("X-GNOME-Autostart-enabled=true\n")?.replace(" %u", " --hidden"))
    } else {
        let _ = std::fs::remove_file(path);
        Ok(())
    }
}

fn is_default_mail() -> bool {
    // The desktop's own answer comes first; xdg-mime can read an older list.
    if let Ok(o) = Command::new("gio").args(["mime", "x-scheme-handler/mailto"]).output() {
        if let Some(first) = String::from_utf8_lossy(&o.stdout).lines().next() {
            if o.status.success() {
                return first.contains("postie.desktop");
            }
        }
    }
    Command::new("xdg-mime")
        .args(["query", "default", "x-scheme-handler/mailto"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "postie.desktop")
        .unwrap_or(false)
}

/// Make email links (mailto:) open in this app.
pub fn set_default_mail() -> Res<()> {
    let _ = install_icon();
    write_file(&launcher_file()?, &desktop_entry("MimeType=x-scheme-handler/mailto;\n")?)?;
    let out = Command::new("xdg-mime").args(["default", "postie.desktop", "x-scheme-handler/mailto"]).output().map_err(|e| format!("Couldn't run xdg-mime: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

pub fn integration() -> Integration {
    let keys = gpg_secret_addresses();
    Integration { autostart: autostart_file().is_ok_and(|p| p.exists()), default_mail: is_default_mail(), gpg: keys.is_some(), gpg_keys: keys.unwrap_or_default() }
}

// ---- PGP, through the gpg already on this computer ----

fn gpg_secret_addresses() -> Option<Vec<String>> {
    let out = Command::new("gpg").args(["--batch", "--list-secret-keys", "--with-colons"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut list: Vec<String> = text
        .lines()
        .filter(|l| l.starts_with("uid:"))
        .filter_map(|l| l.split(':').nth(9))
        .filter_map(|uid| uid.rsplit_once('<').map(|(_, a)| a.trim_end_matches('>').to_lowercase()))
        .collect();
    list.sort();
    list.dedup();
    Some(list)
}

fn gpg(args: &[&str], input: &str) -> Res<(String, String)> {
    let mut child = Command::new("gpg")
        .args(["--batch", "--yes", "--no-tty", "--status-fd", "2"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("GnuPG (gpg) couldn't be started: {e}"))?;
    child.stdin.take().ok_or("gpg has no input")?.write_all(input.as_bytes()).map_err(err)?;
    let out = child.wait_with_output().map_err(err)?;
    let notes = String::from_utf8_lossy(&out.stderr).into_owned();
    if !out.status.success() {
        let why = notes.lines().filter(|l| l.starts_with("gpg:")).map(|l| l.trim_start_matches("gpg:").trim()).collect::<Vec<_>>().join(" ");
        return Err(if why.is_empty() { "gpg could not do that.".to_string() } else { why });
    }
    Ok((String::from_utf8_lossy(&out.stdout).into_owned(), notes))
}

/// Encrypt text to these people (and to yourself, so you can read your own sent copy).
pub fn pgp_encrypt(text: &str, recipients: &[String], me: &str, sign: bool) -> Res<String> {
    let mut args: Vec<String> = vec!["--armor".into(), "--trust-model".into(), "always".into(), "--encrypt".into()];
    if sign {
        args.push("--sign".into());
        args.push("--local-user".into());
        args.push(me.to_string());
    }
    for r in recipients.iter().chain(std::iter::once(&me.to_string())) {
        args.push("--recipient".into());
        args.push(r.clone());
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    gpg(&refs, text).map(|(out, _)| out).map_err(|e| format!("Couldn't encrypt: {e} Everyone you write to needs a public key in your GnuPG keyring."))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Decrypted {
    pub text: String,
    /// Who signed it, when the signature checks out.
    pub signed_by: String,
}

fn signer(notes: &str) -> String {
    notes
        .lines()
        .find_map(|l| l.strip_prefix("[GNUPG:] GOODSIG "))
        .map(|rest| rest.split_once(' ').map(|(_, name)| name.to_string()).unwrap_or_default())
        .unwrap_or_default()
}

/// Decrypt a PGP message, or check a signed one. gpg asks for the key's passphrase itself.
pub fn pgp_open(armored: &str) -> Res<Decrypted> {
    let (text, notes) = gpg(&["--decrypt"], armored)?;
    Ok(Decrypted { text, signed_by: signer(&notes) })
}

// ---- app lock ----

fn stretch(password: &str, salt: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::digest(format!("{salt}:{password}").as_bytes());
    for _ in 0..200_000 {
        let mut next = Sha256::new();
        next.update(hash);
        next.update(salt.as_bytes());
        hash = next.finalize();
    }
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// What is kept in the keyring for the lock: a random salt and the stretched password.
pub fn lock_record(password: &str) -> Res<String> {
    let mut salt = [0u8; 16];
    getrandom::getrandom(&mut salt).map_err(err)?;
    let salt: String = salt.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{salt}:{}", stretch(password, &salt)))
}

pub fn lock_matches(record: &str, password: &str) -> bool {
    let Some((salt, want)) = record.split_once(':') else { return false };
    let got = stretch(password, salt);
    // Compare every character, so the time taken says nothing about where they differ.
    got.len() == want.len() && got.bytes().zip(want.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_accepts_only_its_own_password() {
        let record = lock_record("correct horse").unwrap();
        assert!(lock_matches(&record, "correct horse"));
        assert!(!lock_matches(&record, "correct horsf"));
        assert!(!lock_matches("garbage", "correct horse"));
        assert_ne!(record, lock_record("correct horse").unwrap(), "each record has its own salt");
    }

    #[test]
    fn sound_choices_cannot_wander_off() {
        assert_eq!(sound_path("complete"), PathBuf::from("/usr/share/sounds/freedesktop/stereo/complete.oga"));
        assert_eq!(sound_path("../../etc/passwd"), PathBuf::from("/usr/share/sounds/freedesktop/stereo/etcpasswd.oga"));
        assert_eq!(sound_path("/home/me/ding.ogg"), PathBuf::from("/home/me/ding.ogg"));
    }

    #[test]
    fn a_good_signature_names_its_signer() {
        let notes = "[GNUPG:] NEWSIG\n[GNUPG:] GOODSIG 1234ABCD Ana Example <ana@example.com>\n";
        assert_eq!(signer(notes), "Ana Example <ana@example.com>");
        assert_eq!(signer("[GNUPG:] BADSIG 1234 Ana"), "");
    }
}
