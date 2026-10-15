//! Telegram setup pages: paste the BotFather token, see the pairing code.
use crate::app::AppState;
use crate::infra::telegram_bot::{paired_chat, secrets, token, token_problem, Bot, CODE, HEALTH};
use crate::infra::dpapi;
use axum::{extract::State, Json};
use serde_json::{json, Value};

pub async fn status(State(s): State<AppState>) -> Json<Value> {
    let paired = paired_chat(&s.ws).is_some();
    let code = if paired { None } else { Some(CODE.lock().unwrap().clone()).filter(|c| !c.is_empty()) };
    let (bot, error, polled) = HEALTH.lock().unwrap().clone();
    let tok = token(&s.ws);
    Json(json!({
        "configured": tok.is_some(), "paired": paired, "pairCode": code,
        "tokenProblem": tok.as_deref().and_then(token_problem),
        "bot": (!bot.is_empty()).then(|| format!("@{bot}")), "lastError": (!error.is_empty()).then_some(error),
        "lastPoll": (!polled.is_empty()).then_some(polled),
    }))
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
    let tok = f.token.trim();
    if let Some(problem) = token_problem(tok) {
        return page(&format!("<p>⚠️ That doesn't look like a bot token: {}.</p><p><a href=setup>Try again</a></p>", esc(&problem)));
    }
    let probe = Bot { http: reqwest::Client::new(), base: format!("https://api.telegram.org/bot{tok}"), files: String::new() };
    match probe.call("getMe", json!({})).await {
        Ok(me) => {
            let saved = std::fs::create_dir_all(secrets(&s.ws))
                .and_then(|_| dpapi::protect(tok.as_bytes()))
                .and_then(|enc| std::fs::write(secrets(&s.ws).join("telegram.token.dpapi"), enc));
            if let Err(e) = saved {
                return page(&format!("<p>⚠️ Couldn't save it: {}</p>", esc(&e.to_string())));
            }
            let name = me["username"].as_str().unwrap_or("your bot");
            page(&format!("<p>✅ Telegram knows this token: <b>@{}</b>. Relie connects within 30 seconds; <a href=setup>reload</a> to see the pairing code.</p>", esc(name)))
        }
        Err(e) => page(&format!("<p>⚠️ Telegram rejected it ({}). Copy the token again from @BotFather.</p><p><a href=setup>Try again</a></p>", esc(&e))),
    }
}

#[derive(serde::Deserialize)]
pub struct TokenForm {
    token: String,
}
