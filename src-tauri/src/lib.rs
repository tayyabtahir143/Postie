mod demo;
mod desktop;
mod gmail;
mod google_calendar;
mod graph;
mod imap_backend;
mod model;
mod oauth;
mod rules;
mod secrets;
mod store;

use demo::Demo;
use graph::GraphClient;
use gmail::GmailAccount;
use imap_backend::ImapAccount;
use model::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Notify;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::RwLock;

enum Backend {
    Demo(Demo),
    Graph(GraphClient),
    Imap(ImapAccount),
    Gmail(GmailAccount),
}

/// Run the same call on whichever kind of account this is. All the
/// backends expose the same set of methods.
macro_rules! each {
    ($backend:expr, $b:ident => $call:expr) => {
        match $backend {
            Backend::Demo($b) => $call,
            Backend::Graph($b) => $call,
            Backend::Imap($b) => $call,
            Backend::Gmail($b) => $call,
        }
    };
}

mod mcp;
mod sync;
mod transfer;

struct AppState {
    /// The AI access server, when it is switched on.
    mcp: mcp::Runtime,
    store: Mutex<Store>,
    path: PathBuf,
    backends: RwLock<HashMap<String, Arc<Backend>>>,
    errors: Mutex<HashMap<String, String>>,
    http: reqwest::Client,
    /// Wakes a sign-in that is waiting on the browser, to cancel it.
    cancel: Mutex<Option<Arc<Notify>>>,
    restored: AtomicBool,
    /// An email link the app was started with, waiting for the window to ask for it.
    startup_link: Mutex<Option<String>>,
}

/// A folder compared with the server this recently is shown without asking again.
const FOLDER_FRESH_SECONDS: i64 = 20;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn new_id() -> String {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let nanos = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    format!("{nanos:x}{:x}", COUNTER.fetch_add(1, Ordering::Relaxed))
}

impl AppState {
    fn prefs(&self) -> Prefs {
        lock(&self.store).prefs.clone()
    }

    /// The app's sign-in registrations: Settings first, then built-in ones.
    fn clients(&self) -> oauth::Clients {
        lock(&self.store).oauth.clone().or(oauth::Clients::embedded())
    }

    fn config(&self, account: &str) -> Res<AccountConfig> {
        lock(&self.store).accounts.iter().find(|a| a.id == account).cloned().ok_or_else(|| "Account not found.".to_string())
    }

    fn uses_local_rules(&self, account: &str) -> bool {
        self.config(account).is_ok_and(|c| c.kind == "imap")
    }

    fn local_rules(&self, account: &str) -> Vec<Rule> {
        lock(&self.store).local_rules.get(account).cloned().unwrap_or_default()
    }

    /// Change what is kept on disk and write it out.
    fn update<T>(&self, change: impl FnOnce(&mut Store) -> T) -> Res<T> {
        let mut store = lock(&self.store);
        let out = change(&mut store);
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(&*store).map_err(err)?).map_err(err)?;
        std::fs::rename(&tmp, &self.path).map_err(err)?;
        Ok(out)
    }

    async fn backend(&self, account: &str) -> Res<Arc<Backend>> {
        if let Some(b) = self.backends.read().await.get(account) {
            return Ok(b.clone());
        }
        let why = lock(&self.errors).get(account).cloned().unwrap_or_default();
        Err(if why.is_empty() { "This account isn't connected.".to_string() } else { why })
    }

    async fn accounts(&self) -> Vec<AccountInfo> {
        let configs = lock(&self.store).accounts.clone();
        let backends = self.backends.read().await;
        let errors = lock(&self.errors);
        configs
            .into_iter()
            .map(|config| AccountInfo {
                connected: backends.contains_key(&config.id),
                error: errors.get(&config.id).cloned().unwrap_or_default(),
                config,
            })
            .collect()
    }

    async fn connect(&self, cfg: &AccountConfig) -> Res<Backend> {
        match cfg.kind.as_str() {
            "demo" => Ok(Backend::Demo(Demo::new())),
            "microsoft" => {
                let token = secrets::load(cfg.id.clone()).await.ok_or("The saved sign-in for this account is missing. Remove the account and add it again.")?;
                let tokens = graph::refresh(&self.http, &cfg.client_id, &cfg.tenant, &token).await?;
                let client = GraphClient::connect(self.http.clone(), cfg.id.clone(), cfg.client_id.clone(), cfg.tenant.clone(), tokens).await?;
                let _ = secrets::save(cfg.id.clone(), client.current_refresh_token().await).await;
                Ok(Backend::Graph(client))
            }
            "imap" => {
                let secret = secrets::load(cfg.id.clone()).await.ok_or("The saved sign-in for this account is missing. Remove the account and add it again.")?;
                if cfg.auth == "google" {
                    // Signed in with Google: use the Gmail API rather than IMAP.
                    Ok(Backend::Gmail(GmailAccount::new(cfg.clone(), self.http.clone(), self.clients(), secret, None)))
                } else {
                    Ok(Backend::Imap(ImapAccount::new(cfg.clone(), secret)))
                }
            }
            other => Err(format!("Unknown account type: {other}")),
        }
    }

    async fn connect_and_record(&self, cfg: &AccountConfig) {
        match self.connect(cfg).await {
            Ok(b) => {
                lock(&self.errors).remove(&cfg.id);
                self.backends.write().await.insert(cfg.id.clone(), Arc::new(b));
            }
            Err(e) => {
                lock(&self.errors).insert(cfg.id.clone(), e);
            }
        }
    }
}

fn mute_key(account: &str, folder: &str) -> String {
    format!("{account}/{folder}")
}

/// Raise a desktop notification for new mail, except in muted folders, and
/// tell the window to refresh either way.
fn announce(app: &AppHandle, state: &AppState, account: &str, backend: &Backend, new: &[MessageSummary]) -> Vec<Delivery> {
    let prefs = state.prefs();
    let deliveries: Vec<Delivery> = new
        .iter()
        .map(|m| {
            let well_known = each!(backend, b => b.well_known(&m.folder_id));
            Delivery {
                account: account.to_string(),
                folder_id: m.folder_id.clone(),
                subject: m.subject.clone(),
                notified: rules::should_notify(&prefs, &mute_key(account, &m.folder_id), well_known.as_deref()),
            }
        })
        .collect();
    let loud: Vec<&MessageSummary> = new.iter().zip(&deliveries).filter(|(_, d)| d.notified).map(|(m, _)| m).collect();
    if !new.is_empty() {
        eprintln!("[mail] {} new, {} to announce (the rest are in silent folders, or notifications are off)", new.len(), loud.len());
    }
    if let Some(first) = loud.first() {
        let (title, body) = if loud.len() == 1 {
            let who = if first.from.name.is_empty() { &first.from.address } else { &first.from.name };
            (who.clone(), first.subject.clone())
        } else {
            (format!("{} new messages", loud.len()), first.subject.clone())
        };
        if loud.len() == 1 {
            notify_with_actions(app, account, &first.id, title, body);
        } else {
            let _ = app.notification().builder().title(title).body(body).show();
        }
        desktop::play_sound(&prefs);
    }
    if let Some(kept) = store::get() {
        for m in new {
            kept.put(account, m);
        }
    }
    if !deliveries.is_empty() {
        let _ = app.emit("mail:new", &deliveries);
    }
    deliveries
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// A new-mail notification with buttons: open, mark as read, delete.
fn notify_with_actions(app: &AppHandle, account: &str, id: &str, title: String, body: String) {
    let (app, account, id) = (app.clone(), account.to_string(), id.to_string());
    // Waiting for a click blocks, so each notification gets a thread of its own.
    std::thread::spawn(move || {
        let shown = notify_rust::Notification::new()
            .appname("Postie")
            .summary(&title)
            .body(&body)
            .icon("mail-unread")
            .action("default", "Open")
            .action("read", "Mark as read")
            .action("delete", "Delete")
            .show();
        let Ok(handle) = shown else {
            let _ = app.notification().builder().title(title).body(body).show();
            return;
        };
        handle.wait_for_action(|action| {
            let action = action.to_string();
            if action == "__closed" {
                return;
            }
            tauri::async_runtime::spawn(async move {
                let state = app.state::<AppState>();
                let Ok(backend) = state.backend(&account).await else { return };
                let result = match action.as_str() {
                    "read" => each!(&*backend, b => b.set_read(&id, true).await),
                    "delete" => each!(&*backend, b => b.delete_message(&id, false).await),
                    _ => {
                        show_main(&app);
                        Ok(())
                    }
                };
                if let Err(e) = result {
                    eprintln!("[mail] notification action failed: {e}");
                }
                let _ = app.emit("mail:changed", &account);
            });
        });
    });
}

/// Switch on spell checking in the message editor, in the desktop's language
/// (plus English). It uses the dictionaries installed on this computer.
fn enable_spell_check(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.with_webview(|webview| {
            use webkit2gtk::{WebContextExt, WebViewExt};
            let Some(context) = webview.inner().context() else { return };
            let mut languages: Vec<String> = vec![];
            for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
                if let Ok(value) = std::env::var(var) {
                    let code = value.split('.').next().unwrap_or("").to_string();
                    if code.len() >= 2 && code != "C" && code != "POSIX" && !languages.contains(&code) {
                        languages.push(code);
                    }
                }
            }
            if !languages.iter().any(|l| l.starts_with("en")) {
                languages.push("en_US".into());
            }
            let refs: Vec<&str> = languages.iter().map(String::as_str).collect();
            context.set_spell_checking_languages(&refs);
            context.set_spell_checking_enabled(true);
        });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = app;
}

/// The icon in the system tray, so mail keeps arriving with the window closed.
fn build_tray(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    let open = MenuItem::with_id(app, "open", "Open Postie", true, None::<&str>)?;
    let compose = MenuItem::with_id(app, "compose", "New message", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &compose, &quit])?;
    let mut tray = TrayIconBuilder::with_id("main").tooltip("Postie").menu(&menu).show_menu_on_left_click(false);
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.on_menu_event(|app, event| match event.id.as_ref() {
        "open" => show_main(app),
        "compose" => {
            show_main(app);
            let _ = app.emit("compose:link", "");
        }
        "quit" => app.exit(0),
        _ => {}
    })
    .on_tray_icon_event(|tray, event| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
            show_main(tray.app_handle());
        }
    })
    .build(app)?;
    Ok(())
}

// ---- desktop integration, app lock and PGP ----

#[tauri::command]
async fn set_tray_unread(app: AppHandle, count: u32) -> Res<()> {
    if let Some(tray) = app.tray_by_id("main") {
        let text = if count == 0 { "Postie".to_string() } else { format!("Postie · {count} unread") };
        let _ = tray.set_tooltip(Some(text));
    }
    Ok(())
}

/// An email link (mailto:) the app was started with, once.
#[tauri::command]
async fn take_startup_link(state: State<'_, AppState>) -> Res<Option<String>> {
    Ok(lock(&state.startup_link).take())
}

#[tauri::command]
async fn get_integration() -> Res<desktop::Integration> {
    tauri::async_runtime::spawn_blocking(desktop::integration).await.map_err(err)
}

#[tauri::command]
async fn set_autostart(on: bool) -> Res<()> {
    desktop::set_autostart(on)
}

#[tauri::command]
async fn set_default_mail() -> Res<()> {
    desktop::set_default_mail()
}

#[tauri::command]
async fn list_sounds() -> Res<Vec<String>> {
    Ok(desktop::stock_sounds())
}

/// Play the alert as it is set up right now (the choices needn't be saved yet).
#[tauri::command]
async fn test_sound(sound: String, volume: u32) -> Res<()> {
    let path = desktop::sound_path(&sound);
    if !path.exists() {
        return Err(format!("That sound file wasn't found: {}", path.display()));
    }
    desktop::play_sound(&Prefs { sound_enabled: true, sound, sound_volume: volume, ..Prefs::default() });
    Ok(())
}

const LOCK_KEY: &str = "applock";

#[tauri::command]
async fn lock_enabled() -> Res<bool> {
    Ok(secrets::load(LOCK_KEY.into()).await.is_some())
}

#[tauri::command]
async fn unlock(password: String) -> Res<bool> {
    let Some(record) = secrets::load(LOCK_KEY.into()).await else { return Ok(true) };
    tauri::async_runtime::spawn_blocking(move || desktop::lock_matches(&record, &password)).await.map_err(err)
}

/// Set, change or remove the lock. Changing or removing needs the current password.
#[tauri::command]
async fn set_lock(current: String, new: Option<String>) -> Res<()> {
    if let Some(record) = secrets::load(LOCK_KEY.into()).await {
        if !tauri::async_runtime::spawn_blocking(move || desktop::lock_matches(&record, &current)).await.map_err(err)? {
            return Err("The current password isn't right.".into());
        }
    }
    match new {
        Some(p) if p.chars().count() >= 4 => secrets::save(LOCK_KEY.into(), tauri::async_runtime::spawn_blocking(move || desktop::lock_record(&p)).await.map_err(err)??).await,
        Some(_) => Err("Use at least 4 characters.".into()),
        None => {
            secrets::clear(LOCK_KEY.into()).await;
            Ok(())
        }
    }
}

#[tauri::command]
async fn pgp_encrypt(state: State<'_, AppState>, account: String, text: String, recipients: Vec<String>, sign: bool) -> Res<String> {
    let me = state.config(&account)?.email;
    tauri::async_runtime::spawn_blocking(move || desktop::pgp_encrypt(&text, &recipients, &me, sign)).await.map_err(err)?
}

#[tauri::command]
async fn pgp_open(armored: String) -> Res<desktop::Decrypted> {
    tauri::async_runtime::spawn_blocking(move || desktop::pgp_open(&armored)).await.map_err(err)?
}

/// One check at a time per account, so new mail is never announced or filed twice.
fn poll_turn(account: &str) -> Arc<tokio::sync::Mutex<()>> {
    static TURNS: Mutex<Option<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = Mutex::new(None);
    lock(&TURNS).get_or_insert_with(HashMap::new).entry(account.to_string()).or_default().clone()
}

/// Look for new mail in one account: apply its rules, announce what came,
/// and, when a rule moved something out of the Inbox, bring the saved Inbox
/// in line straight away so the moved mail doesn't linger on screen.
async fn poll_one(app: &AppHandle, account: &str, backend: &Arc<Backend>) {
    let state = app.state::<AppState>();
    let turn = poll_turn(account);
    let _turn = turn.lock().await;
    let rules = if state.uses_local_rules(account) { state.local_rules(account) } else { vec![] };
    let new = each!(&**backend, b => b.poll(&rules).await);
    let inbox = each!(&**backend, b => b.inbox_id()).unwrap_or_default();
    if !rules.is_empty() && new.iter().any(|m| m.folder_id != inbox) {
        if let (Some(kept), Ok(page)) = (store::get(), each!(&**backend, b => b.messages(&inbox, 50, 0).await)) {
            kept.reconcile(account, &inbox, &page, store::Scope::Head);
            kept.mark_synced(account, &inbox);
            let _ = app.emit("mail:synced", serde_json::json!({ "account": account, "folderId": inbox }));
        }
    }
    announce(app, &state, account, backend, &new);
}

async fn poll_all(app: &AppHandle) {
    let state = app.state::<AppState>();
    let backends: Vec<(String, Arc<Backend>)> = state.backends.read().await.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (account, backend) in backends {
        poll_one(app, &account, &backend).await;
    }
}

// ---- accounts ----

#[tauri::command]
async fn list_accounts(state: State<'_, AppState>) -> Res<Vec<AccountInfo>> {
    if !state.restored.swap(true, Ordering::SeqCst) {
        let configs = lock(&state.store).accounts.clone();
        for cfg in configs {
            state.connect_and_record(&cfg).await;
        }
    }
    Ok(state.accounts().await)
}

#[tauri::command]
async fn retry_account(state: State<'_, AppState>, account: String) -> Res<Vec<AccountInfo>> {
    let cfg = state.config(&account)?;
    state.connect_and_record(&cfg).await;
    Ok(state.accounts().await)
}

#[tauri::command]
async fn add_demo_account(state: State<'_, AppState>) -> Res<String> {
    if lock(&state.store).accounts.iter().any(|a| a.kind == "demo") {
        return Err("The sample mailbox has already been added.".into());
    }
    let cfg = AccountConfig {
        id: new_id(),
        kind: "demo".into(),
        provider: "demo".into(),
        name: demo::ME.0.into(),
        email: demo::ME.1.into(),
        ..Default::default()
    };
    state.backends.write().await.insert(cfg.id.clone(), Arc::new(Backend::Demo(Demo::new())));
    let id = cfg.id.clone();
    state.update(|s| s.accounts.push(cfg))?;
    Ok(id)
}

/// Hand Gmail the rules it doesn't hold yet, so Google files new mail itself.
async fn save_rules_as_filters(app: &AppHandle, account: &str) {
    let state = app.state::<AppState>();
    let Ok(backend) = state.backend(account).await else { return };
    let Backend::Gmail(g) = &*backend else { return };
    let (mut saved, mut refused) = (0, 0);
    for rule in state.local_rules(account).into_iter().filter(|r| r.enabled && r.server_id.is_empty()) {
        match g.sync_filter(&rule).await {
            Ok(filter) => {
                saved += 1;
                let _ = state.update(|s| {
                    if let Some(slot) = s.local_rules.get_mut(account).and_then(|l| l.iter_mut().find(|r| r.id == rule.id)) {
                        slot.server_id = filter;
                    }
                });
            }
            Err(e) => {
                refused += 1;
                eprintln!("[gmail] rule not saved as a Gmail filter: {e}");
            }
        }
    }
    eprintln!("[gmail] after signing in again: {saved} rules saved as Gmail filters, {refused} refused");
}

#[tauri::command]
async fn add_imap_account(state: State<'_, AppState>, setup: ImapSetup) -> Res<String> {
    let email = setup.email.trim().to_string();
    if !email.contains('@') {
        return Err("Enter the full email address.".into());
    }
    if setup.imap_host.trim().is_empty() || setup.smtp_host.trim().is_empty() {
        return Err("Enter the incoming and outgoing server names.".into());
    }
    if setup.password.is_empty() {
        return Err("Enter the password.".into());
    }
    let cfg = AccountConfig {
        id: new_id(),
        kind: "imap".into(),
        provider: setup.provider,
        name: if setup.name.trim().is_empty() { email.clone() } else { setup.name.trim().to_string() },
        username: if setup.username.trim().is_empty() { email.clone() } else { setup.username.trim().to_string() },
        email,
        imap_host: setup.imap_host.trim().to_string(),
        imap_port: setup.imap_port,
        smtp_host: setup.smtp_host.trim().to_string(),
        smtp_port: setup.smtp_port,
        ..Default::default()
    };
    let password = setup.password;
    let account = ImapAccount::new(cfg.clone(), password.clone());
    account.check().await?;
    secrets::save(cfg.id.clone(), password).await.map_err(|e| format!("Couldn't save the password to the keyring: {e}"))?;
    state.backends.write().await.insert(cfg.id.clone(), Arc::new(Backend::Imap(account)));
    let id = cfg.id.clone();
    state.update(|s| s.accounts.push(cfg))?;
    Ok(id)
}

fn not_set_up(who: &str) -> String {
    format!("{}: Signing in with {who} hasn't been set up for this app yet. Open Settings and fill in \"Sign-in setup\" once.", oauth::SETUP_NEEDED)
}

const PERSONAL_MICROSOFT: [&str; 5] = ["outlook.com", "hotmail.com", "live.com", "msn.com", "hotmail.co.uk"];

/// Open the provider's own login page in the browser and add the account
/// once the person has signed in there. `provider` is microsoft or google.
#[tauri::command]
async fn sign_in(app: AppHandle, state: State<'_, AppState>, provider: String) -> Res<String> {
    let clients = state.clients();
    let (who, ready) = match provider.as_str() {
        "microsoft" => ("Microsoft", !clients.microsoft_client_id.is_empty()),
        "google" => ("Google", !clients.google_client_id.is_empty() && !clients.google_client_secret.is_empty()),
        other => return Err(format!("Unknown sign-in provider: {other}")),
    };
    if !ready {
        return Err(not_set_up(who));
    }

    let cancel = Arc::new(Notify::new());
    if let Some(previous) = lock(&state.cancel).replace(cancel.clone()) {
        previous.notify_waiters();
    }
    let (listener, port) = oauth::listen().await?;
    let (verifier, challenge) = oauth::pkce()?;
    let token = oauth::random_token()?;
    let url = if provider == "google" {
        oauth::google_url(&clients.google_client_id, port, &token, &challenge)
    } else {
        oauth::microsoft_url(&clients.microsoft_client_id, port, &token, &challenge)
    };
    app.opener().open_url(url, None::<&str>).map_err(|e| format!("Couldn't open the browser: {e}"))?;
    let code = oauth::wait_for_code(listener, &token, cancel).await?;

    let mut id = new_id();
    // Signing in again with a Google address that is already here renews that
    // account's permissions and keeps everything that belongs to it.
    let mut renewed = false;
    let already = |email: &str| lock(&state.store).accounts.iter().any(|a| a.kind != "demo" && a.email.eq_ignore_ascii_case(email));
    let (cfg, backend, secret) = if provider == "google" {
        let g = oauth::google_exchange(&state.http, &clients, port, &code, &verifier).await?;
        if let Some(existing) = lock(&state.store).accounts.iter().find(|a| a.auth == "google" && a.email.eq_ignore_ascii_case(&g.email)) {
            id = existing.id.clone();
            renewed = true;
        } else if already(&g.email) {
            return Err(format!("{} has already been added.", g.email));
        }
        let cfg = AccountConfig {
            id: id.clone(),
            kind: "imap".into(),
            provider: "gmail".into(),
            auth: "google".into(),
            name: if g.name.is_empty() { g.email.clone() } else { g.name },
            username: g.email.clone(),
            email: g.email,
            imap_host: "imap.gmail.com".into(),
            imap_port: 993,
            smtp_host: "smtp.gmail.com".into(),
            smtp_port: 465,
            ..Default::default()
        };
        let account = GmailAccount::new(cfg.clone(), state.http.clone(), clients.clone(), g.refresh.clone(), Some((g.access, g.expires_in)));
        account.check().await?;
        (cfg, Backend::Gmail(account), g.refresh)
    } else {
        let tokens = oauth::microsoft_exchange(&state.http, &clients.microsoft_client_id, port, &code, &verifier).await?;
        let client = GraphClient::connect(state.http.clone(), id.clone(), clients.microsoft_client_id.clone(), "common".into(), tokens).await?;
        if already(&client.me.address) {
            return Err(format!("{} has already been added.", client.me.address));
        }
        let domain = client.me.address.rsplit('@').next().unwrap_or("").to_ascii_lowercase();
        let cfg = AccountConfig {
            id: id.clone(),
            kind: "microsoft".into(),
            provider: if PERSONAL_MICROSOFT.contains(&domain.as_str()) { "outlook".into() } else { "office365".into() },
            name: client.me.name.clone(),
            email: client.me.address.clone(),
            client_id: clients.microsoft_client_id.clone(),
            tenant: "common".into(),
            ..Default::default()
        };
        let secret = client.current_refresh_token().await;
        (cfg, Backend::Graph(client), secret)
    };
    secrets::save(id.clone(), secret).await.map_err(|e| format!("Signed in, but couldn't save the sign-in to the keyring: {e}"))?;
    state.backends.write().await.insert(id.clone(), Arc::new(backend));
    lock(&state.errors).remove(&id);
    state.update(|s| match s.accounts.iter_mut().find(|a| a.id == id) {
        Some(slot) => *slot = cfg,
        None => s.accounts.push(cfg),
    })?;
    if renewed {
        let (app, account) = (app.clone(), id.clone());
        tauri::async_runtime::spawn(async move { save_rules_as_filters(&app, &account).await });
    }
    Ok(id)
}

#[tauri::command]
async fn cancel_sign_in(state: State<'_, AppState>) -> Res<()> {
    if let Some(cancel) = lock(&state.cancel).take() {
        cancel.notify_waiters();
    }
    Ok(())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SignInSetup {
    /// What is saved in Settings (never the built-in values).
    saved: oauth::Clients,
    microsoft_ready: bool,
    google_ready: bool,
}

#[tauri::command]
async fn get_sign_in_setup(state: State<'_, AppState>) -> Res<SignInSetup> {
    let effective = state.clients();
    Ok(SignInSetup {
        saved: lock(&state.store).oauth.clone(),
        microsoft_ready: !effective.microsoft_client_id.is_empty(),
        google_ready: !effective.google_client_id.is_empty() && !effective.google_client_secret.is_empty(),
    })
}

#[tauri::command]
async fn save_sign_in_setup(state: State<'_, AppState>, clients: oauth::Clients) -> Res<()> {
    state.update(|s| s.oauth = clients)
}

#[tauri::command]
async fn remove_account(state: State<'_, AppState>, account: String) -> Res<()> {
    state.backends.write().await.remove(&account);
    lock(&state.errors).remove(&account);
    secrets::clear(account.clone()).await;
    if let Some(kept) = store::get() {
        kept.forget_account(&account);
    }
    let prefix = mute_key(&account, "");
    state.update(|s| {
        s.accounts.retain(|a| a.id != account);
        s.local_rules.remove(&account);
        s.prefs.muted_folders.retain(|f| !f.starts_with(&prefix));
    })
}

// ---- preferences ----

#[tauri::command]
async fn get_prefs(state: State<'_, AppState>) -> Res<Prefs> {
    Ok(state.prefs())
}

#[tauri::command]
async fn save_prefs(state: State<'_, AppState>, prefs: Prefs) -> Res<()> {
    state.update(|s| s.prefs = prefs)
}

// ---- folders and messages ----

#[tauri::command]
async fn list_folders(state: State<'_, AppState>, account: String) -> Res<Vec<Folder>> {
    // The folders as last seen show at once; the window asks for fresh
    // counts straight after (`refresh_folder_counts`).
    if let Some(list) = store::get().and_then(|kept| kept.folders(&account)).filter(|l| !l.is_empty()) {
        return Ok(list);
    }
    let backend = state.backend(&account).await?;
    let list = each!(&*backend, b => b.folders().await)?;
    if let Some(kept) = store::get() {
        kept.put_folders(&account, &list);
    }
    Ok(list)
}

/// Folders with up-to-date unread counts (slower than `list_folders`).
#[tauri::command]
async fn refresh_folder_counts(state: State<'_, AppState>, account: String) -> Res<Vec<Folder>> {
    let backend = state.backend(&account).await?;
    let list = each!(&*backend, b => b.folder_counts().await)?;
    if let Some(kept) = store::get() {
        kept.put_folders(&account, &list);
    }
    Ok(list)
}

#[tauri::command]
async fn create_folder(state: State<'_, AppState>, account: String, name: String, parent_id: Option<String>) -> Res<()> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the folder a name.".into());
    }
    let backend = state.backend(&account).await?;
    if let Some(kept) = store::get() {
        kept.forget_folders(&account);
    }
    each!(&*backend, b => b.create_folder(name, parent_id.as_deref()).await)
}

#[tauri::command]
async fn delete_folder(state: State<'_, AppState>, account: String, id: String) -> Res<()> {
    let backend = state.backend(&account).await?;
    if let Some(kept) = store::get() {
        kept.forget_folders(&account);
    }
    each!(&*backend, b => b.delete_folder(&id).await)
}

#[tauri::command]
async fn list_messages(app: AppHandle, state: State<'_, AppState>, account: String, folder_id: String, top: u32, skip: u32, filter: Option<String>) -> Res<Vec<MessageSummary>> {
    let backend = state.backend(&account).await?;
    let top = top.min(100);
    let kept = store::get();
    // Compare a folder's newest page with the server behind the scenes, when
    // that has not happened lately, and tell the window if something changed.
    let check_head = |kept: &'static store::Store| {
        if kept.age(&account, &folder_id).is_some_and(|age| age <= FOLDER_FRESH_SECONDS) {
            return;
        }
        kept.mark_synced(&account, &folder_id);
        let (app, backend, account, folder_id) = (app.clone(), backend.clone(), account.clone(), folder_id.clone());
        // In an Inbox with rules of its own, new mail is run past the rules
        // first, so mail a rule files elsewhere never shows up here.
        let rules_first = state.uses_local_rules(&account) && !state.local_rules(&account).is_empty() && each!(&*backend, b => b.inbox_id()).is_ok_and(|inbox| inbox == folder_id);
        tauri::async_runtime::spawn(async move {
            if rules_first {
                poll_one(&app, &account, &backend).await;
            }
            match each!(&*backend, b => b.messages(&folder_id, top, 0).await) {
                Ok(page) => {
                    if kept.reconcile(&account, &folder_id, &page, store::Scope::Head) {
                        let _ = app.emit("mail:synced", serde_json::json!({ "account": account, "folderId": folder_id }));
                    }
                }
                Err(e) => eprintln!("[store] a folder could not be checked with the server: {e}"),
            }
        });
    };
    // Unread, flagged or with files: answered from this computer once the
    // folder has been downloaded; otherwise the server picks them out where
    // it can. Where it can't, the plain page is returned and the window filters it.
    if let Some(filter) = filter.as_deref().filter(|f| matches!(*f, "unread" | "flagged" | "files")) {
        if let Some((kept, walk)) = kept.zip(sync::coverage(&account, &folder_id)) {
            let saved = kept.filtered(&account, &folder_id, filter, top, skip);
            if !saved.is_empty() || walk.complete {
                check_head(kept);
                return Ok(saved);
            }
        }
        if let Some(list) = each!(&*backend, b => b.messages_where(&folder_id, filter, top, skip).await)? {
            return Ok(list);
        }
    }
    let Some(kept) = kept else {
        return each!(&*backend, b => b.messages(&folder_id, top, skip).await);
    };
    // The newest page comes from this computer when it is there, so a folder
    // opens at once; older pages too, as far as the folder has been downloaded.
    if skip == 0 || sync::covers(&account, &folder_id, skip + top) {
        let saved = kept.page(&account, &folder_id, top, skip);
        if !saved.is_empty() {
            check_head(kept);
            return Ok(saved);
        }
    }
    match each!(&*backend, b => b.messages(&folder_id, top, skip).await) {
        Ok(page) => {
            kept.reconcile(&account, &folder_id, &page, if skip == 0 { store::Scope::Head } else { store::Scope::Own });
            if skip == 0 {
                kept.mark_synced(&account, &folder_id);
            }
            Ok(page)
        }
        // No connection (or the service is refusing): show what is saved here.
        Err(e) => {
            let saved = kept.page(&account, &folder_id, top, skip);
            if saved.is_empty() {
                Err(e)
            } else {
                eprintln!("[store] showing saved mail, the server could not be reached: {e}");
                Ok(saved)
            }
        }
    }
}

#[tauri::command]
async fn search_messages(app: AppHandle, state: State<'_, AppState>, account: String, folder_id: String, query: String) -> Res<Vec<MessageSummary>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(vec![]);
    }
    let backend = state.backend(&account).await?;
    // Plain words are looked up in the mail saved here first, which answers
    // at once (and without a connection). The server, which also reads the
    // full text of every message, is asked behind the scenes and its extra
    // finds are sent to the window as they come.
    let plain = !query.contains(':') && !query.contains('"');
    let local = match store::get().filter(|_| plain && sync::coverage(&account, &folder_id).is_some()) {
        Some(kept) => kept.search(&account, &folder_id, &query.split_whitespace().map(String::from).collect::<Vec<_>>(), 200),
        None => vec![],
    };
    if local.is_empty() {
        return each!(&*backend, b => b.search(&folder_id, query).await);
    }
    let (query, account, folder_id) = (query.to_string(), account.clone(), folder_id.clone());
    tauri::async_runtime::spawn(async move {
        if let Ok(found) = each!(&*backend, b => b.search(&folder_id, &query).await) {
            let _ = app.emit("mail:found", serde_json::json!({ "account": account, "folderId": folder_id, "query": query, "messages": found }));
        }
    });
    Ok(local)
}

#[tauri::command]
async fn get_message(state: State<'_, AppState>, account: String, id: String) -> Res<MessageFull> {
    // A message's text never changes once delivered, so a saved copy is as
    // good as the server's. Drafts do change, so they are always fetched.
    if let Some(full) = store::get().and_then(|kept| kept.body(&account, &id)) {
        return Ok(full);
    }
    let backend = state.backend(&account).await?;
    let full = each!(&*backend, b => b.message(&id).await)?;
    if let Some(kept) = store::get() {
        let is_draft = each!(&*backend, b => b.well_known(&full.summary.folder_id)).as_deref() == Some("drafts");
        if !is_draft {
            kept.put_body(&account, &full);
        }
    }
    Ok(full)
}

#[tauri::command]
async fn send_message(state: State<'_, AppState>, account: String, message: Outgoing) -> Res<()> {
    if message.to.is_empty() {
        return Err("Add at least one recipient.".into());
    }
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.send(&message).await)
}

#[tauri::command]
async fn move_message(state: State<'_, AppState>, account: String, id: String, folder_id: String) -> Res<String> {
    let backend = state.backend(&account).await?;
    let moved = each!(&*backend, b => b.move_message(&id, &folder_id).await)?;
    if let Some(kept) = store::get() {
        kept.remove(&account, &id);
    }
    Ok(moved)
}

#[tauri::command]
async fn set_read(state: State<'_, AppState>, account: String, id: String, read: bool) -> Res<()> {
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.set_read(&id, read).await)?;
    if let Some(kept) = store::get() {
        kept.patch(&account, &id, |m| m.is_read = read);
    }
    Ok(())
}

#[tauri::command]
async fn set_flag(state: State<'_, AppState>, account: String, id: String, flagged: bool) -> Res<()> {
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.set_flag(&id, flagged).await)?;
    if let Some(kept) = store::get() {
        kept.patch(&account, &id, |m| m.flagged = flagged);
    }
    Ok(())
}

#[tauri::command]
async fn delete_message(state: State<'_, AppState>, account: String, id: String, permanent: bool) -> Res<()> {
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.delete_message(&id, permanent).await)?;
    if let Some(kept) = store::get() {
        kept.remove_everywhere(&account, &id);
    }
    Ok(())
}

// ---- drafts kept in the mailbox ----

/// Save an unfinished message to the account's Drafts folder, replacing the
/// earlier copy if there is one. Returns the handle to pass next time.
#[tauri::command]
async fn save_draft(state: State<'_, AppState>, account: String, message: Outgoing, draft_id: Option<String>) -> Res<String> {
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.save_draft(&message, draft_id.as_deref()).await)
}

#[tauri::command]
async fn discard_draft(state: State<'_, AppState>, account: String, draft_id: String) -> Res<()> {
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.delete_draft(&draft_id).await)
}

// ---- sending later, and undoing a send ----

#[tauri::command]
async fn schedule_message(state: State<'_, AppState>, account: String, message: Outgoing, send_at: String) -> Res<String> {
    if message.to.is_empty() {
        return Err("Add at least one recipient.".into());
    }
    chrono::DateTime::parse_from_rfc3339(&send_at).map_err(|_| "That send time couldn't be understood.".to_string())?;
    state.backend(&account).await?;
    let id = new_id();
    let item = Scheduled { id: id.clone(), account, send_at, message };
    state.update(|s| s.scheduled.push(item))?;
    Ok(id)
}

#[tauri::command]
async fn list_scheduled(state: State<'_, AppState>) -> Res<Vec<Scheduled>> {
    Ok(lock(&state.store).scheduled.clone())
}

/// Take a message back out of the queue. Returns it, so it can be edited again.
#[tauri::command]
async fn cancel_scheduled(state: State<'_, AppState>, id: String) -> Res<Scheduled> {
    state
        .update(|s| s.scheduled.iter().position(|x| x.id == id).map(|i| s.scheduled.remove(i)))?
        .ok_or_else(|| "That message has already been sent.".to_string())
}

/// Send whatever in the queue has reached its time.
async fn send_due(app: &AppHandle) {
    let state = app.state::<AppState>();
    let now = chrono::Utc::now();
    let due: Vec<Scheduled> = lock(&state.store)
        .scheduled
        .iter()
        .filter(|x| chrono::DateTime::parse_from_rfc3339(&x.send_at).map(|t| t <= now).unwrap_or(true))
        .cloned()
        .collect();
    for item in due {
        // Out of the queue first, so a slow send is never started twice.
        if !matches!(state.update(|s| s.scheduled.iter().position(|x| x.id == item.id).map(|i| s.scheduled.remove(i))), Ok(Some(_))) {
            continue;
        }
        let result = match state.backend(&item.account).await {
            Ok(backend) => each!(&*backend, b => b.send(&item.message).await),
            Err(e) => Err(e),
        };
        match result {
            Ok(()) => {
                let _ = app.emit("mail:sent", serde_json::json!({ "id": item.id, "account": item.account, "ok": true, "error": "" }));
            }
            Err(e) => {
                eprintln!("[mail] a queued message could not be sent: {e}");
                // Keep it, far in the future, so the text isn't lost; the window offers it back.
                let mut kept = item.clone();
                kept.send_at = "9999-01-01T00:00:00Z".into();
                let _ = state.update(|s| s.scheduled.push(kept));
                let _ = app.emit("mail:sent", serde_json::json!({ "id": item.id, "account": item.account, "ok": false, "error": e }));
                let _ = app.notification().builder().title("A message could not be sent").body(&item.message.subject).show();
            }
        }
    }
}

// ---- things the window keeps between runs ----

fn side_file(state: &AppState, name: &str) -> PathBuf {
    state.path.with_file_name(name)
}

/// Pins, categories, drafts, saved searches and the like: one JSON document the window owns.
#[tauri::command]
async fn get_ui_state(state: State<'_, AppState>) -> Res<serde_json::Value> {
    let text = std::fs::read_to_string(side_file(&state, "postie-ui.json")).unwrap_or_default();
    Ok(serde_json::from_str(&text).unwrap_or_else(|_| serde_json::json!({})))
}

#[tauri::command]
async fn save_ui_state(state: State<'_, AppState>, value: serde_json::Value) -> Res<()> {
    let path = side_file(&state, "postie-ui.json");
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    let tmp = path.with_extension("json.tmp");
    write_private(&tmp, serde_json::to_string(&value).map_err(err)?.as_bytes())?;
    std::fs::rename(&tmp, &path).map_err(err)
}

/// Write a file only its owner can read: it may hold message text.
fn write_private(path: &Path, bytes: &[u8]) -> Res<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path).map_err(err)?;
    f.write_all(bytes).map_err(err)
}

const CACHE_FILES_AT_MOST: usize = 3000;

fn cache_dir(app: &AppHandle) -> Res<PathBuf> {
    let dir = app.path().app_cache_dir().map_err(err)?.join("mail");
    if !dir.exists() {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(err)?;
    }
    Ok(dir)
}

fn cache_name(key: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(key.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Message lists and texts kept on this computer, so they show at once next time.
#[tauri::command]
async fn cache_get(app: AppHandle, key: String) -> Res<Option<String>> {
    Ok(std::fs::read_to_string(cache_dir(&app)?.join(cache_name(&key))).ok())
}

#[tauri::command]
async fn cache_put(app: AppHandle, key: String, value: String) -> Res<()> {
    let dir = cache_dir(&app)?;
    write_private(&dir.join(cache_name(&key)), value.as_bytes())?;
    // Now and then, drop the oldest so the folder can't grow without limit.
    static WRITES: AtomicU32 = AtomicU32::new(0);
    if WRITES.fetch_add(1, Ordering::Relaxed) % 200 == 199 {
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&dir)
            .map_err(err)?
            .flatten()
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .collect();
        if files.len() > CACHE_FILES_AT_MOST {
            files.sort();
            for (_, path) in files.iter().take(files.len() - CACHE_FILES_AT_MOST) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    Ok(())
}

#[tauri::command]
async fn cache_clear(app: AppHandle) -> Res<()> {
    let dir = cache_dir(&app)?;
    for e in std::fs::read_dir(&dir).map_err(err)?.flatten() {
        let _ = std::fs::remove_file(e.path());
    }
    if let Some(kept) = store::get() {
        kept.clear();
    }
    Ok(())
}

/// A file name that is safe to create inside the Downloads folder.
fn safe_file_name(name: &str) -> String {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = leaf.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim().trim_start_matches('.').to_string();
    if clean.is_empty() { "attachment".into() } else { clean }
}

fn free_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (1..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).expect("some free name exists")
}

/// Save an attachment into the Downloads folder and return where it went.
#[tauri::command]
async fn save_attachment(app: AppHandle, state: State<'_, AppState>, account: String, message_id: String, attachment_id: String) -> Res<String> {
    let backend = state.backend(&account).await?;
    let (name, bytes) = each!(&*backend, b => b.attachment(&message_id, &attachment_id).await)?;
    let dir = app.path().download_dir().map_err(err)?;
    std::fs::create_dir_all(&dir).map_err(err)?;
    let path = free_path(&dir, &safe_file_name(&name));
    std::fs::write(&path, bytes).map_err(err)?;
    Ok(path.to_string_lossy().into_owned())
}

/// Save a whole message into Downloads as a mail file (.eml), which other mail apps can open.
#[tauri::command]
async fn save_message(app: AppHandle, state: State<'_, AppState>, account: String, id: String, subject: String) -> Res<String> {
    let backend = state.backend(&account).await?;
    let bytes = each!(&*backend, b => b.raw(&id).await)?;
    let dir = app.path().download_dir().map_err(err)?;
    std::fs::create_dir_all(&dir).map_err(err)?;
    let title: String = subject.chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).take(80).collect();
    let name = format!("{}.eml", if title.trim().is_empty() { "message" } else { title.trim() });
    let path = free_path(&dir, &safe_file_name(&name));
    std::fs::write(&path, bytes).map_err(err)?;
    Ok(path.to_string_lossy().into_owned())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Preview {
    name: String,
    /// Base64 of the file's contents.
    data: String,
}

const PREVIEW_LIMIT: usize = 25_000_000;

/// An attachment's contents, to show inside the app without saving it.
#[tauri::command]
async fn preview_attachment(state: State<'_, AppState>, account: String, message_id: String, attachment_id: String) -> Res<Preview> {
    use base64::Engine;
    let backend = state.backend(&account).await?;
    let (name, bytes) = each!(&*backend, b => b.attachment(&message_id, &attachment_id).await)?;
    if bytes.len() > PREVIEW_LIMIT {
        return Err("This file is too large to preview. Save it to Downloads instead.".into());
    }
    Ok(Preview { name, data: base64::engine::general_purpose::STANDARD.encode(bytes) })
}

/// File types that run something when opened. These are never opened straight from mail.
fn runs_when_opened(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    ["desktop", "sh", "bash", "run", "appimage", "exe", "msi", "bat", "cmd", "com", "scr", "jar", "py", "pl", "rb", "js", "vbs", "ps1", "deb", "rpm", "flatpakref", "elf", "bin", "so", "lnk", "hta", "jnlp"].contains(&ext.as_str())
        || !name.contains('.')
}

/// Open an attachment in the desktop's usual app for that kind of file.
#[tauri::command]
async fn open_attachment(app: AppHandle, state: State<'_, AppState>, account: String, message_id: String, attachment_id: String) -> Res<()> {
    let backend = state.backend(&account).await?;
    let (name, bytes) = each!(&*backend, b => b.attachment(&message_id, &attachment_id).await)?;
    let name = safe_file_name(&name);
    if runs_when_opened(&name) {
        return Err("This kind of file can run a program, so it isn't opened straight from mail. Save it to Downloads if you trust the sender.".into());
    }
    // A private folder of its own, so the file keeps its real name.
    let dir = app.path().app_cache_dir().map_err(err)?.join("opened").join(new_id());
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(err)?;
    }
    let path = dir.join(&name);
    write_private(&path, &bytes)?;
    app.opener().open_path(path.to_string_lossy(), None::<&str>).map_err(err)
}

/// A picture file as a data address, to place inside a message being written.
#[tauri::command]
async fn read_picture(path: String) -> Res<String> {
    use base64::Engine;
    let mime = mime_guess::from_path(&path).first_or_octet_stream().to_string();
    if !["image/png", "image/jpeg", "image/gif", "image/webp"].contains(&mime.as_str()) {
        return Err("Choose a PNG, JPEG, GIF or WebP picture.".into());
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("Couldn't read that picture: {e}"))?;
    if bytes.len() > 3_000_000 {
        return Err("That picture is larger than 3 MB. Attach it as a file instead.".into());
    }
    Ok(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// Tell a mailing list to stop, the direct way its sender offers (no web page).
#[tauri::command]
async fn unsubscribe_one_click(state: State<'_, AppState>, url: String) -> Res<()> {
    if !url.to_ascii_lowercase().starts_with("https://") {
        return Err("That unsubscribe link isn't a secure web address.".into());
    }
    let resp = state.http.post(&url).header("Content-Type", "application/x-www-form-urlencoded").body("List-Unsubscribe=One-Click").send().await.map_err(err)?;
    if resp.status().is_success() || resp.status().is_redirection() {
        Ok(())
    } else {
        Err(format!("The sender's server answered {} to the unsubscribe request.", resp.status().as_u16()))
    }
}

// ---- rules ----

#[tauri::command]
async fn list_rules(state: State<'_, AppState>, account: String) -> Res<Vec<Rule>> {
    if state.uses_local_rules(&account) {
        return Ok(state.local_rules(&account));
    }
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.rules().await)
}

#[tauri::command]
async fn save_rule(state: State<'_, AppState>, account: String, mut rule: Rule) -> Res<Rule> {
    rules::validate(&rule)?;
    if state.uses_local_rules(&account) {
        if rule.id.is_empty() {
            rule.id = new_id();
        }
        // On Google accounts the rule is also kept by Gmail, so it works when
        // this app is closed. If Gmail won't take it, the app still runs it.
        if let Ok(backend) = state.backend(&account).await {
            if let Backend::Gmail(g) = &*backend {
                match g.sync_filter(&rule).await {
                    Ok(id) => rule.server_id = id,
                    Err(e) => {
                        eprintln!("[gmail] rule not saved as a Gmail filter: {e}");
                        rule.server_id = String::new();
                    }
                }
            }
        }
        let saved = rule.clone();
        state.update(|s| {
            let list = s.local_rules.entry(account).or_default();
            match list.iter_mut().find(|r| r.id == rule.id) {
                Some(slot) => *slot = rule,
                None => list.push(rule),
            }
        })?;
        return Ok(saved);
    }
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.save_rule(rule).await)
}

#[tauri::command]
async fn delete_rule(state: State<'_, AppState>, account: String, id: String) -> Res<()> {
    if state.uses_local_rules(&account) {
        let filter = state.local_rules(&account).into_iter().find(|r| r.id == id).map(|r| r.server_id).unwrap_or_default();
        if !filter.is_empty() {
            if let Ok(backend) = state.backend(&account).await {
                if let Backend::Gmail(g) = &*backend {
                    let _ = g.remove_filter(&filter).await;
                }
            }
        }
        return state.update(|s| {
            if let Some(list) = s.local_rules.get_mut(&account) {
                list.retain(|r| r.id != id);
            }
        });
    }
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.delete_rule(&id).await)
}

/// Apply one rule to mail already in the Inbox (the newest 300 messages).
#[tauri::command]
async fn run_rule(state: State<'_, AppState>, account: String, id: String) -> Res<u32> {
    let backend = state.backend(&account).await?;
    if let Some(kept) = store::get() {
        kept.mark_stale(&account);
    }
    let all = if state.uses_local_rules(&account) { state.local_rules(&account) } else { each!(&*backend, b => b.rules().await)? };
    let rule = all.into_iter().find(|r| r.id == id).ok_or("Rule not found.")?;
    let inbox = each!(&*backend, b => b.inbox_id())?;
    let mut candidates = vec![];
    for page in 0..3 {
        let batch = each!(&*backend, b => b.messages(&inbox, 100, page * 100).await)?;
        let done = batch.len() < 100;
        candidates.extend(batch.into_iter().filter(|m| rules::conditions_match(&rule, m)));
        if done {
            break;
        }
    }
    let dest = rule.move_to_folder.as_deref().filter(|f| !f.is_empty() && *f != inbox);
    let mut count = 0;
    for m in candidates {
        // Mark first: moving gives the message a new id.
        if rule.mark_read && !m.is_read {
            each!(&*backend, b => b.set_read(&m.id, true).await)?;
        }
        if let Some(dest) = dest {
            each!(&*backend, b => b.move_message(&m.id, dest).await)?;
        }
        count += 1;
    }
    Ok(count)
}

// ---- calendar and automatic replies ----

#[tauri::command]
async fn list_events(state: State<'_, AppState>, account: String, start: String, end: String) -> Res<Vec<CalendarEvent>> {
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.events(&start, &end).await)
}

#[tauri::command]
async fn create_event(state: State<'_, AppState>, account: String, event: NewEvent) -> Res<()> {
    if event.subject.trim().is_empty() {
        return Err("Give the event a title.".into());
    }
    if event.end <= event.start {
        return Err("The event must end after it starts.".into());
    }
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.create_event(&event).await)
}

#[tauri::command]
async fn update_event(state: State<'_, AppState>, account: String, id: String, event: NewEvent) -> Res<()> {
    if event.subject.trim().is_empty() {
        return Err("Give the event a title.".into());
    }
    if event.end <= event.start {
        return Err("The event must end after it starts.".into());
    }
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.update_event(&id, &event).await)
}

#[tauri::command]
async fn delete_event(state: State<'_, AppState>, account: String, id: String) -> Res<()> {
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.delete_event(&id).await)
}

/// Answer an invitation: accepted, declined or tentative.
#[tauri::command]
async fn respond_event(state: State<'_, AppState>, account: String, id: String, response: String) -> Res<()> {
    if !["accepted", "declined", "tentative"].contains(&response.as_str()) {
        return Err("Choose accept, maybe or decline.".into());
    }
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.respond_event(&id, &response).await)
}

/// A notification a few minutes before each calendar event.
async fn remind_events(app: &AppHandle, told: &mut std::collections::HashSet<String>) {
    let state = app.state::<AppState>();
    let prefs = state.prefs();
    if !prefs.event_reminders {
        return;
    }
    let now = chrono::Utc::now();
    let ahead = chrono::Duration::minutes(prefs.reminder_minutes.clamp(1, 120) as i64);
    let stamp = |t: chrono::DateTime<chrono::Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let backends: Vec<(String, Arc<Backend>)> = state.backends.read().await.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (account, backend) in backends {
        if matches!(&*backend, Backend::Imap(_)) {
            continue;
        }
        let Ok(events) = each!(&*backend, b => b.events(&stamp(now), &stamp(now + ahead)).await) else {
            continue;
        };
        for e in events.into_iter().filter(|e| !e.all_day && e.my_response != "declined") {
            let Ok(start) = chrono::DateTime::parse_from_rfc3339(&e.start) else { continue };
            let key = format!("{account}/{}/{}", e.id, e.start);
            if start < now || start > now + ahead || !told.insert(key) {
                continue;
            }
            let minutes = (start.with_timezone(&chrono::Utc) - now).num_minutes().max(0);
            let when = if minutes == 0 { "starting now".to_string() } else { format!("in {minutes} min") };
            let place = if e.location.is_empty() { String::new() } else { format!(" · {}", e.location) };
            let _ = app.notification().builder().title(if e.subject.is_empty() { "Event" } else { &e.subject }).body(format!("{when}{place}")).show();
            desktop::play_sound(&prefs);
        }
    }
}

#[tauri::command]
async fn get_auto_reply(state: State<'_, AppState>, account: String) -> Res<AutoReply> {
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.auto_reply().await)
}

#[tauri::command]
async fn set_auto_reply(state: State<'_, AppState>, account: String, reply: AutoReply) -> Res<()> {
    let backend = state.backend(&account).await?;
    each!(&*backend, b => b.set_auto_reply(&reply).await)
}

/// Sample mailbox only: deliver one message so rules and muting can be tried out.
#[tauri::command]
async fn simulate_incoming(app: AppHandle, state: State<'_, AppState>, account: String) -> Res<Delivery> {
    let backend = state.backend(&account).await?;
    let Backend::Demo(d) = &*backend else {
        return Err("Only available in the sample mailbox.".into());
    };
    let m = d.incoming();
    announce(&app, &state, &account, &backend, &[m]).pop().ok_or_else(|| "Nothing delivered.".to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
/// Whether the web view may load this itself: only the app's own pages.
fn stays_in_app(url: &tauri::Url) -> bool {
    match url.scheme() {
        "http" | "https" => matches!(url.host_str(), Some("localhost" | "tauri.localhost" | "127.0.0.1")),
        "mailto" | "tel" | "ftp" => false,
        _ => true,
    }
}

pub fn run() {
    // Started by an AI assistant as a go-between: no window, just pass messages on.
    if std::env::args().any(|a| a == "--mcp-stdio") {
        return mcp::stdio_bridge();
    }
    tauri::Builder::default()
        // A second launch hands over to the one already running (and passes on an email link).
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            show_main(app);
            if let Some(link) = argv.iter().find(|a| a.starts_with("mailto:")) {
                let _ = app.emit("compose:link", link);
            }
        }))
        .on_window_event(|window, event| {
            // Closing the window keeps the app in the tray, still checking mail.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.app_handle().state::<AppState>().prefs().close_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(
            // A link clicked in a message tries to load in the reading pane.
            // Stop that and hand the address to the app, which opens the browser.
            tauri::plugin::Builder::<tauri::Wry>::new("links")
                .on_navigation(|webview, url| {
                    if stays_in_app(url) {
                        return true;
                    }
                    eprintln!("[link] {} link clicked", url.scheme());
                    let _ = webview.emit("mail:link", url.as_str());
                    false
                })
                .build(),
        )
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let path = app.path().app_config_dir()?.join("postie.json");
            desktop::bring_over_old_settings(&path);
            let store: Store = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            // Mail kept on this computer; without it the app still works, asking the server each time.
            // It is encrypted with a key from the keyring. If the keyring can't be asked, an
            // already-encrypted copy stays shut for this run rather than being replaced.
            let key = match secrets::store_key() {
                Ok(key) => Some(key),
                Err(e) => {
                    eprintln!("[store] the keyring gave no key for the mail store: {e}");
                    None
                }
            };
            // A folder chosen in Settings comes first; if it can't be reached (a drive that
            // isn't plugged in, say) the standard place is used for this run.
            let chosen = store.mail_dir.as_deref().map(PathBuf::from).filter(|dir| match store::open(dir, key.as_deref()) {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("[store] the chosen mail folder could not be opened: {e}");
                    false
                }
            });
            if chosen.is_none() {
                if let Err(e) = app.path().app_data_dir().map_err(err).and_then(|dir| store::open(&dir, key.as_deref())) {
                    eprintln!("[store] local mail store could not be opened: {e}");
                }
            }
            if store::get().is_some() {
                eprintln!("[store] local mail store ready ({})", if store::encrypted() { "encrypted" } else { "not encrypted" });
            }
            app.manage(AppState {
                mcp: mcp::Runtime::default(),
                store: Mutex::new(store),
                path,
                backends: RwLock::new(HashMap::new()),
                errors: Mutex::new(HashMap::new()),
                http: reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?,
                cancel: Mutex::new(None),
                restored: AtomicBool::new(false),
                startup_link: Mutex::new(std::env::args().find(|a| a.starts_with("mailto:"))),
            });
            build_tray(app.handle())?;
            desktop::ensure_launcher();
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move { mcp::apply(&handle).await });
            enable_spell_check(app.handle());
            if std::env::args().any(|a| a == "--hidden") {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                }
            }
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                // Accounts sign in a moment after the window opens; start
                // watching soon after, then check three times a minute.
                tokio::time::sleep(Duration::from_secs(8)).await;
                tauri::async_runtime::spawn(sync::run(handle.clone()));
                loop {
                    poll_all(&handle).await;
                    tokio::time::sleep(Duration::from_secs(20)).await;
                }
            });
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    send_due(&handle).await;
                }
            });
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut told = std::collections::HashSet::new();
                tokio::time::sleep(Duration::from_secs(20)).await;
                loop {
                    remind_events(&handle, &mut told).await;
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            mcp::get_mcp,
            mcp::set_mcp,
            mcp::reset_mcp_token,
            transfer::export_mail,
            transfer::import_mail,
            transfer::stop_transfer,
            transfer::mail_storage,
            transfer::set_mail_dir,
            list_accounts,
            retry_account,
            add_demo_account,
            add_imap_account,
            sign_in,
            cancel_sign_in,
            get_sign_in_setup,
            save_sign_in_setup,
            remove_account,
            get_prefs,
            save_prefs,
            list_folders,
            refresh_folder_counts,
            create_folder,
            delete_folder,
            list_messages,
            search_messages,
            get_message,
            send_message,
            move_message,
            set_read,
            set_flag,
            delete_message,
            save_attachment,
            save_message,
            preview_attachment,
            open_attachment,
            unsubscribe_one_click,
            read_picture,
            list_rules,
            save_rule,
            delete_rule,
            run_rule,
            list_events,
            create_event,
            update_event,
            delete_event,
            respond_event,
            get_auto_reply,
            set_auto_reply,
            simulate_incoming,
            save_draft,
            discard_draft,
            schedule_message,
            list_scheduled,
            cancel_scheduled,
            get_ui_state,
            save_ui_state,
            cache_get,
            cache_put,
            cache_clear,
            set_tray_unread,
            take_startup_link,
            get_integration,
            set_autostart,
            set_default_mail,
            list_sounds,
            test_sound,
            lock_enabled,
            unlock,
            set_lock,
            pgp_encrypt,
            pgp_open
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_names_cannot_escape_the_downloads_folder() {
        assert_eq!(safe_file_name("../../.bashrc"), "bashrc");
        assert_eq!(safe_file_name("/etc/passwd"), "passwd");
        assert_eq!(safe_file_name("..\\..\\evil.txt"), "evil.txt");
        assert_eq!(safe_file_name("report.pdf"), "report.pdf");
        assert_eq!(safe_file_name(""), "attachment");
        assert_eq!(safe_file_name(".."), "attachment");
    }

    #[test]
    fn files_that_run_programs_are_not_opened_from_mail() {
        for bad in ["invoice.pdf.exe", "setup.sh", "Photo.DESKTOP", "tool.AppImage", "README", "update.rpm"] {
            assert!(runs_when_opened(bad), "{bad}");
        }
        for fine in ["report.pdf", "photo.jpg", "notes.txt", "sheet.xlsx", "invite.ics"] {
            assert!(!runs_when_opened(fine), "{fine}");
        }
    }

    #[test]
    fn saving_twice_does_not_overwrite() {
        let dir = std::env::temp_dir().join(format!("postie-test-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = free_path(&dir, "notes.txt");
        std::fs::write(&first, "a").unwrap();
        let second = free_path(&dir, "notes.txt");
        assert_eq!(second.file_name().unwrap(), "notes (1).txt");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
