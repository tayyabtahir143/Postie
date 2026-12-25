//! Browser sign-in ("Sign in with Microsoft / Google").
//!
//! The app opens the provider's own login page in the browser and listens on
//! a local port for the redirect that carries the result (authorisation code
//! with PKCE). Passwords are typed into the provider's page, never into this
//! app.

use crate::graph::{self, TokenSet};
use crate::model::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Notify;

pub const SETUP_NEEDED: &str = "setup-needed";
const GOOGLE_AUTH: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN: &str = "https://oauth2.googleapis.com/token";
/// "gmail.settings.basic" lets rules be saved as Gmail filters, which run when the app is closed.
const GOOGLE_SCOPES: &str = "https://mail.google.com/ https://www.googleapis.com/auth/gmail.settings.basic https://www.googleapis.com/auth/calendar.events openid email profile";
const MICROSOFT: &str = "https://login.microsoftonline.com/common/oauth2/v2.0";
const WAIT: Duration = Duration::from_secs(300);

/// The app's own registrations with each provider. These identify the app,
/// not the person signing in.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Clients {
    pub microsoft_client_id: String,
    pub google_client_id: String,
    pub google_client_secret: String,
}

impl Clients {
    /// Registrations built into this copy of the app, if any.
    pub fn embedded() -> Self {
        serde_json::from_str(include_str!("../oauth_clients.json")).unwrap_or_default()
    }

    /// Values saved in Settings win; anything left empty falls back to `other`.
    pub fn or(self, other: Clients) -> Self {
        let pick = |a: String, b: String| if a.trim().is_empty() { b } else { a.trim().to_string() };
        Clients {
            microsoft_client_id: pick(self.microsoft_client_id, other.microsoft_client_id),
            google_client_id: pick(self.google_client_id, other.google_client_id),
            google_client_secret: pick(self.google_client_secret, other.google_client_secret),
        }
    }
}

fn enc(s: &str) -> String {
    urlencoding::encode(s).into_owned()
}

pub fn random_token() -> Res<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(err)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn challenge_for(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// A fresh PKCE verifier and its S256 challenge.
pub fn pkce() -> Res<(String, String)> {
    let verifier = random_token()?;
    let challenge = challenge_for(&verifier);
    Ok((verifier, challenge))
}

pub async fn listen() -> Res<(TcpListener, u16)> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(err)?;
    let port = listener.local_addr().map_err(err)?.port();
    Ok((listener, port))
}

fn page(title: &str, text: &str) -> String {
    let body = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Postie</title></head>\
         <body style=\"font:16px system-ui,sans-serif;margin:15vh auto;max-width:28em;text-align:center;color:#1f1c18\">\
         <h1 style=\"font-size:22px\">{}</h1><p>{}</p></body></html>",
        escape_html(title),
        escape_html(text)
    );
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

/// What a redirect request to the local port means.
#[derive(Debug, PartialEq)]
pub enum Redirect {
    Code(String),
    Denied(String),
    /// Something else hit the port (a favicon request, a stray probe).
    Unrelated,
}

pub fn read_redirect(request_line: &str, state: &str) -> Redirect {
    let Some(target) = request_line.split_whitespace().nth(1) else { return Redirect::Unrelated };
    let Some((_, query)) = target.split_once('?') else { return Redirect::Unrelated };
    let mut code = None;
    let mut error = None;
    let mut got_state = None;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let v = urlencoding::decode(&v.replace('+', " ")).map(|c| c.into_owned()).unwrap_or_default();
        match k {
            "code" => code = Some(v),
            "state" => got_state = Some(v),
            "error_description" => error = Some(v),
            "error" => error = error.or(Some(v)),
            _ => {}
        }
    }
    // The state value proves the redirect belongs to the sign-in we started.
    if got_state.as_deref() != Some(state) {
        return Redirect::Unrelated;
    }
    match (code, error) {
        (Some(c), _) if !c.is_empty() => Redirect::Code(c),
        (_, Some(e)) => Redirect::Denied(e),
        _ => Redirect::Unrelated,
    }
}

/// Wait for the browser to come back with an authorisation code.
pub async fn wait_for_code(listener: TcpListener, state: &str, cancel: Arc<Notify>) -> Res<String> {
    let serve = async {
        loop {
            let (mut socket, _) = listener.accept().await.map_err(err)?;
            let mut buf = vec![0u8; 8192];
            let n = match tokio::time::timeout(Duration::from_secs(5), socket.read(&mut buf)).await {
                Ok(Ok(n)) => n,
                _ => continue,
            };
            let request = String::from_utf8_lossy(&buf[..n]);
            let outcome = read_redirect(request.lines().next().unwrap_or(""), state);
            let reply = match &outcome {
                Redirect::Code(_) => page("You're signed in", "You can close this tab and go back to Postie."),
                Redirect::Denied(_) => page("Sign-in didn't finish", "You can close this tab and try again from Postie."),
                Redirect::Unrelated => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
            };
            let _ = socket.write_all(reply.as_bytes()).await;
            let _ = socket.shutdown().await;
            match outcome {
                Redirect::Code(code) => return Ok(code),
                Redirect::Denied(why) => return Err(format!("Sign-in didn't finish: {why}")),
                Redirect::Unrelated => {}
            }
        }
    };
    tokio::select! {
        result = serve => result,
        _ = cancel.notified() => Err("Sign-in cancelled.".to_string()),
        _ = tokio::time::sleep(WAIT) => Err("Sign-in timed out. Try again.".to_string()),
    }
}

async fn post_form(http: &Client, url: &str, form: &[(&str, &str)], who: &str) -> Res<Value> {
    let resp = http.post(url).form(form).send().await.map_err(err)?;
    let ok = resp.status().is_success();
    let v: Value = resp.json().await.map_err(err)?;
    if ok {
        return Ok(v);
    }
    let desc = v["error_description"].as_str().unwrap_or("").lines().next().unwrap_or("").to_string();
    Err(format!("{who} sign-in failed ({}): {desc}", v["error"].as_str().unwrap_or("error")))
}

// ---- Microsoft ----

pub fn microsoft_redirect(port: u16) -> String {
    format!("http://localhost:{port}")
}

pub fn microsoft_url(client_id: &str, port: u16, state: &str, challenge: &str) -> String {
    format!(
        "{MICROSOFT}/authorize?client_id={}&response_type=code&response_mode=query&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256&prompt=select_account",
        enc(client_id),
        enc(&microsoft_redirect(port)),
        enc(graph::SCOPES),
        enc(state),
        enc(challenge)
    )
}

pub async fn microsoft_exchange(http: &Client, client_id: &str, port: u16, code: &str, verifier: &str) -> Res<TokenSet> {
    let redirect = microsoft_redirect(port);
    let v = post_form(
        http,
        &format!("{MICROSOFT}/token"),
        &[
            ("grant_type", "authorization_code"),
            ("client_id", client_id),
            ("code", code),
            ("redirect_uri", &redirect),
            ("code_verifier", verifier),
            ("scope", graph::SCOPES),
        ],
        "Microsoft",
    )
    .await?;
    graph::token_set(&v)
}

// ---- Google ----

pub struct GoogleSignIn {
    pub access: String,
    pub refresh: String,
    pub expires_in: u64,
    pub email: String,
    pub name: String,
}

pub fn google_redirect(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

pub fn google_url(client_id: &str, port: u16, state: &str, challenge: &str) -> String {
    format!(
        "{GOOGLE_AUTH}?client_id={}&response_type=code&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256&access_type=offline&prompt=consent",
        enc(client_id),
        enc(&google_redirect(port)),
        enc(GOOGLE_SCOPES),
        enc(state),
        enc(challenge)
    )
}

/// Read the name and address out of the ID token Google returns. It arrives
/// straight from Google over TLS, so its signature isn't re-checked here.
pub fn id_claims(id_token: &str) -> (String, String) {
    let claims: Value = id_token
        .split('.')
        .nth(1)
        .and_then(|p| URL_SAFE_NO_PAD.decode(p.trim_end_matches('=')).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let text = |k: &str| claims[k].as_str().unwrap_or("").to_string();
    (text("email"), text("name"))
}

pub async fn google_exchange(http: &Client, clients: &Clients, port: u16, code: &str, verifier: &str) -> Res<GoogleSignIn> {
    let redirect = google_redirect(port);
    let v = post_form(
        http,
        GOOGLE_TOKEN,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &clients.google_client_id),
            ("client_secret", &clients.google_client_secret),
            ("code", code),
            ("redirect_uri", &redirect),
            ("code_verifier", verifier),
        ],
        "Google",
    )
    .await?;
    let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let (email, name) = id_claims(&text("id_token"));
    if text("access_token").is_empty() || text("refresh_token").is_empty() || email.is_empty() {
        return Err("Google did not return everything needed to stay signed in. Try again.".into());
    }
    Ok(GoogleSignIn { access: text("access_token"), refresh: text("refresh_token"), expires_in: v["expires_in"].as_u64().unwrap_or(3600), email, name })
}

/// A new access token and how many seconds it lasts.
pub async fn google_refresh(http: &Client, clients: &Clients, refresh: &str) -> Res<(String, u64)> {
    let v = post_form(
        http,
        GOOGLE_TOKEN,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", &clients.google_client_id),
            ("client_secret", &clients.google_client_secret),
            ("refresh_token", refresh),
        ],
        "Google",
    )
    .await?;
    let access = v["access_token"].as_str().unwrap_or("").to_string();
    if access.is_empty() {
        return Err("Google did not return an access token.".into());
    }
    Ok((access, v["expires_in"].as_u64().unwrap_or(3600)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_the_published_example() {
        // RFC 7636, appendix B.
        assert_eq!(challenge_for("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let (verifier, challenge) = pkce().unwrap();
        assert_eq!(verifier.len(), 43);
        assert_eq!(challenge_for(&verifier), challenge);
        assert_ne!(random_token().unwrap(), random_token().unwrap());
    }

    #[test]
    fn redirect_is_only_accepted_with_the_right_state() {
        assert_eq!(read_redirect("GET /?code=abc%2F1&state=s1 HTTP/1.1", "s1"), Redirect::Code("abc/1".into()));
        assert_eq!(read_redirect("GET /?state=s1&code=abc HTTP/1.1", "s1"), Redirect::Code("abc".into()));
        assert_eq!(read_redirect("GET /?code=abc&state=other HTTP/1.1", "s1"), Redirect::Unrelated);
        assert_eq!(read_redirect("GET /?code=abc HTTP/1.1", "s1"), Redirect::Unrelated);
        assert_eq!(read_redirect("GET /favicon.ico HTTP/1.1", "s1"), Redirect::Unrelated);
        assert_eq!(read_redirect("", "s1"), Redirect::Unrelated);
        assert_eq!(
            read_redirect("GET /?error=access_denied&error_description=User+said+no&state=s1 HTTP/1.1", "s1"),
            Redirect::Denied("User said no".into())
        );
    }

    #[test]
    fn sign_in_links_carry_the_redirect_and_challenge() {
        let ms = microsoft_url("app-1", 5000, "st", "ch");
        assert!(ms.starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/authorize?client_id=app-1&"));
        assert!(ms.contains("redirect_uri=http%3A%2F%2Flocalhost%3A5000"));
        assert!(ms.contains("code_challenge=ch&code_challenge_method=S256"));
        let g = google_url("app-2", 5001, "st", "ch");
        assert!(g.starts_with("https://accounts.google.com/o/oauth2/v2/auth?client_id=app-2&"));
        assert!(g.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A5001"));
        assert!(g.contains("scope=https%3A%2F%2Fmail.google.com%2F%20https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fgmail.settings.basic%20https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fcalendar.events%20openid%20email%20profile"));
        assert!(g.contains("access_type=offline"));
    }

    #[test]
    fn id_token_gives_name_and_address() {
        let payload = URL_SAFE_NO_PAD.encode(br#"{"email":"you@postie.example","name":"Sample User"}"#);
        assert_eq!(id_claims(&format!("h.{payload}.s")), ("you@postie.example".into(), "Sample User".into()));
        assert_eq!(id_claims("garbage"), (String::new(), String::new()));
    }

    #[test]
    fn saved_registrations_override_built_in_ones() {
        let saved = Clients { microsoft_client_id: " mine ".into(), ..Default::default() };
        let built_in = Clients { microsoft_client_id: "theirs".into(), google_client_id: "g".into(), google_client_secret: "s".into() };
        let c = saved.or(built_in);
        assert_eq!((c.microsoft_client_id.as_str(), c.google_client_id.as_str(), c.google_client_secret.as_str()), ("mine", "g", "s"));
    }

    #[test]
    fn local_redirect_round_trip() {
        tauri::async_runtime::block_on(async {
            let (listener, port) = listen().await.unwrap();
            let cancel = Arc::new(Notify::new());
            let waiter = tokio::spawn(async move { wait_for_code(listener, "st8", cancel).await });
            // A stray request first, then the real redirect.
            for path in ["/favicon.ico", "/?code=the-code&state=st8"] {
                let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                s.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes()).await.unwrap();
                let mut reply = String::new();
                s.read_to_string(&mut reply).await.unwrap();
                assert!(reply.starts_with(if path.starts_with("/?") { "HTTP/1.1 200" } else { "HTTP/1.1 404" }));
            }
            assert_eq!(waiter.await.unwrap().unwrap(), "the-code");
        });
    }
}
