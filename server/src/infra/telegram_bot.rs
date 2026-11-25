//! The Telegram Bot API: the bot token (encrypted with DPAPI), pairing with one chat, sending messages.
use super::dpapi;
use crate::domain::markdown;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// Bot API file downloads stop at 20 MB.
pub const MAX_FILE: u64 = 20 * 1024 * 1024;

pub static CODE: Mutex<String> = Mutex::new(String::new());

/// What the poller last saw, for GET /telegram/status: (bot @username, last error, last poll time).
pub static HEALTH: Mutex<(String, String, String)> = Mutex::new((String::new(), String::new(), String::new()));

/// Bot message id → the agent session it answered, so a reply to it continues that agent.
pub static THREADS: Mutex<Option<HashMap<i64, String>>> = Mutex::new(None);

/// The running bot, so other modules (the work clock) can message you.
pub static BOT: std::sync::OnceLock<std::sync::Arc<Bot>> = std::sync::OnceLock::new();

pub struct Bot {
    pub http: reqwest::Client,
    pub base: String,
    pub files: String,
}

impl Bot {
    pub async fn call(&self, method: &str, body: Value) -> Result<Value, String> {
        let res = self.http.post(format!("{}/{method}", self.base)).json(&body).send().await.map_err(|e| e.without_url().to_string())?;
        let v: Value = res.json().await.map_err(|e| e.without_url().to_string())?;
        if v["ok"] == true { Ok(v["result"].clone()) } else { Err(v["description"].as_str().unwrap_or("Telegram error").to_string()) }
    }

    /// Sends `text` (split at Telegram's 4096-character limit); returns the last message id.
    pub async fn say(&self, chat: i64, text: &str) -> Option<i64> {
        let chars: Vec<char> = text.chars().collect();
        let mut last = None;
        for part in chars.chunks(4000) {
            let r = self.call("sendMessage", json!({ "chat_id": chat, "text": part.iter().collect::<String>() })).await;
            last = r.ok().and_then(|m| m["message_id"].as_i64());
        }
        last
    }

    /// Sends an agent's Markdown answer formatted (Telegram HTML), split between paragraphs; a piece Telegram
    /// can't parse goes again as plain text. Returns the last message id.
    pub async fn say_markdown(&self, chat: i64, md: &str) -> Option<i64> {
        self.say_markdown_markup(chat, md, None).await
    }

    /// Like `say_markdown`, attaching `reply_markup` (e.g. an inline keyboard) to the final message chunk.
    pub async fn say_markdown_markup(&self, chat: i64, md: &str, reply_markup: Option<Value>) -> Option<i64> {
        let parts = markdown::split(md, 3500);
        let total = parts.len();
        let mut last = None;
        for (idx, part) in parts.into_iter().enumerate() {
            let mut html = json!({ "chat_id": chat, "text": markdown::to_telegram_html(&part), "parse_mode": "HTML", "link_preview_options": { "is_disabled": true } });
            let mut plain = json!({ "chat_id": chat, "text": part });
            if idx + 1 == total {
                if let Some(m) = &reply_markup {
                    html["reply_markup"] = m.clone();
                    plain["reply_markup"] = m.clone();
                }
            }
            let r = match self.call("sendMessage", html).await {
                Ok(m) => Ok(m),
                Err(e) => {
                    eprintln!("[relie] Telegram HTML rejected ({e}); sending plain text");
                    self.call("sendMessage", plain).await
                }
            };
            last = r.ok().and_then(|m| m["message_id"].as_i64()).or(last);
        }
        last
    }

    pub async fn download(&self, file_id: &str) -> Result<Vec<u8>, String> {
        let f = self.call("getFile", json!({ "file_id": file_id })).await?;
        let path = f["file_path"].as_str().ok_or("Telegram gave no file path")?;
        let res = self.http.get(format!("{}/{path}", self.files)).send().await.map_err(|e| e.without_url().to_string())?;
        Ok(res.bytes().await.map_err(|e| e.without_url().to_string())?.to_vec())
    }
}

/// Messages the paired chat, with optional inline buttons (label, callback data). No-op until the bot is paired.
pub async fn push(ws: &Path, text: &str, buttons: &[(&str, &str)], silent: bool) {
    let (Some(bot), Some(chat)) = (BOT.get(), paired_chat(ws)) else { return };
    let row: Vec<Value> = buttons.iter().map(|(t, d)| json!({ "text": t, "callback_data": d })).collect();
    let mut body = json!({ "chat_id": chat, "text": text, "disable_notification": silent });
    if !row.is_empty() {
        body["reply_markup"] = json!({ "inline_keyboard": [row] });
    }
    if let Err(e) = bot.call("sendMessage", body).await {
        eprintln!("[relie] Telegram push: {e}");
    }
}

pub fn secrets(ws: &Path) -> PathBuf {
    ws.join("secrets")
}

/// The bot token: telegram.token (plain, as you saved it) is encrypted to telegram.token.dpapi and removed.
pub fn token(ws: &Path) -> Option<String> {
    let (plain, enc) = (secrets(ws).join("telegram.token"), secrets(ws).join("telegram.token.dpapi"));
    if let Ok(t) = std::fs::read_to_string(&plain) {
        let t = t.trim().to_string();
        if !t.is_empty() && std::fs::write(&enc, dpapi::protect(t.as_bytes()).ok()?).is_ok() {
            let _ = std::fs::remove_file(&plain);
        }
        return Some(t);
    }
    String::from_utf8(dpapi::unprotect(&std::fs::read(enc).ok()?).ok()?).ok()
}

/// What's wrong with a token's shape (BotFather's look like "123456789:AAH..."), without revealing it.
pub fn token_problem(t: &str) -> Option<String> {
    let (id, secret) = match t.split_once(':') {
        Some(p) => p,
        None => return Some("no ':' in it; BotFather tokens look like 123456789:AAH... (copy the whole line under 'Use this token')".into()),
    };
    if t.contains(['"', '\'', ' ', '=']) {
        return Some("it contains quotes, spaces or '=': save only the token itself".into());
    }
    if id.to_ascii_lowercase().starts_with("bot") {
        return Some("it starts with 'bot': drop that prefix".into());
    }
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return Some("the part before ':' should be only digits".into());
    }
    if secret.len() < 30 || !secret.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Some(format!("the part after ':' is {} characters; expected about 35 letters, digits, '_' or '-'", secret.len()));
    }
    None
}

/// The conversation your messages continue (until /new). In a file so it survives restarts.
pub fn current_file(ws: &Path) -> PathBuf {
    secrets(ws).join("telegram.current")
}

pub fn current(ws: &Path) -> Option<String> {
    std::fs::read_to_string(current_file(ws)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub fn paired_chat(ws: &Path) -> Option<i64> {
    std::fs::read_to_string(secrets(ws).join("telegram.chat")).ok()?.trim().parse().ok()
}

/// Voice note (Opus) → 16 kHz f32 samples with ffmpeg.
pub async fn decode_voice_samples(bytes: Vec<u8>) -> Result<Vec<f32>, String> {
    let tmp = std::env::temp_dir().join(format!("relie-voice-{}.oga", chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()));
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    let out = tokio::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .creation_flags(crate::infra::os::NO_WINDOW)
        .arg(&tmp)
        .args(["-f", "f32le", "-ar", "16000", "-ac", "1", "-"])
        .output()
        .await;
    let _ = std::fs::remove_file(&tmp);
    let out = out.map_err(|e| format!("ffmpeg: {e}"))?;
    if !out.status.success() {
        return Err(format!("ffmpeg: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    pub fn token_shapes() {
        let good = format!("123456789:{}", "A".repeat(35));
        assert_eq!(token_problem(&good), None);
        assert!(token_problem(&format!("bot{good}")).is_some());
        assert!(token_problem(&format!("\"{good}\"")).is_some());
        assert!(token_problem("my_relie_bot").is_some());
    }
}
