//! Telegram setup pages: paste the BotFather token, see the pairing code.
use crate::app::{connections, AppState};
use crate::infra::telegram_bot::{paired_chat, CODE, HEALTH};
use axum::{extract::State, Json};
use serde_json::Value;

pub async fn status(State(s): State<AppState>) -> Json<Value> {
    Json(connections::telegram_status(&s))
}

fn page(body: &str) -> axum::response::Html<String> {
    axum::response::Html(format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'><title>Relie · Telegram</title>\
         <body style=\"font:16px system-ui;max-width:640px;margin:3em auto;padding:0 16px;line-height:1.5\">\
         <h2>Telegram bot</h2>{body}</body>"
    ))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// GET /telegram/setup: paste the BotFather token here (instead of making a file), see the pairing code.
pub async fn setup_page(State(s): State<AppState>) -> axum::response::Html<String> {
    let bot = HEALTH.lock().unwrap().0.clone();
    let state = if paired_chat(&s.ws).is_some() {
        format!("<p>✅ Connected{}. You can close this page.</p>", if bot.is_empty() { String::new() } else { format!(" as <b>@{}</b>", esc(&bot)) })
    } else if !bot.is_empty() {
        let code = CODE.lock().unwrap().clone();
        format!("<p>Token OK: <b>@{}</b>. Now send this to your bot in Telegram:</p><p style=\"font-size:1.6em\"><code>/pair {code}</code></p><p>Then reload this page.</p>", esc(&bot))
    } else {
        "<p>Not connected yet.</p>".into()
    };
    page(&format!(
        "{state}<form method=post><p>Bot token from <b>@BotFather</b> (<code>/mybots</code> → your bot → <b>API Token</b>), \
         looks like <code>123456789:AAH…</code></p><input name=token autocomplete=off style=\"width:100%;font:inherit;padding:.4em\" \
         placeholder=\"123456789:AAH...\"><p><button style=\"font:inherit;padding:.4em 1em\">Save and check</button></p></form>"
    ))
}

/// POST /telegram/setup: checks the token with Telegram (getMe) and saves it encrypted. Only from this page:
/// another website could otherwise post here from your browser and swap in its own bot.
pub async fn setup_save(State(s): State<AppState>, headers: axum::http::HeaderMap, axum::Form(f): axum::Form<TokenForm>) -> axum::response::Html<String> {
    let origin = headers.get("origin").and_then(|o| o.to_str().ok()).unwrap_or("");
    if !(origin.is_empty() || origin.starts_with("http://127.0.0.1:") || origin.starts_with("http://localhost:")) {
        return page("<p>⚠️ Refused: this form only works from Relie's own page.</p>");
    }
    match connections::telegram_set_token(&s, &f.token).await {
        Ok(v) => page(&format!(
            "<p>✅ Telegram knows this token: <b>{}</b>. Relie connects within 30 seconds; <a href=setup>reload</a> to see the pairing code.</p>",
            esc(v["bot"].as_str().unwrap_or(""))
        )),
        Err(e) => page(&format!("<p>⚠️ {}</p><p><a href=setup>Try again</a></p>", esc(&e.to_string()))),
    }
}

#[derive(serde::Deserialize)]
pub struct TokenForm {
    token: String,
}
