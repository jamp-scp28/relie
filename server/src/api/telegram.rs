//! Telegram bot: send Relie a file, a text or a voice note from your phone.
//! - Long polling (Relie asks Telegram for new messages): no public URL, port-forward or tunnel.
//! - Paired to one chat: until you send "/pair <code>" (the code is on the /telegram/setup page and in the server log),
//!   and after that from any other chat, messages are ignored.
//! - Files are saved to downloads/telegram/ and an agent files them; texts become tasks; voice notes are
//!   transcribed and become tasks. The agent's answer is sent back. Reply to one of the bot's answers to continue
//!   that same agent. Work clock (/in /out /pause /clock) and study cards (/study) have buttons.
use crate::app::{clock, sessions, settings, study, surfaces, AppState, Error};
use crate::domain::{
    a2ui_telegram::{self, TelegramAction, TelegramButton},
    markdown,
    paths::safe_name,
};
use crate::infra::{db, telegram_bot::*};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::Duration,
};

static A2UI_SEQ: AtomicU64 = AtomicU64::new(1);
static A2UI_BUTTONS: Mutex<Option<HashMap<String, TelegramAction>>> = Mutex::new(None);
/// surface_id -> (telegram message_id, surface rev)
static A2UI_SENT: Mutex<Option<HashMap<String, (i64, u64)>>> = Mutex::new(None);
/// Sessions started or continued from Telegram, so their A2UI surfaces are mirrored to Telegram.
static TELEGRAM_SESSIONS: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn register_a2ui_markup(keyboard: &[Vec<TelegramButton>]) -> Option<Value> {
    if keyboard.is_empty() {
        return None;
    }
    let mut map = A2UI_BUTTONS.lock().unwrap();
    let store = map.get_or_insert_with(HashMap::new);
    if store.len() > 1000 {
        store.clear();
    }
    let rows: Vec<Vec<Value>> = keyboard
        .iter()
        .map(|row| {
            row.iter()
                .map(|btn| {
                    let key = format!("a2ui:{}", A2UI_SEQ.fetch_add(1, Ordering::Relaxed));
                    store.insert(key.clone(), btn.action.clone());
                    json!({ "text": btn.text, "callback_data": key })
                })
                .collect()
        })
        .collect();
    Some(json!({ "inline_keyboard": rows }))
}

/// Serializes an A2UI surface into Telegram HTML + inline keyboard and sends or updates it in `chat`.
pub async fn send_surface(bot: &Bot, chat: i64, surface_id: &str) {
    let Some((comps, data, rev)) = surfaces::snapshot(surface_id) else { return };
    let rendered = a2ui_telegram::serialize(surface_id, &comps, &data);
    if rendered.markdown.is_empty() && rendered.keyboard.is_empty() {
        return;
    }
    let prev = A2UI_SENT.lock().unwrap().as_ref().and_then(|m| m.get(surface_id).copied());
    if let Some((_, last_rev)) = prev {
        if last_rev == rev {
            return;
        }
    }
    let md = if rendered.markdown.is_empty() { "Select an option:".to_string() } else { rendered.markdown };
    let markup = register_a2ui_markup(&rendered.keyboard);

    if let Some((msg_id, _)) = prev {
        let mut edit = json!({
            "chat_id": chat,
            "message_id": msg_id,
            "text": markdown::to_telegram_html(&md),
            "parse_mode": "HTML",
            "link_preview_options": { "is_disabled": true },
        });
        if let Some(m) = &markup {
            edit["reply_markup"] = m.clone();
        }
        if bot.call("editMessageText", edit).await.is_ok() {
            A2UI_SENT.lock().unwrap().get_or_insert_with(HashMap::new).insert(surface_id.to_string(), (msg_id, rev));
            return;
        }
    }
    if let Some(msg_id) = bot.say_markdown_markup(chat, &md, markup).await {
        A2UI_SENT.lock().unwrap().get_or_insert_with(HashMap::new).insert(surface_id.to_string(), (msg_id, rev));
    }
}

fn resolve_choice_selection(data: &Value, path: Option<&str>, value: &str, multiple: bool) -> Vec<String> {
    let mut current: Vec<String> = path
        .and_then(|p| p.strip_prefix('/'))
        .and_then(|rest| {
            let mut cur = data;
            if !rest.is_empty() {
                for raw in rest.split('/') {
                    let key = raw.replace("~1", "/").replace("~0", "~");
                    cur = cur.get(&key)?;
                }
            }
            cur.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        })
        .unwrap_or_default();

    if multiple {
        if let Some(pos) = current.iter().position(|x| x == value) {
            current.remove(pos);
        } else {
            current.push(value.to_string());
        }
        current
    } else {
        vec![value.to_string()]
    }
}

/// Runs a work clock action and answers in the chat; after starting a pause, offers "I'm back".
async fn clock_reply(s: &AppState, bot: &Bot, chat: i64, action: &str, note: &str, minutes: Option<i64>) {
    let r = if action == "status" { Ok(clock::get(s)) } else { clock::apply(s, action, note, minutes) };
    let (text, back) = match r {
        Ok(st) if action == "out" => (format!("👋 Clocked out · {}", clock::describe(&st).trim_start_matches("Not clocked in · ")), false),
        Ok(st) if action == "pause" => (format!("🚶 Pause started: step away for a couple of minutes. When you're back, a few cards.
{}", clock::describe(&st)), true),
        Ok(st) => (clock::describe(&st), false),
        Err(e) => (format!("⚠️ {e}"), false),
    };
    let markup = if back {
        json!({ "inline_keyboard": [[{ "text": "I'm back → study", "callback_data": "study:start" }, { "text": "Back to work", "callback_data": "clock:back" }]] })
    } else {
        json!(null)
    };
    let _ = bot.call("sendMessage", json!({ "chat_id": chat, "text": text, "reply_markup": markup })).await;
}

/// Runs a study action and sends the next card (or the session summary) with its buttons.
async fn study_reply(s: &AppState, bot: &Bot, chat: i64, action: &str, body: Value) {
    let v = match study::act(s, action, &body, "telegram") {
        Ok(v) => v,
        Err(e) => {
            bot.say(chat, &format!("📚 {e}")).await;
            return;
        }
    };
    let fb = match &v["feedback"] {
        f if f["correct"] == true => "✅ Correct

".to_string(),
        f if f["correct"].is_null() && f.is_object() => format!("✍️ You wrote: {}

", f["typed"].as_str().unwrap_or("")),
        f if f.is_object() => format!("❌ You wrote \"{}\"; it's: {}

", f["typed"].as_str().unwrap_or(""), f["answer"].as_str().unwrap_or("")),
        _ => String::new(),
    };
    let b = |t: &str, d: &str| json!({ "text": t, "callback_data": d });
    let (text, rows) = if v["active"] != true {
        let back = if clock::get(s)["status"] == "work" { "
💪 Back to work." } else { "" };
        let again = v["again"].as_i64().unwrap_or(0);
        let again = if again > 0 { format!(", {again} to see again soon") } else { String::new() };
        (format!("{fb}📚 {} done: {} cards{again}.{back}", v["subject"].as_str().unwrap_or(""), v["done"]), json!([]))
    } else {
        let card = &v["card"];
        let (done, left) = (v["done"].as_i64().unwrap_or(0), v["left"].as_i64().unwrap_or(0));
        let mut text = format!("{fb}📚 {} · card {}/{}{}

{}", v["subject"].as_str().unwrap_or(""), done + 1, done + left, if card["fresh"] == true { " · 🆕" } else { "" }, card["prompt"].as_str().unwrap_or(""));
        if v["revealed"] == true {
            text += &format!("

→ {}", card["answer"].as_str().unwrap_or(""));
            if let Some(n) = card["note"].as_str() {
                text += &format!("
💡 {n}");
            }
            (text, json!([[b("Again", "study:grade:1"), b("Hard", "study:grade:2"), b("Good", "study:grade:3"), b("Easy", "study:grade:4")]]))
        } else {
            if card["kind"] == "cloze" {
                text += "

(type the missing words, or show the answer)";
            }
            (text, json!([[b("Show answer", "study:reveal"), b("End", "study:stop")]]))
        }
    };
    let markup = if rows.as_array().is_some_and(|r| !r.is_empty()) { json!({ "inline_keyboard": rows }) } else { json!(null) };
    let _ = bot.call("sendMessage", json!({ "chat_id": chat, "text": text, "reply_markup": markup })).await;
}

/// Resolves what the user typed ("hydrogen", "argon-low", a full id, "default" -> "") against the model list
/// for `engine` (app::models); an unknown name is passed through as typed, so any id the CLI knows still works.
fn resolve_model(s: &AppState, engine: &str, raw: &str) -> String {
    crate::domain::models::resolve(&crate::app::models::for_engine(s, engine), raw).unwrap_or_else(|| raw.trim().to_string())
}

/// Applies an engine and/or model change to `workspace/settings.json` (syncing Desktop via SSE) and resets
/// the active Telegram conversation if the engine changed.
fn apply_agent_setting(s: &AppState, new_engine: Option<&str>, new_model: Option<&str>) -> Result<Option<String>, String> {
    let old_engine = s.settings.read().unwrap().engine.clone();
    let target_engine = new_engine.unwrap_or(&old_engine);
    let mut patch = serde_json::Map::new();
    if let Some(eng) = new_engine {
        patch.insert("engine".into(), json!(eng));
    }
    if let Some(raw_m) = new_model {
        let resolved = resolve_model(s, target_engine, raw_m);
        let key = if target_engine == "agy" { "agyModel" } else { "claudeModel" };
        patch.insert(key.into(), json!(resolved));
    }
    settings::update(s, &Value::Object(patch)).map_err(|e| e.to_string())?;
    if new_engine.is_some_and(|eng| eng != old_engine) {
        let _ = std::fs::remove_file(current_file(&s.ws));
        return Ok(Some(format!("Switched engine to {target_engine} (new conversation started; synced with Desktop).")));
    }
    Ok(Some("Updated agent configuration (synced with Desktop).".into()))
}

/// Builds the status text and inline keyboard for `/engine` and `/model`.
fn agent_config_view(s: &AppState, note: Option<&str>) -> (String, Value) {
    let st = s.settings.read().unwrap().clone();
    let cur_model = st.model_for(&st.engine).unwrap_or("");
    let mut presets = vec![crate::domain::models::Model { id: String::new(), label: "Default (CLI)".into() }];
    presets.extend(crate::app::models::for_engine(s, &st.engine));
    let model_label = presets.iter().find(|m| m.id == cur_model).map_or(cur_model, |m| m.label.as_str());

    let header = note.map(|n| format!("✅ {n}\n\n")).unwrap_or_default();
    let text = format!(
        "{header}🤖 Agent Config (synced with Desktop)\n• Engine: {}\n• Model: {}{}\n\nTap below to switch, or send `/engine <claude|agy>` or `/model <name>`:",
        st.engine,
        model_label,
        if !cur_model.is_empty() && model_label != cur_model { format!(" ({cur_model})") } else { String::new() }
    );

    let b = |t: String, d: String| json!({ "text": t, "callback_data": d });
    let mut rows: Vec<Vec<Value>> = vec![vec![
        b(format!("{}Engine: claude", if st.engine == "claude" { "✓ " } else { "" }), "agent:engine:claude".into()),
        b(format!("{}Engine: agy", if st.engine == "agy" { "✓ " } else { "" }), "agent:engine:agy".into()),
    ]];
    for chunk in presets.chunks(2) {
        let row: Vec<Value> = chunk
            .iter()
            .map(|m| {
                let mark = if m.id == cur_model { "✓ " } else { "" };
                let cb_id = if m.id.is_empty() { "default" } else { m.id.as_str() };
                b(format!("{mark}{}", m.label), format!("agent:model:{cb_id}"))
            })
            .collect();
        rows.push(row);
    }
    (text, json!({ "inline_keyboard": rows }))
}

async fn send_agent_config(s: &AppState, bot: &Bot, chat: i64, note: Option<&str>, edit_msg: Option<i64>) {
    let (text, markup) = agent_config_view(s, note);
    if let Some(msg_id) = edit_msg {
        if bot.call("editMessageText", json!({ "chat_id": chat, "message_id": msg_id, "text": text, "reply_markup": markup })).await.is_ok() {
            return;
        }
    }
    let _ = bot.call("sendMessage", json!({ "chat_id": chat, "text": text, "reply_markup": markup })).await;
}

/// A button press ("clock:<action>", "study:...", "agent:...").
async fn on_button(s: &AppState, bot: &Bot, chat: i64, q: &Value) {
    let _ = bot.call("answerCallbackQuery", json!({ "callback_query_id": q["id"] })).await;
    let msg_id = q["message"]["message_id"].as_i64();
    let data = q["data"].as_str().unwrap_or("");
    if let Some(action) = data.strip_prefix("a2ui:").and_then(|_| A2UI_BUTTONS.lock().unwrap().as_ref()?.get(data).cloned()) {
        match action {
            TelegramAction::Event { surface_id, source_component_id, name, context } => {
                let msg = json!({
                    "version": "v0.9",
                    "action": { "name": name, "surfaceId": surface_id, "sourceComponentId": source_component_id, "context": context }
                });
                if let Err(e) = surfaces::action(s, &surface_id, &msg) {
                    let _ = bot.say(chat, &format!("⚠️ {e}")).await;
                } else if let Some(msg) = msg_id {
                    let _ = bot.call("editMessageReplyMarkup", json!({ "chat_id": chat, "message_id": msg })).await;
                }
            }
            TelegramAction::Choice { surface_id, source_component_id, value, binding_path, multiple } => {
                let selected = surfaces::snapshot(&surface_id)
                    .map(|(_, data, _)| resolve_choice_selection(&data, binding_path.as_deref(), &value, multiple))
                    .unwrap_or_else(|| vec![value.clone()]);
                if let Some(path) = &binding_path {
                    let _ = surfaces::apply(s, None, &[json!({
                        "version": "v0.9",
                        "updateDataModel": { "surfaceId": surface_id, "path": path, "value": selected }
                    })]);
                }
                let msg = json!({
                    "version": "v0.9",
                    "action": {
                        "name": "choice",
                        "surfaceId": surface_id,
                        "sourceComponentId": source_component_id,
                        "context": { "value": value, "selected": selected }
                    }
                });
                let _ = surfaces::action(s, &surface_id, &msg);
                send_surface(bot, chat, &surface_id).await;
            }
        }
        return;
    }
    if let Some(eng) = data.strip_prefix("agent:engine:") {
        match apply_agent_setting(s, Some(eng), None) {
            Ok(note) => send_agent_config(s, bot, chat, note.as_deref(), msg_id).await,
            Err(e) => {
                let _ = bot.say(chat, &format!("⚠️ {e}")).await;
            }
        }
        return;
    } else if let Some(mdl) = data.strip_prefix("agent:model:") {
        match apply_agent_setting(s, None, Some(mdl)) {
            Ok(note) => send_agent_config(s, bot, chat, note.as_deref(), msg_id).await,
            Err(e) => {
                let _ = bot.say(chat, &format!("⚠️ {e}")).await;
            }
        }
        return;
    }
    if let Some(msg) = msg_id {
        let _ = bot.call("editMessageReplyMarkup", json!({ "chat_id": chat, "message_id": msg })).await;
    }
    if let Some(action) = data.strip_prefix("clock:") {
        clock_reply(s, bot, chat, action, "", None).await;
    } else if let Some(g) = data.strip_prefix("study:grade:") {
        study_reply(s, bot, chat, "grade", json!({ "grade": g.parse::<i64>().unwrap_or(0) })).await;
    } else if let Some(action) = data.strip_prefix("study:") {
        study_reply(s, bot, chat, action, json!({})).await;
    }
}

/// /in [minutes] [note], /out, /pause, /clock → (action, note, minutes). None when it isn't a clock command.
fn clock_command(text: &str) -> Option<(&'static str, &str, Option<i64>)> {
    let (cmd, rest) = text.split_once(' ').unwrap_or((text, ""));
    let rest = rest.trim();
    Some(match cmd {
        "/in" => match rest.split_once(' ').unwrap_or((rest, "")) {
            (m, note) if m.parse::<i64>().is_ok() => ("in", note.trim(), m.parse().ok()),
            _ => ("in", rest, None),
        },
        "/out" => ("out", "", None),
        "/pause" => ("pause", "", None),
        "/clock" => ("status", "", None),
        _ => return None,
    })
}

/// Runs `prompt` as a new agent, or as a follow-up in `session`, and sends the answer back to the chat.
async fn run(s: AppState, bot: &Bot, chat: i64, prompt: String, session: Option<String>) {
    let create = |prompt: String| {
        let s = s.clone();
        async move {
            sessions::create(&s, prompt, None, None).await.map(|v| v["session"]["id"].as_str().unwrap_or_default().to_string())
        }
    };

    let started = match session {
        Some(id) => match sessions::send(&s, &id, prompt.clone(), None, None).await {
            Ok(_) => Ok(id),
            // the conversation was deleted in the Office: start a new one
            Err(Error::NotFound(_)) => create(prompt).await,
            Err(e) => Err(e),
        },
        None => create(prompt).await,
    };
    let id = match started {
        Ok(id) => id,
        Err(Error::Conflict(_)) => {
            bot.say(chat, "⏳ Still working on your last message. Wait for the answer, /stop it, or /new to start a separate conversation.").await;
            return;
        }
        Err(e) => {
            bot.say(chat, &format!("⚠️ {e}")).await;
            return;
        }
    };
    let _ = std::fs::write(current_file(&s.ws), &id); // where the next message goes
    TELEGRAM_SESSIONS.lock().unwrap().get_or_insert_with(HashSet::new).insert(id.clone());
    // The agent's status leaves "running" when it's done (idle) or failed (error).
    let mut session = None;
    for _ in 0..(30 * 60 / 3) {
        tokio::time::sleep(Duration::from_secs(3)).await;
        session = db::get_session(&s.db.lock().unwrap(), &id).ok().flatten();
        if session.as_ref().is_some_and(|v| v["status"] != "running") {
            break;
        }
    }
    let answer = match &session {
        Some(v) if v["status"] == "running" => "⏳ Still working after 30 minutes; the answer will be in Relie's Office.".to_string(),
        Some(v) if v["status"] == "error" => format!("⚠️ {}", v["last"].as_str().unwrap_or("The agent hit an error.")),
        Some(v) => v["last"].as_str().unwrap_or("Done.").to_string(),
        None => "⚠️ Lost track of the agent.".to_string(),
    };
    if let Some(msg) = bot.say_markdown(chat, &answer).await {
        THREADS.lock().unwrap().get_or_insert_with(HashMap::new).insert(msg, id);
    }
}

/// One incoming message from the paired chat.
async fn handle(s: AppState, bot: &Bot, chat: i64, m: &Value) {
    let mut caption = m["caption"].as_str().or(m["text"].as_str()).unwrap_or("").trim().to_string();
    // Replying to one of the bot's answers picks that conversation; otherwise the current one (if its engine matches
    // the active engine setting), until /new or an engine switch.
    let replied = m["reply_to_message"]["message_id"].as_i64().and_then(|r| THREADS.lock().unwrap().as_ref()?.get(&r).cloned());
    let mut follow = replied.or_else(|| {
        let cur = current(&s.ws)?;
        let want_engine = s.settings.read().unwrap().engine.clone();
        let cur_engine = db::get_session(&s.db.lock().unwrap(), &cur).ok().flatten().and_then(|v| v["engine"].as_str().map(String::from));
        if cur_engine.as_deref() == Some(want_engine.as_str()) {
            Some(cur)
        } else {
            let _ = std::fs::remove_file(current_file(&s.ws));
            None
        }
    });

    // "/new" alone just resets; "/new <task>" (or a file captioned "/new ...") starts fresh with it
    if caption == "/new" || caption.starts_with("/new ") {
        let _ = std::fs::remove_file(current_file(&s.ws));
        follow = None;
        caption = caption["/new".len()..].trim().to_string();
        if caption.is_empty() && !m["document"].is_object() && !m["photo"].is_array() {
            bot.say(chat, "🆕 New conversation. Your next message starts it.").await;
            return;
        }
    }
    if caption == "/stop" {
        match &follow {
            Some(id) => {
                sessions::stop(&s, id);
                bot.say(chat, "⏹ Stopped. Send another message to carry on, or /new.").await;
            }
            None => {
                bot.say(chat, "Nothing is running.").await;
            }
        }
        return;
    }
    if caption == "/engine" || caption.starts_with("/engine ") {
        let arg = caption["/engine".len()..].trim();
        if arg.is_empty() {
            send_agent_config(&s, bot, chat, None, None).await;
        } else {
            let (eng, mdl) = arg.split_once(' ').map(|(e, m)| (e.trim(), Some(m.trim()))).unwrap_or((arg, None));
            match apply_agent_setting(&s, Some(eng), mdl) {
                Ok(note) => send_agent_config(&s, bot, chat, note.as_deref(), None).await,
                Err(e) => {
                    bot.say(chat, &format!("⚠️ {e}")).await;
                }
            }
        }
        return;
    }
    if caption == "/model" || caption.starts_with("/model ") {
        let arg = caption["/model".len()..].trim();
        if arg.is_empty() {
            send_agent_config(&s, bot, chat, None, None).await;
        } else if arg.eq_ignore_ascii_case("refresh") {
            // Re-reads `agy models` now (it also refreshes on its own at startup and every 6 h).
            let note = match crate::app::models::refresh_agy(&s).await {
                Ok(_) => "Refreshed the agy model list from `agy models`.".to_string(),
                Err(e) => format!("Couldn't refresh the agy model list: {e}"),
            };
            send_agent_config(&s, bot, chat, Some(&note), None).await;
        } else {
            // Also allow "/model claude opus" or "/model agy argon"
            let (eng, mdl) = match arg.split_once(' ') {
                Some((e, m)) if matches!(e, "claude" | "agy") => (Some(e), Some(m.trim())),
                _ => (None, Some(arg)),
            };
            match apply_agent_setting(&s, eng, mdl) {
                Ok(note) => send_agent_config(&s, bot, chat, note.as_deref(), None).await,
                Err(e) => {
                    bot.say(chat, &format!("⚠️ {e}")).await;
                }
            }
        }
        return;
    }

    // a document, or the largest size of a photo
    let file = if m["document"].is_object() {
        Some((&m["document"], m["document"]["file_name"].as_str().unwrap_or("file").to_string()))
    } else {
        m["photo"].as_array().and_then(|p| p.last()).map(|p| (p, format!("photo-{}.jpg", chrono::Local::now().format("%Y%m%d-%H%M%S"))))
    };
    if let Some((f, name)) = file {
        if f["file_size"].as_u64().unwrap_or(0) > MAX_FILE {
            bot.say(chat, "⚠️ Telegram only lets bots download files up to 20 MB.").await;
            return;
        }
        let dir = s.ws.join("downloads").join("telegram");
        let path = safe_name(&dir, &name);
        let saved = match bot.download(f["file_id"].as_str().unwrap_or_default()).await {
            Ok(bytes) => std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, bytes)).map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        if let Err(e) = saved {
            bot.say(chat, &format!("⚠️ Couldn't download it: {e}")).await;
            return;
        }
        let rel = format!("downloads/telegram/{}", path.file_name().unwrap().to_string_lossy());
        let is_pdf = rel.to_ascii_lowercase().ends_with(".pdf");
        let what = match (caption.is_empty(), is_pdf) {
            (false, _) => format!("Do this with it: {caption}"),
            (true, true) => "File it into the library following skills/pdf-organize, and say where it went.".into(),
            (true, false) => "Put it in a sensible folder under library/ by what it is, and say where it went.".into(),
        };
        bot.say(chat, &format!("📥 Saved {rel}. Working on it…")).await;
        return run(s, bot, chat, format!("A file arrived from Telegram: \"{rel}\" (in the workspace).\n{what}"), follow).await;
    }

    if m["voice"].is_object() || m["audio"].is_object() {
        let id = m["voice"]["file_id"].as_str().or(m["audio"]["file_id"].as_str()).unwrap_or_default();
        let text = match bot.download(id).await {
            Ok(bytes) => match decode_voice_samples(bytes).await {
                Ok(samples) => crate::app::voice::transcribe_samples(&s, samples, None, None)
                    .await
                    .map(|v| v["text"].as_str().unwrap_or_default().to_string())
                    .map_err(|e| e.to_string()),
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        };
        match text {
            Ok(t) if !t.trim().is_empty() => {
                bot.say(chat, &format!("🎤 \"{t}\"\nWorking on it…")).await;
                run(s, bot, chat, t, follow).await;
            }
            Ok(_) => {
                bot.say(chat, "🎤 I didn't hear any speech.").await;
            }
            Err(e) => {
                bot.say(chat, &format!("⚠️ Couldn't transcribe it: {e}")).await;
            }
        }
        return;
    }

    if let Some((action, note, minutes)) = clock_command(&caption) {
        return clock_reply(&s, bot, chat, action, note, minutes).await;
    }
    if caption == "/study" || caption.starts_with("/study ") {
        return study_reply(&s, bot, chat, "start", json!({ "subject": caption["/study".len()..].trim() })).await;
    }
    // while a card waits on Telegram, a plain text is your answer to it
    if !caption.is_empty() && !caption.starts_with('/') && m["text"].is_string() && study::awaiting_typed_answer() {
        return study_reply(&s, bot, chat, "answer", json!({ "text": caption })).await;
    }

    match caption.as_str() {
        "" => {}
        "/start" | "/help" => {
            bot.say(
                chat,
                "Send me a PDF or any file and I'll file it in your Library. Send text or a voice note and an agent works on it \
                 (@drive, @gmail... work).\n\nEverything continues the same conversation, so the agent remembers what you said. \
                 /new starts a fresh one (or \"/new <task>\"), /stop stops the agent, /model or /engine switches between claude and agy \
                 (synced with your Desktop app), and replying to an older answer goes back to that conversation.",
            )
            .await;
        }
        _ => {
            bot.say(chat, "Working on it…").await;
            run(s, bot, chat, caption, follow).await;
        }
    }
}

/// Starts the bot if workspace/secrets/telegram.token(.dpapi) exists. Checks again every minute until it does.
pub fn start(s: AppState) {
    tokio::spawn(async move {
        // Until Telegram accepts the token: re-read it every 30 s, so fixing secrets/telegram.token needs no restart.
        let bot = loop {
            if let Some(tok) = token(&s.ws) {
                let bot = Bot {
                    http: reqwest::Client::builder().timeout(Duration::from_secs(70)).build().unwrap(),
                    base: format!("https://api.telegram.org/bot{tok}"),
                    files: format!("https://api.telegram.org/file/bot{tok}"),
                };
                match bot.call("getMe", json!({})).await {
                    Ok(me) => {
                        let mut h = HEALTH.lock().unwrap();
                        h.0 = me["username"].as_str().unwrap_or_default().to_string();
                        h.1.clear();
                        break std::sync::Arc::new(bot);
                    }
                    // "Not Found" / "Unauthorized" = Telegram doesn't know this token
                    Err(e) => HEALTH.lock().unwrap().1 = format!("Telegram rejected the token ({e}); fix secrets/telegram.token"),
                }
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        };
        if paired_chat(&s.ws).is_none() {
            // Kept in secrets/ until pairing, so restarting Relie doesn't change the code you were about to send.
            let saved = secrets(&s.ws).join("telegram.paircode");
            let code = std::fs::read_to_string(&saved).map(|c| c.trim().to_string()).ok().filter(|c| c.len() == 6).unwrap_or_else(|| {
                let mut b = [0u8; 4];
                ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).expect("system RNG");
                let c = format!("{:06}", u32::from_le_bytes(b) % 1_000_000);
                let _ = std::fs::write(&saved, &c);
                c
            });
            println!("[relie] Telegram: send \"/pair {code}\" to your bot to connect it");
            *CODE.lock().unwrap() = code;
        }
        let _ = BOT.set(bot.clone());
        {
            let (s, bot) = (s.clone(), bot.clone());
            let mut rx = s.events.subscribe();
            tokio::spawn(async move {
                while let Ok(line) = rx.recv().await {
                    let Ok(ev) = serde_json::from_str::<Value>(&line) else { continue };
                    if ev["type"].as_str() != Some("a2ui") {
                        continue;
                    }
                    let Some(sess) = ev["session"].as_str() else { continue };
                    if !TELEGRAM_SESSIONS.lock().unwrap().as_ref().is_some_and(|set| set.contains(sess)) {
                        continue;
                    }
                    let Some(chat) = paired_chat(&s.ws) else { continue };
                    let msg = &ev["message"];
                    if let Some(del_id) = msg["deleteSurface"]["surfaceId"].as_str() {
                        let removed = A2UI_SENT.lock().unwrap().as_mut().and_then(|m| m.remove(del_id));
                        if let Some((msg_id, _)) = removed {
                            let _ = bot.call("editMessageReplyMarkup", json!({ "chat_id": chat, "message_id": msg_id })).await;
                        }
                        continue;
                    }
                    let sid = msg["createSurface"]["surfaceId"]
                        .as_str()
                        .or_else(|| msg["updateComponents"]["surfaceId"].as_str())
                        .or_else(|| msg["updateDataModel"]["surfaceId"].as_str());
                    if let Some(sid) = sid.map(str::to_string) {
                        let bot = bot.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            send_surface(&bot, chat, &sid).await;
                        });
                    }
                }
            });
        }
        // Telegram refuses getUpdates while a webhook is set.
        let _ = bot.call("deleteWebhook", json!({})).await;
        // the "/" menu in Telegram
        let _ = bot
            .call("setMyCommands", json!({ "commands": [
                { "command": "model", "description": "Switch engine & model (/model refresh re-reads agy's list)" },
                { "command": "engine", "description": "Switch engine: /engine [claude|agy]" },
                { "command": "new", "description": "Start a new conversation" },
                { "command": "stop", "description": "Stop the agent that's working" },
                { "command": "in", "description": "Clock in: /in [minutes] [what you're working on]" },
                { "command": "out", "description": "Clock out" },
                { "command": "pause", "description": "Take an active pause now" },
                { "command": "clock", "description": "Work clock status" },
                { "command": "study", "description": "Study a few cards now: /study [subject]" },
                { "command": "help", "description": "What I can do" },
            ]}))
            .await;
        let mut offset = 0i64;
        loop {
            let updates = bot.call("getUpdates", json!({ "offset": offset, "timeout": 50, "allowed_updates": ["message", "callback_query"] })).await;
            let updates = match updates {
                Ok(u) => {
                    let mut h = HEALTH.lock().unwrap();
                    h.1.clear();
                    h.2 = chrono::Local::now().format("%H:%M:%S").to_string();
                    u
                }
                Err(e) => {
                    let transient = e.contains("error sending request") || e.contains("timed out") || e.contains("connection closed");
                    if !transient {
                        eprintln!("[relie] Telegram: {e}");
                    }
                    HEALTH.lock().unwrap().1 = e;
                    tokio::time::sleep(Duration::from_secs(if transient { 5 } else { 10 })).await;
                    continue;
                }
            };
            for u in updates.as_array().into_iter().flatten() {
                offset = offset.max(u["update_id"].as_i64().unwrap_or(0) + 1);
                let q = &u["callback_query"];
                if let Some(chat) = q["message"]["chat"]["id"].as_i64() {
                    if paired_chat(&s.ws) == Some(chat) {
                        let (s, bot, q) = (s.clone(), bot.clone(), q.clone());
                        tokio::spawn(async move { on_button(&s, &bot, chat, &q).await });
                    }
                    continue;
                }
                let m = &u["message"];
                let Some(chat) = m["chat"]["id"].as_i64() else { continue };
                match paired_chat(&s.ws) {
                    Some(p) if p == chat => {
                        let (s, bot, m) = (s.clone(), bot.clone(), m.clone());
                        tokio::spawn(async move { handle(s, &bot, chat, &m).await });
                    }
                    Some(_) => {} // someone else's chat: ignored
                    None => {
                        let code = CODE.lock().unwrap().clone();
                        if m["text"].as_str().map(str::trim) == Some(format!("/pair {code}").as_str()) && !code.is_empty() {
                            let _ = std::fs::write(secrets(&s.ws).join("telegram.chat"), chat.to_string());
                            let _ = std::fs::remove_file(secrets(&s.ws).join("telegram.paircode")); // used up
                            CODE.lock().unwrap().clear();
                            bot.say(chat, "✅ Paired with Relie. Send me a PDF, a text or a voice note.").await;
                        } else {
                            // only while nobody is paired; once paired, other chats get silence
                            bot.say(chat, &format!("Not paired yet. Send /pair followed by the 6-digit code shown at 127.0.0.1:{}/telegram/setup", s.port)).await;
                        }
                    }
                }
            }
        }
    });
}
