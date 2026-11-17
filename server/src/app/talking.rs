//! Talking agent process: watches Relie's event stream (sessions, approvals, clock, reminders) and provides
//! an interactive voice/text assistant backed by a cheap online model (AGY Flash/Hydrogen or Claude Haiku).
use super::{approvals, clock, emit, goals, sessions, AppState, Error, Result};
use crate::infra::{db, voice as infra_voice};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, OnceLock,
    },
};

static SPEAK_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SpokenEntry {
    pub id: String,
    pub at: String,
    pub source: String,
    pub text: String,
    pub priority: String,
    pub engine: String,
    pub model: String,
    pub cost_usd: f64,
    pub action_taken: Option<String>,
    pub session_id: Option<String>,
}

#[derive(Default)]
struct TalkingState {
    calls: u64,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    estimated_cost_usd: f64,
    history: VecDeque<SpokenEntry>,
}

static STATE: OnceLock<Mutex<TalkingState>> = OnceLock::new();

fn state() -> &'static Mutex<TalkingState> {
    STATE.get_or_init(|| Mutex::new(TalkingState::default()))
}

/// Estimates USD cost when the CLI doesn't report `total_cost_usd` directly (AGY Flash / Hydrogen).
/// Rates are conservative blended estimates (~$0.15/1M input, ~$0.0375/1M cached, ~$0.60/1M output).
fn estimate_cost(reply: &infra_voice::CliReply) -> f64 {
    if let Some(c) = reply.cost_usd {
        return c;
    }
    let uncached = reply.input_tokens.saturating_sub(reply.cache_read_tokens) as f64;
    let cached = reply.cache_read_tokens as f64;
    let out = reply.output_tokens as f64;
    (uncached * 0.15 + cached * 0.0375 + out * 0.60) / 1_000_000.0
}

fn record_usage(entry: SpokenEntry, reply: Option<&infra_voice::CliReply>) {
    let mut g = state().lock().unwrap();
    if let Some(r) = reply {
        g.calls += 1;
        g.input_tokens += r.input_tokens;
        g.output_tokens += r.output_tokens;
        g.cache_read_tokens += r.cache_read_tokens;
        g.estimated_cost_usd += entry.cost_usd;
    }
    g.history.push_back(entry);
    while g.history.len() > 40 {
        g.history.pop_front();
    }
}

/// Auto-picks a fast Talking Agent `(engine, model)` matching the configured TTS chain / API keys,
/// falling back to the user's main engine (`claude` -> `haiku`, `agy` -> `gemini-3.8-flash-low`).
pub fn resolve_talking_engine_and_model(s: &AppState, st: &crate::domain::settings::Settings) -> (String, String) {
    // 1. Match TTS chain ordering for any API-backed LLM provider (e.g. gemini, openai).
    for p in st.effective_tts_chain() {
        match p.as_str() {
            "gemini" if infra_voice::resolve_api_key(&s.ws, "gemini").is_some() => {
                return ("gemini".into(), "gemini-3.8-flash".into());
            }
            "openai" if infra_voice::resolve_api_key(&s.ws, "openai").is_some() => {
                return ("openai".into(), "gpt-4o-mini".into());
            }
            _ => {}
        }
    }
    // 2. Match explicit STT direct API provider if configured, else fastest configured API key.
    if matches!(st.stt_provider.as_str(), "groq" | "gemini" | "openai")
        && infra_voice::resolve_api_key(&s.ws, &st.stt_provider).is_some()
    {
        return match st.stt_provider.as_str() {
            "groq" => ("groq".into(), "llama-3.1-8b-instant".into()),
            "gemini" => ("gemini".into(), "gemini-3.8-flash".into()),
            _ => ("openai".into(), "gpt-4o-mini".into()),
        };
    }
    for (p, m) in [
        ("groq", "llama-3.1-8b-instant"),
        ("gemini", "gemini-3.8-flash"),
        ("openai", "gpt-4o-mini"),
    ] {
        if infra_voice::resolve_api_key(&s.ws, p).is_some() {
            return (p.into(), m.into());
        }
    }
    // 3. Fallback to main engine's fast model.
    if st.engine == "claude" {
        ("claude".into(), "haiku".into())
    } else {
        ("agy".into(), "gemini-3.8-flash-low".into())
    }
}

pub fn status(s: &AppState) -> Value {
    let st = s.settings.read().unwrap().clone();
    let (engine, model) = resolve_talking_engine_and_model(s, &st);
    let g = state().lock().unwrap();
    let history: Vec<SpokenEntry> = g.history.iter().cloned().collect();
    json!({
        "enabled": st.talking_enabled,
        "engine": engine,
        "model": model,
        "sttProvider": st.stt_provider,
        "sttModel": st.effective_stt_model(),
        "ttsProvider": st.tts_provider,
        "ttsProviders": st.effective_tts_chain(),
        "ttsVoice": st.tts_voice,
        "calls": g.calls,
        "inputTokens": g.input_tokens,
        "outputTokens": g.output_tokens,
        "cacheReadTokens": g.cache_read_tokens,
        "estimatedCostUsd": g.estimated_cost_usd,
        "history": history,
    })
}

fn next_id() -> String {
    format!("spk-{}", SPEAK_SEQ.fetch_add(1, Ordering::Relaxed))
}

fn parse_json_object(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if v.is_object() {
            return Some(v);
        }
    }
    let stripped = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map(|s| s.trim_end_matches("```").trim())
        .unwrap_or(trimmed);
    if let Ok(v) = serde_json::from_str::<Value>(stripped) {
        if v.is_object() {
            return Some(v);
        }
    }
    let start = stripped.find('{')?;
    let end = stripped.rfind('}')?;
    serde_json::from_str::<Value>(&stripped[start..=end]).ok().filter(|v| v.is_object())
}

fn compact_snapshot(s: &AppState) -> String {
    let sessions_list = {
        let c = s.db.lock().unwrap();
        db::list_sessions(&c, true, None, 12).unwrap_or_default()
    };
    let open_goals: Vec<Value> = {
        let c = s.db.lock().unwrap();
        db::list_goals(&c)
            .map(|gs| {
                gs.into_iter()
                    .filter(|g| !matches!(g["status"].as_str(), Some("done" | "dropped")))
                    .collect()
            })
            .unwrap_or_default()
    };
    let approvals_list = approvals::list(s);
    let clock_desc = clock::describe(&clock::get(s));

    let mut lines = vec![format!("clock: {clock_desc}"), format!("open_goals: {}", open_goals.len())];
    for g in open_goals.iter().take(12) {
        let id = g["id"].as_i64().unwrap_or(0);
        let proj = g["project"].as_str().unwrap_or("General");
        let status = g["status"].as_str().unwrap_or("open");
        let title: String = g["title"].as_str().unwrap_or("").chars().take(60).collect();
        lines.push(format!("- #{id} [{status}] p:{proj} \"{title}\""));
    }
    if sessions_list.is_empty() {
        lines.push("open_sessions: none".into());
    } else {
        lines.push("open_sessions:".into());
        for sess in sessions_list.iter().take(10) {
            let id = sess["id"].as_str().unwrap_or("");
            let proj = sess["project"].as_str().unwrap_or("General");
            let status = sess["status"].as_str().unwrap_or("");
            let title: String = sess["title"].as_str().unwrap_or("").chars().take(60).collect();
            let last: String = sess["last"].as_str().unwrap_or("").replace('\n', " ").chars().take(100).collect();
            lines.push(format!("- {id} [{status}] p:{proj} \"{title}\" last=\"{last}\""));
        }
    }
    if let Some(arr) = approvals_list.as_array().filter(|a| !a.is_empty()) {
        lines.push("pending_approvals:".into());
        for ap in arr.iter().take(5) {
            let id = ap["id"].as_str().unwrap_or("");
            let tool = ap["tool"].as_str().unwrap_or("");
            let proj = ap["project"].as_str().unwrap_or("General");
            let sess = ap["session"].as_str().unwrap_or("");
            lines.push(format!("- {id} tool={tool} p:{proj} session={sess}"));
        }
    } else {
        lines.push("pending_approvals: none".into());
    }
    lines.join("\n")
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Action {
    CreateSession { prompt: String, project: Option<String> },
    StopSession { id: String },
    CloseSession { id: String },
    CreateGoal { title: String, project: Option<String>, done_when: Option<String> },
    FocusProject { project: String },
    AnswerApproval { id: String, allow: bool, message: Option<String> },
    Clock { action: String, note: Option<String> },
}

async fn execute_action(s: &AppState, val: &Value) -> (Option<String>, Option<Value>) {
    if val.is_null() {
        return (None, None);
    }
    let Ok(act) = serde_json::from_value::<Action>(val.clone()) else {
        return (None, None);
    };
    match act {
        Action::CreateSession { prompt, project } => {
            let p = prompt.trim();
            if p.is_empty() {
                return (None, None);
            }
            let msg = match sessions::create(s, p.to_string(), None, project).await {
                Ok(res) => format!("Started session {}", res["session"]["id"].as_str().unwrap_or("")),
                Err(e) => format!("Failed to start session: {e}"),
            };
            (Some(msg), None)
        }
        Action::StopSession { id } => {
            sessions::stop(s, id.trim());
            (Some(format!("Stopped session {}", id.trim())), None)
        }
        Action::CloseSession { id } => {
            sessions::close(s, id.trim());
            (Some(format!("Closed session {}", id.trim())), None)
        }
        Action::CreateGoal { title, project, done_when } => {
            let t = title.trim();
            if t.is_empty() {
                return (None, None);
            }
            let msg = match goals::create(s, project.as_deref(), t, done_when.as_deref().unwrap_or(""), "", None) {
                Ok(res) => format!("Created goal #{}", res["goal"]["id"].as_i64().unwrap_or(0)),
                Err(e) => format!("Failed to create goal: {e}"),
            };
            (Some(msg), None)
        }
        Action::FocusProject { project } => {
            let p = project.trim();
            if p.is_empty() {
                return (None, None);
            }
            (
                Some(format!("Focused project {p}")),
                Some(json!({ "type": "focus_project", "project": p })),
            )
        }
        Action::AnswerApproval { id, allow, message } => {
            let msg = match approvals::answer(s, id.trim(), allow, None, message) {
                Ok(_) => format!("{} approval {}", if allow { "Approved" } else { "Denied" }, id.trim()),
                Err(e) => format!("Approval error: {e}"),
            };
            (Some(msg), None)
        }
        Action::Clock { action, note } => {
            let msg = match clock::apply(s, action.trim(), note.as_deref().unwrap_or(""), None) {
                Ok(_) => format!("Clock: {}", action.trim()),
                Err(e) => format!("Clock error: {e}"),
            };
            (Some(msg), None)
        }
    }
}

const SYS_ASK: &str = "You are Relie's talking assistant. Speak concisely in 1-3 short natural sentences (no markdown, \
no bullet lists, no code blocks) in the same language the user used. You can inspect Relie's current state and optionally \
trigger ONE safe action.\n\
Reply ONLY with valid JSON: {\"reply\": \"<spoken response>\", \"action\": null | \
{\"type\":\"create_session\",\"prompt\":\"...\",\"project\":null} | \
{\"type\":\"stop_session\",\"id\":\"sess-...\"} | \
{\"type\":\"answer_approval\",\"id\":\"ap-...\",\"allow\":true,\"message\":null} | \
{\"type\":\"clock\",\"action\":\"in|out|pause|back\",\"note\":\"\"}}.\n\
Only include an action when the user clearly asks you to start work, stop a running agent, approve/deny a pending prompt, or clock in/out/pause.";

async fn run_talking_turn(
    s: &AppState,
    engine: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> std::result::Result<infra_voice::CliReply, String> {
    match engine {
        "gemini" => {
            let (key, _) = infra_voice::resolve_api_key(&s.ws, "gemini")
                .ok_or_else(|| "Gemini API key not configured for Talking Agent".to_string())?;
            infra_voice::talk_gemini(&key, model, system_prompt, user_prompt).await
        }
        "groq" => {
            let (key, _) = infra_voice::resolve_api_key(&s.ws, "groq")
                .ok_or_else(|| "Groq API key not configured for Talking Agent".to_string())?;
            infra_voice::talk_openai_compat(infra_voice::GROQ_CHAT_URL, "Groq", &key, model, system_prompt, user_prompt).await
        }
        "openai" => {
            let (key, _) = infra_voice::resolve_api_key(&s.ws, "openai")
                .ok_or_else(|| "OpenAI API key not configured for Talking Agent".to_string())?;
            infra_voice::talk_openai_compat(infra_voice::OPENAI_CHAT_URL, "OpenAI", &key, model, system_prompt, user_prompt).await
        }
        _ => infra_voice::talk_cli(engine, model, system_prompt, user_prompt, s.port).await,
    }
}

/// Interactive turn with the talking agent: inspects compact Relie state, answers concisely for TTS, and
/// executes an optional safe action.
pub async fn ask(s: &AppState, user_text: &str) -> Result<Value> {
    let prompt_text = user_text.trim();
    if prompt_text.is_empty() {
        return Err(Error::Bad("Say or type something first".into()));
    }
    let (engine, model) = {
        let st = s.settings.read().unwrap();
        resolve_talking_engine_and_model(s, &st)
    };
    let snapshot = compact_snapshot(s);
    let user_prompt = format!("Current Relie state:\n{snapshot}\n\nUser said:\n{prompt_text}");

    let cli_res = run_talking_turn(s, &engine, &model, SYS_ASK, &user_prompt)
        .await
        .map_err(Error::Upstream)?;

    let parsed = parse_json_object(&cli_res.text);
    let reply_text = parsed
        .as_ref()
        .and_then(|v| v["reply"].as_str())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| cli_res.text.trim())
        .to_string();

    let (action_taken, client_action) = if let Some(act_val) = parsed.as_ref().map(|v| &v["action"]) {
        execute_action(s, act_val).await
    } else {
        (None, None)
    };

    let cost_usd = estimate_cost(&cli_res);
    let entry = SpokenEntry {
        id: next_id(),
        at: chrono::Utc::now().to_rfc3339(),
        source: "reply".into(),
        text: reply_text.clone(),
        priority: "high".into(),
        engine: engine.clone(),
        model: model.clone(),
        cost_usd,
        action_taken: action_taken.clone(),
        session_id: None,
    };
    record_usage(entry.clone(), Some(&cli_res));
    emit(s, json!({ "type": "talking" }));

    Ok(json!({
        "id": entry.id,
        "reply": reply_text,
        "actionTaken": action_taken,
        "clientAction": client_action,
        "engine": engine,
        "model": model,
        "costUsd": cost_usd,
        "durationMs": cli_res.duration_ms,
        "inputTokens": cli_res.input_tokens,
        "outputTokens": cli_res.output_tokens,
    }))
}

pub enum StreamEvent {
    Sentence(String),
    Done(Value),
    Error(String),
}

const SYS_ASK_STREAM: &str = "You are Relie's talking assistant. Speak concisely in 1-3 short natural sentences (no markdown, \
no bullet lists, no code blocks) in the same language the user used. You can inspect Relie's current state (including open goals, \
open sessions, pending approvals, and clock) and optionally trigger ONE safe action.\n\
When your CLI exposes the `relie-backend` MCP server, you DO have Relie MCP access: its tools are list_sessions, \
focus_session, send_to_session, clock_action and duck_audio. Answer from the state below when it suffices (it is faster) \
and call those tools only when the user asks to see more or to act on a session.\n\
Output ONLY the spoken reply first as plain text.\n\
If and only if the user clearly asks you to perform an action, append a final line starting with `ACTION:` followed by valid JSON:\n\
ACTION: {\"type\":\"create_session\",\"prompt\":\"...\",\"project\":null}\n\
ACTION: {\"type\":\"stop_session\",\"id\":\"sess-...\"}\n\
ACTION: {\"type\":\"close_session\",\"id\":\"sess-...\"}\n\
ACTION: {\"type\":\"create_goal\",\"title\":\"...\",\"project\":null,\"done_when\":\"\"}\n\
ACTION: {\"type\":\"focus_project\",\"project\":\"...\"}\n\
ACTION: {\"type\":\"answer_approval\",\"id\":\"ap-...\",\"allow\":true,\"message\":null}\n\
ACTION: {\"type\":\"clock\",\"action\":\"in|out|pause|back\",\"note\":\"\"}";

/// Splits streamed LLM text into speakable sentences while holding back any trailing `ACTION:` line.
/// With `whole_reply` the reply is emitted once, when it is complete: a voice that is limited per request
/// (Gemini TTS) then gets one request per turn instead of one per sentence.
struct SentenceEmitter {
    buf: String,
    in_action: bool,
    first_emitted: bool,
    whole_reply: bool,
    tx: tokio::sync::mpsc::UnboundedSender<StreamEvent>,
}

impl SentenceEmitter {
    fn new(tx: tokio::sync::mpsc::UnboundedSender<StreamEvent>, whole_reply: bool) -> Self {
        Self { buf: String::new(), in_action: false, first_emitted: false, whole_reply, tx }
    }

    fn push(&mut self, delta: &str) {
        if self.in_action {
            return;
        }
        self.buf.push_str(delta);
        if let Some(idx) = self.buf.find("ACTION:") {
            let before = self.buf[..idx].trim().to_string();
            if !before.is_empty() {
                self.first_emitted = true;
                let _ = self.tx.send(StreamEvent::Sentence(before));
            }
            self.buf.clear();
            self.in_action = true;
            return;
        }
        if self.whole_reply {
            return;
        }
        // Flush complete sentences (ending in `.`, `?`, `!`, or `\n` followed by whitespace),
        // and for the very first chunk allow a clause boundary (`,`, `;`, `:`) once >= 24 bytes
        // so TTS starts playing sooner.
        while let Some(pos) = self.find_sentence_end() {
            let sentence = self.buf[..=pos].trim().to_string();
            self.buf.drain(..=pos);
            if !sentence.is_empty() {
                self.first_emitted = true;
                let _ = self.tx.send(StreamEvent::Sentence(sentence));
            }
        }
    }

    fn find_sentence_end(&self) -> Option<usize> {
        let bytes = self.buf.as_bytes();
        for (i, &b) in bytes.iter().enumerate() {
            let is_sentence_end = matches!(b, b'.' | b'?' | b'!' | b'\n');
            let is_first_clause_end = !self.first_emitted && i >= 24 && matches!(b, b',' | b';' | b':');
            if is_sentence_end || is_first_clause_end {
                // Wait for a following space/newline so we don't split on e.g. "0.3.26" or "1,000"
                if i + 1 < bytes.len() && bytes[i + 1].is_ascii_whitespace() {
                    return Some(i);
                }
            }
        }
        None
    }

    fn finish(self) {
        if self.in_action {
            return;
        }
        let rem = self.buf.trim().to_string();
        if !rem.is_empty() {
            let _ = self.tx.send(StreamEvent::Sentence(rem));
        }
    }
}

fn split_reply_and_action(raw: &str) -> (String, Option<Value>) {
    if let Some(idx) = raw.find("ACTION:") {
        let reply = raw[..idx].trim().to_string();
        let act_str = raw[idx + "ACTION:".len()..].trim();
        let act = parse_json_object(act_str);
        return (reply, act);
    }
    (raw.trim().to_string(), None)
}

/// Streaming interactive turn with the talking agent: emits `StreamEvent::Sentence` as the LLM generates
/// and `StreamEvent::Done` with final metadata and any executed action.
pub async fn ask_stream(s: &AppState, user_text: &str, tx: tokio::sync::mpsc::UnboundedSender<StreamEvent>) {
    let prompt_text = user_text.trim();
    if prompt_text.is_empty() {
        let _ = tx.send(StreamEvent::Error("Say or type something first".into()));
        return;
    }
    let (engine, model, primary_tts) = {
        let st = s.settings.read().unwrap();
        let first_tts = st.effective_tts_chain().into_iter().next().unwrap_or_else(|| "off".into());
        let (eng, mdl) = resolve_talking_engine_and_model(s, &st);
        (eng, mdl, first_tts)
    };
    let snapshot = compact_snapshot(s);
    let user_prompt = format!("Current Relie state:\n{snapshot}\n\nUser said:\n{prompt_text}");

    // Gemini's voice is limited per request (10 a day per model on the free tier), so it gets the reply in
    // one piece. While it is out of quota (or when Kokoro/Windows is first) it can start on the first sentence.
    let whole_reply = primary_tts == "gemini" && infra_voice::gemini_tts_blocked().is_none();
    let started = std::time::Instant::now();
    let mut first_text_ms: Option<u64> = None;
    let mut emitter = SentenceEmitter::new(tx.clone(), whole_reply);
    let mut on_delta = |d: &str| {
        first_text_ms.get_or_insert_with(|| started.elapsed().as_millis() as u64);
        emitter.push(d);
    };
    let cli_res = match engine.as_str() {
        "gemini" => match infra_voice::resolve_api_key(&s.ws, "gemini") {
            Some((key, _)) => {
                infra_voice::talk_gemini_stream(&key, &model, SYS_ASK_STREAM, &user_prompt, &mut on_delta).await
            }
            None => Err("Gemini API key not configured for Talking Agent".to_string()),
        },
        "groq" => match infra_voice::resolve_api_key(&s.ws, "groq") {
            Some((key, _)) => {
                infra_voice::talk_openai_compat_stream(
                    infra_voice::GROQ_CHAT_URL,
                    "Groq",
                    &key,
                    &model,
                    SYS_ASK_STREAM,
                    &user_prompt,
                    &mut on_delta,
                )
                .await
            }
            None => Err("Groq API key not configured for Talking Agent".to_string()),
        },
        "openai" => match infra_voice::resolve_api_key(&s.ws, "openai") {
            Some((key, _)) => {
                infra_voice::talk_openai_compat_stream(
                    infra_voice::OPENAI_CHAT_URL,
                    "OpenAI",
                    &key,
                    &model,
                    SYS_ASK_STREAM,
                    &user_prompt,
                    &mut on_delta,
                )
                .await
            }
            None => Err("OpenAI API key not configured for Talking Agent".to_string()),
        },
        "claude" => {
            infra_voice::talk_claude_stream(&model, SYS_ASK_STREAM, &user_prompt, s.port, &mut on_delta).await
        }
        "agy" => infra_voice::talk_agy_stream(&model, SYS_ASK_STREAM, &user_prompt, s.port, &mut on_delta).await,
        other => Err(format!("Unsupported talking engine: {other}")),
    };
    let llm_ms = started.elapsed().as_millis() as u64;

    let cli_res = match cli_res {
        Ok(r) => {
            emitter.finish();
            eprintln!(
                "[voice] ask {engine}/{model}: first text {} ms, reply complete {llm_ms} ms",
                first_text_ms.map_or("-".to_string(), |ms| ms.to_string())
            );
            r
        }
        Err(e) => {
            let _ = tx.send(StreamEvent::Error(e));
            return;
        }
    };

    let (reply_text, act_val) = split_reply_and_action(&cli_res.text);
    let (action_taken, client_action) = if let Some(ref v) = act_val {
        execute_action(s, v).await
    } else {
        (None, None)
    };

    let cost_usd = estimate_cost(&cli_res);
    let entry = SpokenEntry {
        id: next_id(),
        at: chrono::Utc::now().to_rfc3339(),
        source: "reply".into(),
        text: reply_text.clone(),
        priority: "high".into(),
        engine: engine.clone(),
        model: model.clone(),
        cost_usd,
        action_taken: action_taken.clone(),
        session_id: None,
    };
    record_usage(entry.clone(), Some(&cli_res));
    emit(s, json!({ "type": "talking" }));

    let _ = tx.send(StreamEvent::Done(json!({
        "id": entry.id,
        "reply": reply_text,
        "actionTaken": action_taken,
        "clientAction": client_action,
        "engine": engine,
        "model": model,
        "costUsd": cost_usd,
        "durationMs": cli_res.duration_ms,
        "firstTextMs": first_text_ms,
        "llmMs": llm_ms,
        "inputTokens": cli_res.input_tokens,
        "outputTokens": cli_res.output_tokens,
    })));
}

/// Gets the talking engine ready before the user finishes speaking. Only agy has something to warm up.
pub fn warm(s: &AppState) {
    let (engine, model) = {
        let st = s.settings.read().unwrap();
        resolve_talking_engine_and_model(s, &st)
    };
    if engine == "agy" {
        tokio::spawn(infra_voice::warm_agy_talker(model, SYS_ASK_STREAM.to_string(), s.port));
    }
}

const SYS_EVENT: &str = "You are Relie's background voice narrator. Turn one workspace event into 1-2 short, natural \
spoken sentences (under 30 words, plain text, no markdown or symbols) so the user knows what happened without looking at the screen.";

async fn narrate_event(s: &AppState, raw_summary: &str, fallback_text: String, priority: &str, session_id: Option<String>) {
    let (enabled, engine, model) = {
        let st = s.settings.read().unwrap();
        let (eng, mdl) = resolve_talking_engine_and_model(s, &st);
        (st.talking_enabled, eng, mdl)
    };
    if !enabled {
        return;
    }
    let (spoken, cost_usd, used_cli) = match run_talking_turn(s, &engine, &model, SYS_EVENT, raw_summary).await {
        Ok(r) if !r.text.trim().is_empty() => {
            let cost = estimate_cost(&r);
            (r.text.trim().to_string(), cost, Some(r))
        }
        _ => (fallback_text, 0.0, None),
    };
    let id = next_id();
    let entry = SpokenEntry {
        id: id.clone(),
        at: chrono::Utc::now().to_rfc3339(),
        source: "event".into(),
        text: spoken.clone(),
        priority: priority.into(),
        engine: if used_cli.is_some() { engine.clone() } else { "template".into() },
        model: if used_cli.is_some() { model.clone() } else { "0-token".into() },
        cost_usd,
        action_taken: None,
        session_id: session_id.clone(),
    };
    record_usage(entry.clone(), used_cli.as_ref());
    emit(
        s,
        json!({
            "type": "speak",
            "id": id,
            "text": spoken,
            "priority": priority,
            "source": "event",
            "sessionId": session_id,
            "engine": entry.engine,
            "model": entry.model,
            "costUsd": cost_usd,
        }),
    );
}

/// Watches Relie's broadcast events and narrates key transitions when `talkingEnabled` is true.
pub fn start(s: AppState) {
    tokio::spawn(async move {
        let mut rx = s.events.subscribe();
        let mut session_status: HashMap<String, String> = HashMap::new();
        let mut seen_approvals: HashSet<String> = HashSet::new();

        loop {
            let line = match rx.recv().await {
                Ok(l) => l,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
            let kind = msg["type"].as_str().unwrap_or("");
            match kind {
                "session" => {
                    let sess = &msg["session"];
                    let Some(id) = sess["id"].as_str() else { continue };
                    let status = sess["status"].as_str().unwrap_or("");
                    let prev = session_status.insert(id.to_string(), status.to_string());
                    if prev.as_deref() == Some("running") && matches!(status, "idle" | "error") {
                        let proj = sess["project"].as_str().unwrap_or("General");
                        let title = sess["title"].as_str().unwrap_or("agent");
                        let last: String = sess["last"].as_str().unwrap_or("").replace('\n', " ").chars().take(240).collect();
                        let summary = if status == "idle" {
                            format!(
                                "Event: task finished in project {proj}. Task: \"{title}\". Last output: \"{last}\""
                            )
                        } else {
                            format!(
                                "Event: task hit an error in project {proj}. Task: \"{title}\". Last output: \"{last}\""
                            )
                        };
                        let fallback = if status == "idle" {
                            format!("{proj} finished {title}.")
                        } else {
                            format!("{proj} hit an error on {title}.")
                        };
                        let s2 = s.clone();
                        let sid = id.to_string();
                        let prio = if status == "error" { "high" } else { "normal" };
                        tokio::spawn(async move {
                            narrate_event(&s2, &summary, fallback, prio, Some(sid)).await;
                        });
                    }
                }
                "approvals" => {
                    let Some(arr) = msg["approvals"].as_array() else { continue };
                    let mut current_ids = HashSet::new();
                    for ap in arr {
                        let Some(id) = ap["id"].as_str() else { continue };
                        current_ids.insert(id.to_string());
                        if seen_approvals.insert(id.to_string()) {
                            let tool = ap["tool"].as_str().unwrap_or("tool");
                            let proj = ap["project"].as_str().unwrap_or("General");
                            let sid = ap["session"].as_str().map(String::from);
                            let summary = format!(
                                "Event: agent in project {proj} is waiting for your decision on {tool}."
                            );
                            let fallback = if tool == "AskUserQuestion" {
                                format!("{proj} has a question waiting for you.")
                            } else {
                                format!("{proj} needs permission to use {tool}.")
                            };
                            let s2 = s.clone();
                            tokio::spawn(async move {
                                narrate_event(&s2, &summary, fallback, "high", sid).await;
                            });
                        }
                    }
                    seen_approvals.retain(|id| current_ids.contains(id));
                }
                "clock" => {
                    let ev = msg["event"].as_str().unwrap_or("");
                    if ev == "pause_due" || ev == "pause_over" {
                        let fallback = if ev == "pause_due" {
                            "Time for a short pause. Step away and stretch.".to_string()
                        } else {
                            "Pause is over. Ready to get back to work.".to_string()
                        };
                        let s2 = s.clone();
                        let summary = format!("Event: work clock {ev}.");
                        tokio::spawn(async move {
                            narrate_event(&s2, &summary, fallback, "normal", None).await;
                        });
                    }
                }
                "reminder" => {
                    let title = msg["task"]["title"].as_str().unwrap_or("reminder");
                    let summary = format!("Event: task reminder due: {title}.");
                    let fallback = format!("Reminder: {title}.");
                    let s2 = s.clone();
                    tokio::spawn(async move {
                        narrate_event(&s2, &summary, fallback, "high", None).await;
                    });
                }
                _ => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_reply_with_or_without_fences() {
        let a = parse_json_object("```json\n{\"reply\":\"Done.\",\"action\":null}\n```").unwrap();
        assert_eq!(a["reply"], "Done.");
        let b = parse_json_object("Here:\n{\"reply\":\"Stopping\",\"action\":{\"type\":\"stop_session\",\"id\":\"sess-1\"}}").unwrap();
        assert_eq!(b["action"]["type"], "stop_session");
    }

    fn emitted(whole_reply: bool, deltas: &[&str]) -> Vec<String> {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut em = SentenceEmitter::new(tx, whole_reply);
        deltas.iter().for_each(|d| em.push(d));
        em.finish();
        let mut out = Vec::new();
        while let Ok(StreamEvent::Sentence(s)) = rx.try_recv() {
            out.push(s);
        }
        out
    }

    #[test]
    fn reply_is_spoken_by_sentence_or_in_one_piece() {
        let deltas = ["Two sessions are run", "ning. One is waiting ", "for you.\nACTION: {\"type\":\"clock\"", ",\"action\":\"in\"}"];
        assert_eq!(emitted(false, &deltas), ["Two sessions are running.", "One is waiting for you."]);
        assert_eq!(emitted(true, &deltas), ["Two sessions are running. One is waiting for you."]);
        assert_eq!(emitted(true, &["All quiet.", " Nothing is running."]), ["All quiet. Nothing is running."]);
    }

    #[test]
    fn cost_estimate_handles_claude_actual_and_agy_tokens() {
        let claude = infra_voice::CliReply { cost_usd: Some(0.00013), ..Default::default() };
        assert!((estimate_cost(&claude) - 0.00013).abs() < 1e-9);
        let agy = infra_voice::CliReply { input_tokens: 10_000, cache_read_tokens: 7_000, output_tokens: 100, ..Default::default() };
        let c = estimate_cost(&agy);
        assert!(c > 0.0 && c < 0.01);
    }
}
