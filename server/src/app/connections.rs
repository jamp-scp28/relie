//! Optional connections, set up from the UI: Google Drive (your own OAuth client) and voice API keys.
//! Secrets are only ever written, never sent back; status says "configured / signed in".
use super::{bad, e500, emit, AppState, Result};
use crate::infra::google_drive;
use serde_json::{json, Value};

pub fn drive_status(s: &AppState) -> Value {
    google_drive::status(&s.ws)
}

/// Saves your Google OAuth client (the JSON Google Cloud gives for a "Desktop app" client).
pub fn drive_set_client(s: &AppState, json_bytes: &[u8]) -> Result<Value> {
    let v: Value = serde_json::from_slice(json_bytes).map_err(|_| bad("That isn't a JSON file"))?;
    let c = v.get("installed").unwrap_or(&v);
    if c["client_id"].as_str().is_none() || c["client_secret"].as_str().is_none() {
        return Err(bad("That JSON has no client_id/client_secret: download it from Google Cloud → Credentials → your Desktop app client"));
    }
    let dir = s.ws.join("secrets");
    std::fs::create_dir_all(&dir).map_err(e500)?;
    std::fs::write(dir.join("google-oauth.json"), json_bytes).map_err(e500)?;
    emit(s, json!({ "type": "settings" }));
    Ok(drive_status(s))
}

/// Forgets the Google sign-in (the next upload asks again).
pub fn drive_sign_out(s: &AppState) -> Result<Value> {
    let _ = std::fs::remove_file(google_drive::token_file(&s.ws));
    *google_drive::ACCESS.lock() = None;
    emit(s, json!({ "type": "settings" }));
    Ok(drive_status(s))
}

pub fn voice_keys_status(s: &AppState) -> Value {
    crate::infra::voice::voice_keys_status(&s.ws)
}

pub fn voice_set_key(s: &AppState, provider: &str, api_key: &str) -> Result<Value> {
    crate::infra::voice::save_api_key(&s.ws, provider, api_key).map_err(bad)?;
    emit(s, json!({ "type": "settings" }));
    Ok(voice_keys_status(s))
}

pub fn voice_delete_key(s: &AppState, provider: &str) -> Result<Value> {
    crate::infra::voice::delete_api_key(&s.ws, provider).map_err(bad)?;
    emit(s, json!({ "type": "settings" }));
    Ok(voice_keys_status(s))
}
