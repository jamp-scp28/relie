//! Optional connections, set up from the UI: a Telegram bot (yours, from @BotFather) and Google Drive (your own
//! OAuth client). Secrets are only ever written, never sent back; status says "configured / signed in".
use super::{bad, e500, emit, AppState, Error, Result};
use crate::infra::{dpapi, google_drive, telegram_bot as tg};
use serde_json::{json, Value};

pub fn telegram_status(s: &AppState) -> Value {
    let paired = tg::paired_chat(&s.ws).is_some();
    let code = if paired { None } else { Some(tg::CODE.lock().unwrap().clone()).filter(|c| !c.is_empty()) };
    let (bot, error, polled) = tg::HEALTH.lock().unwrap().clone();
    let tok = tg::token(&s.ws);
    json!({
        "configured": tok.is_some(), "paired": paired, "pairCode": code,
        "tokenProblem": tok.as_deref().and_then(tg::token_problem),
        "bot": (!bot.is_empty()).then(|| format!("@{bot}")), "lastError": (!error.is_empty()).then_some(error),
        "lastPoll": (!polled.is_empty()).then_some(polled),
    })
}

/// Checks the token with Telegram (getMe) and saves it encrypted. The bot connects within 30 s and shows a pairing code.
pub async fn telegram_set_token(s: &AppState, token: &str) -> Result<Value> {
    let tok = token.trim();
    if let Some(problem) = tg::token_problem(tok) {
        return Err(bad(format!("That doesn't look like a bot token: {problem}")));
    }
    let probe = tg::Bot { http: reqwest::Client::new(), base: format!("https://api.telegram.org/bot{tok}"), files: String::new() };
    let me = probe.call("getMe", json!({})).await.map_err(|e| Error::Upstream(format!("Telegram rejected it ({e}); copy the token again from @BotFather")))?;
    std::fs::create_dir_all(tg::secrets(&s.ws)).map_err(e500)?;
    let enc = dpapi::protect(tok.as_bytes()).map_err(e500)?;
    std::fs::write(tg::secrets(&s.ws).join("telegram.token.dpapi"), enc).map_err(e500)?;
    emit(s, json!({ "type": "settings" }));
    Ok(json!({ "bot": format!("@{}", me["username"].as_str().unwrap_or("your bot")) }))
}

/// Forgets the bot: token, paired chat and conversation. A bot that's already running stops at the next restart.
pub fn telegram_forget(s: &AppState) -> Result<Value> {
    for f in ["telegram.token", "telegram.token.dpapi", "telegram.chat", "telegram.paircode", "telegram.current"] {
        let _ = std::fs::remove_file(tg::secrets(&s.ws).join(f));
    }
    emit(s, json!({ "type": "settings" }));
    Ok(json!({ "ok": true, "restart": true }))
}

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
    *google_drive::ACCESS.lock().unwrap() = None;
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
