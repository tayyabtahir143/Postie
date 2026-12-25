//! Refresh tokens and mailbox passwords live in the desktop keyring
//! (Secret Service), one entry per account, never in a file.

use crate::model::{err, Res};

const SERVICE: &str = "dev.postie.app";
/// What the app was called before it was renamed. Sign-ins saved under the
/// old name are found there and copied across the first time they are needed.
const OLD_SERVICE: &str = "dev.tayyabmail.app";

fn entry(account: &str) -> Res<keyring::Entry> {
    keyring::Entry::new(SERVICE, &format!("account:{account}")).map_err(err)
}

fn read(account: &str) -> Option<String> {
    if let Ok(value) = entry(account).ok()?.get_password() {
        return Some(value);
    }
    let old = keyring::Entry::new(OLD_SERVICE, &format!("account:{account}")).ok()?;
    let value = old.get_password().ok()?;
    if entry(account).and_then(|e| e.set_password(&value).map_err(err)).is_ok() {
        let _ = old.delete_credential();
    }
    Some(value)
}

pub async fn save(account: String, value: String) -> Res<()> {
    tauri::async_runtime::spawn_blocking(move || entry(&account)?.set_password(&value).map_err(err))
        .await
        .map_err(err)?
}

pub async fn load(account: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || read(&account))
        .await
        .ok()
        .flatten()
}

pub async fn clear(account: String) {
    let _ = tauri::async_runtime::spawn_blocking(move || {
        if let Ok(e) = entry(&account) {
            let _ = e.delete_credential();
        }
        if let Ok(e) = keyring::Entry::new(OLD_SERVICE, &format!("account:{account}")) {
            let _ = e.delete_credential();
        }
    })
    .await;
}
