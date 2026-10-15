//! Google Drive uploads straight from disk (agents can't push a multi-MB file through an MCP tool argument).
//! You sign in once in your browser (OAuth for desktop apps, PKCE, redirect back to this server on 127.0.0.1);
//! the refresh token is saved encrypted for your Windows account (DPAPI). Agents only call the drive.ps1 tool and
//! never see a token. Needs your own OAuth client: workspace/secrets/google-oauth.json (see the google-drive skill).
use super::dpapi;
use crate::app::{bad, e500, Error, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

// Full Drive scope: "drive.file" can't see folders made elsewhere (your existing folders), so it would duplicate them.
pub const SCOPE: &str = "https://www.googleapis.com/auth/drive";

pub const FOLDER: &str = "application/vnd.google-apps.folder";

pub const LOGIN_WAIT: Duration = Duration::from_secs(5 * 60);

/// The OAuth flow waiting for its browser redirect: (state, where to send the code).
pub static PENDING: Mutex<Option<(String, tokio::sync::oneshot::Sender<String>)>> = Mutex::new(None);

pub static LOGIN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub static ACCESS: Mutex<Option<(String, Instant)>> = Mutex::new(None);

// ---------- OAuth client + saved token ----------
pub struct Client {
    id: String,
    secret: String,
}

use crate::app::e502;

pub fn client(ws: &Path) -> Result<Client> {
    let path = ws.join("secrets").join("google-oauth.json");
    let missing = || {
        bad(format!(
            "Google Drive isn't set up: save your OAuth client (Desktop app) JSON as {}. See skills/google-drive/SKILL.md.",
            path.display()
        ))
    };
    let v: Value = serde_json::from_slice(&std::fs::read(&path).map_err(|_| missing())?).map_err(|_| missing())?;
    let c = v.get("installed").unwrap_or(&v);
    let get = |k: &str| c[k].as_str().map(str::to_string).ok_or_else(missing);
    Ok(Client { id: get("client_id")?, secret: get("client_secret")? })
}

pub fn token_file(ws: &Path) -> PathBuf {
    ws.join("secrets").join("google-drive.token")
}

pub fn load_refresh(ws: &Path) -> Option<String> {
    String::from_utf8(dpapi::unprotect(&std::fs::read(token_file(ws)).ok()?).ok()?).ok()
}

pub fn save_refresh(ws: &Path, token: &str) -> std::io::Result<()> {
    let path = token_file(ws);
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, dpapi::protect(token.as_bytes())?)
}

pub fn random_b64(n: usize) -> String {
    let mut b = vec![0u8; n];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).expect("system RNG");
    URL_SAFE_NO_PAD.encode(b)
}

pub fn redirect_uri() -> String {
    let port = std::env::var("RELIE_PORT").unwrap_or_else(|_| "7777".into());
    format!("http://127.0.0.1:{port}/drive/callback")
}

pub async fn token_request(form: &[(&str, &str)]) -> Result<Value> {
    let res = reqwest::Client::new().post("https://oauth2.googleapis.com/token").form(form).send().await.map_err(e502)?;
    let ok = res.status().is_success();
    let v: Value = res.json().await.map_err(e502)?;
    if ok {
        return Ok(v);
    }
    let why = v["error_description"].as_str().or(v["error"].as_str()).unwrap_or("unknown error");
    Err(Error::Unauthorized(format!("Google sign-in failed: {why}")))
}

pub fn remember_access(v: &Value) -> Option<String> {
    let a = v["access_token"].as_str()?.to_string();
    let ttl = v["expires_in"].as_u64().unwrap_or(3600);
    *ACCESS.lock().unwrap() = Some((a.clone(), Instant::now() + Duration::from_secs(ttl.saturating_sub(60))));
    Some(a)
}

/// The sign-in page in a new window of RELIE_LOGIN_BROWSER, Brave or Chrome (where you're signed in to Google),
/// else the default browser. Only this https URL is passed; nothing else runs.
pub fn open_browser(url: &str) -> std::io::Result<()> {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    let candidates = [
        std::env::var("RELIE_LOGIN_BROWSER").unwrap_or_default(),
        format!(r"{pf}\BraveSoftware\Brave-Browser\Application\brave.exe"),
        format!(r"{pf}\Google\Chrome\Application\chrome.exe"),
    ];
    match candidates.iter().find(|c| !c.is_empty() && Path::new(c).is_file()) {
        Some(exe) => std::process::Command::new(exe).args(["--new-window", url]).spawn().map(drop),
        None => std::process::Command::new("explorer.exe").arg(url).spawn().map(drop),
    }
}

/// Opens Google's consent page in your default browser and waits for the redirect to /drive/callback.
pub async fn login(ws: &Path) -> Result<String> {
    let _one = LOGIN_LOCK.lock().await;
    if let Some(t) = load_refresh(ws) {
        return Ok(t); // someone finished signing in while we waited
    }
    let c = client(ws)?;
    let (state, verifier) = (random_b64(24), random_b64(48));
    let challenge = URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()));
    let url = reqwest::Url::parse_with_params(
        "https://accounts.google.com/o/oauth2/v2/auth",
        &[
            ("client_id", c.id.as_str()),
            ("redirect_uri", &redirect_uri()),
            ("response_type", "code"),
            ("scope", SCOPE),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("access_type", "offline"),
            ("prompt", "consent"),
        ],
    )
    .map_err(e500)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    *PENDING.lock().unwrap() = Some((state, tx));
    open_browser(url.as_str()).map_err(e500)?;
    let code = match tokio::time::timeout(LOGIN_WAIT, rx).await {
        Ok(Ok(code)) => code,
        Ok(Err(_)) => return Err(Error::Unauthorized("Google sign-in was cancelled or blocked".into())),
        Err(_) => {
            *PENDING.lock().unwrap() = None;
            return Err(Error::Timeout("Google sign-in wasn't finished within 5 minutes".into()));
        }
    };
    let v = token_request(&[
        ("client_id", &c.id),
        ("client_secret", &c.secret),
        ("code", &code),
        ("code_verifier", &verifier),
        ("grant_type", "authorization_code"),
        ("redirect_uri", &redirect_uri()),
    ])
    .await?;
    let refresh = v["refresh_token"].as_str().ok_or_else(|| e502("Google returned no refresh token"))?.to_string();
    save_refresh(ws, &refresh).map_err(e500)?;
    remember_access(&v);
    Ok(refresh)
}

/// A valid access token, refreshing it (or signing in first, if `can_login`) as needed.
pub async fn access(ws: &Path, can_login: bool) -> Result<String> {
    if let Some((a, until)) = ACCESS.lock().unwrap().clone() {
        if Instant::now() < until {
            return Ok(a);
        }
    }
    for attempt in 0..2 {
        let refresh = match load_refresh(ws) {
            Some(t) => t,
            None if can_login => login(ws).await?,
            None => return Err(Error::Unauthorized("Google Drive sign-in required".into())),
        };
        let c = client(ws)?;
        let form = [("client_id", c.id.as_str()), ("client_secret", &c.secret), ("refresh_token", &refresh), ("grant_type", "refresh_token")];
        match token_request(&form).await {
            Ok(v) => return remember_access(&v).ok_or_else(|| e502("Google returned no access token")),
            // revoked or expired (apps left in "Testing" get 7-day tokens): forget it, sign in again once
            Err(e) => {
                let _ = std::fs::remove_file(token_file(ws));
                if !can_login || attempt == 1 {
                    return Err(e);
                }
            }
        }
    }
    unreachable!()
}

/// Google redirects the browser here after consent. Only the flow we started (matching `state`) is accepted.
/// Returns the message to show in that browser tab.
pub fn finish_login(state: Option<&str>, code: Option<String>, error: Option<&str>) -> String {
    let mut pending = PENDING.lock().unwrap();
    if !pending.as_ref().is_some_and(|(st, _)| state == Some(st.as_str())) {
        return "This sign-in link is stale. Start again from Relie.".into();
    }
    let (_, tx) = pending.take().unwrap();
    match code {
        Some(code) => {
            let _ = tx.send(code);
            "Google Drive is connected to Relie.".into()
        }
        None => format!("Google sign-in was cancelled ({}).", error.unwrap_or_default().replace('<', "")),
    }
}

pub fn status(ws: &Path) -> Value {
    json!({ "configured": client(ws).is_ok(), "signedIn": load_refresh(ws).is_some() })
}

/// Signs in now (opens the browser) unless a working sign-in is saved.
pub async fn sign_in(ws: &Path) -> Result<()> {
    access(ws, true).await.map(drop)
}

// ---------- Drive API ----------
pub fn escape_q(name: &str) -> String {
    name.replace('\\', "\\\\").replace('\'', "\\'")
}

pub async fn api(req: reqwest::RequestBuilder) -> Result<Value> {
    let res = req.send().await.map_err(e502)?;
    let status = res.status();
    let v: Value = res.json().await.unwrap_or(Value::Null);
    if status.is_success() {
        Ok(v)
    } else {
        Err(e502(format!("Drive: {}", v["error"]["message"].as_str().unwrap_or(status.as_str()))))
    }
}

/// The child of `parent` named `name` (case-insensitive, so "Courses" reuses an existing "COURSES"): a folder or a file.
pub async fn find_child(http: &reqwest::Client, token: &str, parent: &str, name: &str, folder: bool) -> Result<Option<String>> {
    let kind = if folder { "=" } else { "!=" };
    let q = format!("'{}' in parents and trashed = false and mimeType {kind} '{FOLDER}'", escape_q(parent));
    let mut page: Option<String> = None;
    loop {
        let mut req = http
            .get("https://www.googleapis.com/drive/v3/files")
            .bearer_auth(token)
            .query(&[("q", q.as_str()), ("fields", "nextPageToken,files(id,name)"), ("pageSize", "1000")]);
        if let Some(p) = &page {
            req = req.query(&[("pageToken", p)]);
        }
        let v = api(req).await?;
        let hit = v["files"].as_array().into_iter().flatten().find(|f| f["name"].as_str().is_some_and(|n| n.to_lowercase() == name.to_lowercase()));
        if let Some(f) = hit {
            return Ok(f["id"].as_str().map(str::to_string));
        }
        match v["nextPageToken"].as_str() {
            Some(p) => page = Some(p.into()),
            None => return Ok(None),
        }
    }
}

/// "Courses/2026-2/Big-Data/3" → its folder id, creating the folders that are missing. "" = My Drive.
pub async fn folder_path(http: &reqwest::Client, token: &str, path: &str) -> Result<String> {
    let mut id = "root".to_string();
    for part in path.split(['/', '\\']).map(str::trim).filter(|p| !p.is_empty()) {
        id = match find_child(http, token, &id, part, true).await? {
            Some(found) => found,
            None => {
                let body = json!({ "name": part, "mimeType": FOLDER, "parents": [id] });
                let v = api(http.post("https://www.googleapis.com/drive/v3/files").bearer_auth(token).json(&body)).await?;
                v["id"].as_str().ok_or_else(|| e502("Drive didn't return the new folder id"))?.to_string()
            }
        };
    }
    Ok(id)
}

pub fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("mp4") => "video/mp4",
        Some("zip") => "application/zip",
        Some("txt" | "md" | "typ") => "text/plain",
        _ => "application/octet-stream",
    }
}

/// Uploads as-is (no conversion to Google Docs/Slides). A file with the same name in that folder gets a new
/// version instead of a duplicate, so its link stays the same.
/// `folder`: a Drive folder path from My Drive, e.g. "Courses/2026-2/Big-Data/3"; missing folders are created.
pub async fn upload(ws: &Path, file: &Path, folder_path_str: &str) -> Result<Value> {
    let name = file.file_name().unwrap().to_string_lossy().to_string();
    let token = access(ws, true).await?;
    let http = reqwest::Client::new();
    let folder = folder_path(&http, &token, folder_path_str).await?;
    let existing = find_child(&http, &token, &folder, &name, false).await?;
    let ctype = mime(file);

    // Resumable upload: one request opens the session, one PUT sends the bytes.
    // ponytail: reads the whole file into memory; stream it (reqwest "stream" feature) if multi-GB uploads ever matter.
    let start = match &existing {
        Some(id) => http.patch(format!("https://www.googleapis.com/upload/drive/v3/files/{id}")).json(&json!({})),
        None => http.post("https://www.googleapis.com/upload/drive/v3/files").json(&json!({ "name": name, "parents": [folder] })),
    };
    let res = start
        .bearer_auth(&token)
        .query(&[("uploadType", "resumable"), ("fields", "id,name,webViewLink")])
        .header("X-Upload-Content-Type", ctype)
        .send()
        .await
        .map_err(e502)?;
    if !res.status().is_success() {
        return Err(e502(format!("Drive refused the upload: {}", res.text().await.unwrap_or_default())));
    }
    let session = res.headers().get("location").and_then(|l| l.to_str().ok()).ok_or_else(|| e502("Drive gave no upload URL"))?.to_string();
    let bytes = tokio::fs::read(file).await.map_err(e500)?;
    let size = bytes.len();
    let v = api(http.put(session).header("Content-Type", ctype).body(bytes)).await?;
    Ok(json!({
        "ok": true,
        "action": if existing.is_some() { "updated" } else { "uploaded" },
        "name": v["name"],
        "id": v["id"],
        "link": v["webViewLink"],
        "folder": folder_path_str,
        "bytes": size,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::paths::private_to_relie;

    #[test]
    fn names_escaped_secrets_private_mime_known() {
        assert_eq!(escape_q("Ana's \\ notes"), "Ana\\'s \\\\ notes");
        assert!(private_to_relie("secrets/google-drive.token") && private_to_relie("Browser\\x") && !private_to_relie("output/a.pdf"));
        assert_eq!(mime(Path::new("a/Presentacion.PPTX")), "application/vnd.openxmlformats-officedocument.presentationml.presentation");
        assert_eq!(mime(Path::new("x.bin")), "application/octet-stream");
    }
}
