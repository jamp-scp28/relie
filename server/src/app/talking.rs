//! Talking agent process: watches Relie's event stream (sessions, approvals, clock, reminders) and provides
//! an interactive voice/text assistant backed by a cheap online model (AGY Flash/Hydrogen or Claude Haiku).
use super::{
    emit,
    relie_tools::{self, Audience},
    AppState, Error, Result,
};
use crate::infra::{
    db, voice as infra_voice,
    voice_llm::{Convo, Wire},
};
use serde::Serialize;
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
    voice_turns: VecDeque<(String, String)>,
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

fn record_voice_turn(user_text: &str, reply_text: &str) {
    let mut g = state().lock().unwrap();
    g.voice_turns.push_back((user_text.to_string(), reply_text.to_string()));
    while g.voice_turns.len() > 12 {
        g.voice_turns.pop_front();
    }
}

/// Formats the last 6 voice turns for single-request API engines so multi-turn follow-ups work.
fn recent_voice_turns_prompt() -> String {
    let g = state().lock().unwrap();
    if g.voice_turns.is_empty() {
        return String::new();
    }
    let mut lines = vec!["Recent voice conversation:".to_string()];
    let recent_turns: Vec<&(String, String)> = g.voice_turns.iter().rev().take(6).collect();
    for (u, a) in recent_turns.into_iter().rev() {
        let u_clip: String = u.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect();
        let a_clip: String = a.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(320).collect();
        lines.push(format!("- User: {u_clip}"));
        lines.push(format!("- Assistant: {a_clip}"));
    }
    lines.join("\n")
}

/// Builds a compact digest from `TalkingState::history` and recent voice turns to seed a fresh
/// ACP session after compaction rollover.
fn compaction_digest() -> String {
    let g = state().lock().unwrap();
    compaction_digest_from(&g)
}

fn compaction_digest_from(g: &TalkingState) -> String {
    if g.voice_turns.is_empty() && g.history.is_empty() {
        return String::new();
    }
    let mut lines = vec!["Recent voice conversation before compaction:".to_string()];
    let recent_turns: Vec<&(String, String)> = g.voice_turns.iter().rev().take(6).collect();
    for (u, a) in recent_turns.into_iter().rev() {
        let u_clip: String = u.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(180).collect();
        let a_clip: String = a.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect();
        lines.push(format!("- User: {u_clip}"));
        lines.push(format!("- Assistant: {a_clip}"));
    }
    let recent_events: Vec<&SpokenEntry> = g
        .history
        .iter()
        .rev()
        .filter(|e| e.source != "reply")
        .take(3)
        .collect();
    for ev in recent_events.into_iter().rev() {
        let t: String = ev.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(180).collect();
        lines.push(format!("- Event ({}): {t}", ev.source));
    }
    lines.join("\n")
}

/// Uses ONLY the configured Talking Agent `(engine, model)` with no fallback to other providers.
pub fn resolve_talking_engine_and_model(_s: &AppState, st: &crate::domain::settings::Settings) -> (String, String) {
    (st.talking_engine.clone(), st.effective_talking_model().to_string())
}

pub fn status(s: &AppState) -> Value {
    let st = s.settings.read().unwrap().clone();
    let (engine, model) = resolve_talking_engine_and_model(s, &st);
    let g = state().lock().unwrap();
    let history: Vec<SpokenEntry> = g.history.iter().cloned().collect();
    json!({
        "enabled": st.talking_enabled,
        "dnd": st.talking_dnd,
        "missed": missed_count(),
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

fn compact_snapshot(s: &AppState) -> String {
    let (open_goals, goal_projects, sessions_list, session_projects) = {
        let c = s.db.lock().unwrap();
        let sessions_list = db::list_sessions(&c, true, None, 12).unwrap_or_default();
        let open_goals: Vec<Value> = db::list_goals(&c)
            .map(|gs| {
                gs.into_iter()
                    .filter(|g| !matches!(g["status"].as_str(), Some("done" | "dropped")))
                    .filter(|g| g["kind"].as_str() != Some("group"))
                    .collect()
            })
            .unwrap_or_default();
        let goal_projects: Vec<String> = open_goals
            .iter()
            .take(12)
            .map(|g| {
                db::non_empty_project(g["project"].as_str())
                    .map(str::to_string)
                    .or_else(|| g["id"].as_i64().and_then(|id| db::resolve_goal_project(&c, id)))
                    .unwrap_or_else(|| "General".to_string())
            })
            .collect();
        let session_projects: Vec<String> = sessions_list
            .iter()
            .take(10)
            .map(|sess| {
                db::non_empty_project(sess["project"].as_str())
                    .map(str::to_string)
                    .or_else(|| sess["id"].as_str().and_then(|id| db::resolve_session_project(&c, id)))
                    .unwrap_or_else(|| "General".to_string())
            })
            .collect();
        (open_goals, goal_projects, sessions_list, session_projects)
    };
    let approvals_list = super::approvals::list(s);
    let clock_desc = super::clock::describe(&super::clock::get(s));

    let mut lines = vec![format!("clock: {clock_desc}"), format!("open_goals: {}", open_goals.len())];
    for (g, proj) in open_goals.iter().take(12).zip(goal_projects.iter()) {
        let id = g["id"].as_i64().unwrap_or(0);
        let status = g["status"].as_str().unwrap_or("open");
        let title: String = g["title"].as_str().unwrap_or("").chars().take(60).collect();
        lines.push(format!("- #{id} [{status}] p:{proj} \"{title}\""));
    }
    if sessions_list.is_empty() {
        lines.push("open_sessions: none".into());
    } else {
        lines.push("open_sessions:".into());
        for (sess, proj) in sessions_list.iter().take(10).zip(session_projects.iter()) {
            let id = sess["id"].as_str().unwrap_or("");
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
            let proj = db::non_empty_project(ap["project"].as_str()).unwrap_or("General");
            let sess = ap["session"].as_str().unwrap_or("");
            lines.push(format!("- {id} tool={tool} p:{proj} session={sess}"));
        }
    } else {
        lines.push("pending_approvals: none".into());
    }
    let missed = MISSED.lock().unwrap();
    if dnd(s) || !missed.is_empty() {
        lines.push(format!("do_not_disturb: {} (narrations held back: {})", if dnd(s) { "on" } else { "off" }, missed.len()));
        for m in missed.iter().rev().take(8) {
            let line: String = m.summary.replace('\n', " ").chars().take(160).collect();
            lines.push(format!("- {line}"));
        }
    }
    lines.join("\n")
}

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
        "anthropic" => {
            let (key, _) = infra_voice::resolve_api_key(&s.ws, "anthropic")
                .ok_or_else(|| "Anthropic API key not configured for Talking Agent".to_string())?;
            infra_voice::talk_anthropic(&key, model, system_prompt, user_prompt).await
        }
        _ => infra_voice::talk_cli(engine, model, system_prompt, user_prompt, s.port, &s.token).await,
    }
}

/// Interactive turn with the talking agent, answered in one piece (HTTP callers): the streaming turn, collected.
pub async fn ask(s: &AppState, user_text: &str) -> Result<Value> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    ask_stream(s, user_text, tx).await;
    while let Some(ev) = rx.recv().await {
        match ev {
            StreamEvent::Done(v) => return Ok(v),
            StreamEvent::Error(e) if e.starts_with("Say or type") => return Err(Error::Bad(e)),
            StreamEvent::Error(e) => return Err(Error::Upstream(e)),
            StreamEvent::Sentence(_) => {}
        }
    }
    Err(Error::Upstream("Talking agent ended without a reply".into()))
}

pub enum StreamEvent {
    Sentence(String),
    Done(Value),
    Error(String),
}

const SYS_ASK_STREAM: &str = "You are Relie's talking assistant. Speak concisely in 1-3 short natural sentences (no markdown, \
no bullet lists, no code blocks) in the same language the user used. The current Relie state (open goals, open sessions, \
pending approvals, clock) comes with each message: answer from it when it suffices, it is faster.\n\
You have Relie's tools (natively, or as the `relie-backend` MCP server on a CLI): list_sessions, focus_session, \
send_to_session, create_session, stop_session, close_session, create_goal, focus_project, answer_approval, clock_action, \
duck_audio, screen_context, guide_show, guide_clear, voice_routine, calculate, plus `plugin_discover` and `plugin_run` to inspect and \
run Relie plugins (music playback, Jira, documents, brief...). Call `plugin_discover` when you need a plugin's exact flags, \
and use `plugin_run`'s `grep`/`max_lines` options to keep large outputs short. Call a tool when the user asks you to act or to see \
something the state doesn't show. You may say one short phrase before a tool call (e.g. \"On it.\"); after it, say \
briefly what happened, or that it failed and why. Never read raw JSON or IDs aloud unless asked. \
Projects: pass the name the user said; Relie matches misspellings to an existing project. Never create a project unless the \
user explicitly says to create a new one (then new_project: true); if Relie says no project matches, ask which one they meant.";

/// Budget for the persistent-memories block appended to the Talking Agent's system prompt.
const MEMORIES_MAX_CHARS: usize = 2400;

/// The project the user last focused through the Talking Agent (`focus_project`); its memories join the global ones.
static FOCUSED_PROJECT: Mutex<Option<String>> = Mutex::new(None);

pub fn set_focused_project(project: Option<&str>) {
    *FOCUSED_PROJECT.lock().unwrap() = project.map(str::trim).filter(|p| !p.is_empty()).map(String::from);
}

fn focused_project() -> Option<String> {
    FOCUSED_PROJECT.lock().unwrap().clone()
}

/// Global memories, plus the focused project's (listed first) when one is focused.
fn memories_block(c: &rusqlite::Connection, project: Option<&str>) -> String {
    let Ok(mut ms) = db::list_memories(c, project) else { return String::new() };
    if project.is_none() {
        ms.retain(|m| m.project.is_none());
    }
    db::format_memories_block(&ms, MEMORIES_MAX_CHARS)
}

fn system_prompt_with(memories: &str) -> String {
    if memories.is_empty() {
        SYS_ASK_STREAM.to_string()
    } else {
        format!("{SYS_ASK_STREAM}

{memories}")
    }
}

/// The Talking Agent's system prompt: the fixed instructions plus the persistent memories block.
fn talking_system_prompt(s: &AppState) -> String {
    let project = focused_project();
    let block = {
        let c = s.db.lock().unwrap();
        memories_block(&c, project.as_deref())
    };
    system_prompt_with(&block)
}

/// Tool rounds per voice turn on the API engines; the round after the last one must answer in words.
const MAX_TOOL_ROUNDS: usize = 4;

/// One Talking Agent turn on an LLM API with native function calling over `relie_tools` (the same tools the
/// `relie-backend` MCP serves the CLI engines). Returns the summed usage, and the tools it ran in `actions`.
#[allow(clippy::too_many_arguments)]
async fn api_turn<F: FnMut(&str)>(
    s: &AppState,
    wire: Wire,
    endpoint: &str,
    label: &str,
    key: &str,
    model: &str,
    user_prompt: &str,
    on_delta: &mut F,
    actions: &mut Vec<String>,
) -> std::result::Result<infra_voice::CliReply, String> {
    let tools = relie_tools::list(s, Audience::Talk);
    let system = talking_system_prompt(s);
    let mut convo = Convo::new(wire, endpoint, label, &system, user_prompt, tools);
    let mut total = infra_voice::CliReply::default();
    for round in 0..=MAX_TOOL_ROUNDS {
        if round == MAX_TOOL_ROUNDS {
            convo.final_round();
        }
        let (r, calls) = convo.step(key, model, on_delta).await?;
        if !r.text.is_empty() {
            if !total.text.is_empty() {
                total.text.push(' ');
            }
            total.text.push_str(&r.text);
        }
        total.input_tokens += r.input_tokens;
        total.output_tokens += r.output_tokens;
        total.cache_read_tokens += r.cache_read_tokens;
        total.duration_ms += r.duration_ms;
        if calls.is_empty() {
            break;
        }
        // Whatever was said before the call is spoken now, not glued to the next round's words.
        on_delta("\n\n");
        let mut results = Vec::with_capacity(calls.len());
        for c in calls {
            let res = relie_tools::call(s, Audience::Talk, &c.name, &c.args).await;
            let brief = match (c.name.as_str(), c.args.get("name").and_then(Value::as_str), c.args.get("args").and_then(Value::as_array)) {
                ("plugin_run", Some(n), Some(a)) => format!("plugin_run {n} {}", a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
                ("plugin_run" | "plugin_discover", Some(n), None) => format!("{} {n}", c.name),
                (_, _, Some(a)) => format!("{} {}", c.name, a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
                _ => c.name.clone(),
            };
            eprintln!("[voice] tool {brief}: {}", if res.is_ok() { "ok" } else { "error" });
            actions.push(if res.is_ok() { brief } else { format!("{brief} (failed)") });
            results.push((c, relie_tools::result_text(&res), res.is_err()));
        }
        convo.push_results(&results);
    }
    Ok(total)
}

/// Splits streamed LLM text into speakable sentences.
/// With `whole_reply` the reply is emitted once, when it is complete: a voice that is limited per request
/// (Gemini TTS) then gets one request per turn instead of one per sentence.
struct SentenceEmitter {
    buf: String,
    first_emitted: bool,
    whole_reply: bool,
    tx: tokio::sync::mpsc::UnboundedSender<StreamEvent>,
}

impl SentenceEmitter {
    fn new(tx: tokio::sync::mpsc::UnboundedSender<StreamEvent>, whole_reply: bool) -> Self {
        Self { buf: String::new(), first_emitted: false, whole_reply, tx }
    }

    fn push(&mut self, delta: &str) {
        self.buf.push_str(delta);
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
        let rem = self.buf.trim().to_string();
        if !rem.is_empty() {
            let _ = self.tx.send(StreamEvent::Sentence(rem));
        }
    }
}

/// Streaming interactive turn with the talking agent: emits `StreamEvent::Sentence` as the LLM generates
/// and `StreamEvent::Done` with final metadata and any executed action.
pub async fn ask_stream(s: &AppState, user_text: &str, tx: tokio::sync::mpsc::UnboundedSender<StreamEvent>) {
    let _ask_guard = AskGuard::enter(s);
    let prompt_text = user_text.trim();
    if prompt_text.is_empty() {
        let _ = tx.send(StreamEvent::Error("Say or type something first".into()));
        return;
    }

    // Tier 0: zero-cost Rust fuzzy reflex router before touching any LLM.
    let reflex_started = std::time::Instant::now();
    if let Some(hit) = super::reflex::try_handle(s, prompt_text).await {
        let reflex_ms = reflex_started.elapsed().as_millis() as u64;
        let entry = SpokenEntry {
            id: next_id(),
            at: chrono::Utc::now().to_rfc3339(),
            source: "reply".into(),
            text: hit.reply.clone(),
            priority: "high".into(),
            engine: "reflex".into(),
            model: "rust-fuzzy".into(),
            cost_usd: 0.0,
            action_taken: Some(hit.action.clone()),
            session_id: None,
        };
        record_usage(entry.clone(), None);
        record_voice_turn(prompt_text, &hit.reply);
        emit(s, json!({ "type": "talking" }));
        emit(s, json!({ "type": "voice_state", "state": "speaking", "text": hit.reply, "action": hit.action }));
        let _ = tx.send(StreamEvent::Sentence(hit.reply.clone()));
        let _ = tx.send(StreamEvent::Done(json!({
            "id": entry.id,
            "reply": hit.reply,
            "actionTaken": hit.action,
            "engine": "reflex",
            "model": "rust-fuzzy",
            "costUsd": 0.0,
            "durationMs": reflex_ms,
            "firstTextMs": reflex_ms,
            "llmMs": reflex_ms,
            "inputTokens": 0,
            "outputTokens": 0,
        })));
        return;
    }

    emit(s, json!({ "type": "voice_state", "state": "thinking", "text": prompt_text }));
    // Reload Kokoro (if the idle unloader freed it) while the LLM thinks, not when the first sentence is due.
    super::voice::warm_local_tts(s);
    let (engine, model, primary_tts) = {
        let st = s.settings.read().unwrap();
        let first_tts = st.effective_tts_chain().into_iter().next().unwrap_or_else(|| "off".into());
        let (eng, mdl) = resolve_talking_engine_and_model(s, &st);
        (eng, mdl, first_tts)
    };
    let snapshot = compact_snapshot(s);
    let narrated_ctx = take_recent_narrated();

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
    let mut actions: Vec<String> = Vec::new();
    let api = match engine.as_str() {
        "gemini" => Some((Wire::Gemini, "", "Gemini")),
        "groq" => Some((Wire::OpenAi, infra_voice::GROQ_CHAT_URL, "Groq")),
        "openai" => Some((Wire::OpenAi, infra_voice::OPENAI_CHAT_URL, "OpenAI")),
        "anthropic" => Some((Wire::Anthropic, infra_voice::ANTHROPIC_MESSAGES_URL, "Anthropic")),
        _ => None,
    };
    let cli_res = match (api, engine.as_str()) {
        (Some((wire, endpoint, label)), _) => {
            let recent = recent_voice_turns_prompt();
            let mut sections = vec![format!("Current Relie state:\n{snapshot}")];
            if !recent.is_empty() {
                sections.push(recent);
            }
            if let Some(ctx) = narrated_ctx.as_deref() {
                sections.push(format!("Just narrated:\n{ctx}"));
            }
            sections.push(format!("User said:\n{prompt_text}"));
            let user_prompt = sections.join("\n\n");
            match infra_voice::resolve_api_key(&s.ws, &engine) {
                Some((key, _)) => api_turn(s, wire, endpoint, label, &key, &model, &user_prompt, &mut on_delta, &mut actions).await,
                None => Err(format!("{label} API key not configured for Talking Agent")),
            }
        }
        (None, "claude" | "agy") => {
            let seed = compaction_digest();
            let system = talking_system_prompt(s);
            infra_voice::talk_acp_stream(
                &engine,
                &model,
                &system,
                &snapshot,
                narrated_ctx.as_deref(),
                prompt_text,
                &seed,
                s.port,
                &s.token,
                &mut on_delta,
                &mut actions,
            )
            .await
        }
        (None, other) => Err(format!("Unsupported talking engine: {other}")),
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

    let reply_text = cli_res.text.trim().to_string();
    let action_taken = (!actions.is_empty()).then(|| actions.join(" · "));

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
    record_voice_turn(prompt_text, &reply_text);
    emit(s, json!({ "type": "talking" }));
    emit(s, json!({ "type": "voice_state", "state": "speaking", "text": reply_text, "action": action_taken }));

    let _ = tx.send(StreamEvent::Done(json!({
        "id": entry.id,
        "reply": reply_text,
        "actionTaken": action_taken,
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

/// Gets the talking engine ready before the user finishes speaking.
pub fn warm(s: &AppState) {
    {
        let mut v = VOICE_ACTIVITY.lock().unwrap();
        v.warm_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(3));
    }
    let (engine, model) = {
        let st = s.settings.read().unwrap();
        resolve_talking_engine_and_model(s, &st)
    };
    if matches!(engine.as_str(), "agy" | "claude") {
        tokio::spawn(infra_voice::warm_acp_talker(engine, model, talking_system_prompt(s), s.port, s.token.to_string()));
    }
}

const SYS_EVENT: &str = "You are Relie's background voice narrator. Turn one workspace event into short, natural spoken \
sentences (plain text, no markdown, symbols or IDs) so the user knows what happened without looking at the screen. \
For a finished task: in one or two sentences (under 45 words) say what was actually done and name the top next step if \
one is listed. For a question waiting on the user: say which project asks, read the question, then each option as \
its letter and label (\"A, Postgres. B, SQLite.\"), briefly. For a permission request: say which project wants to do \
what, in plain words. Anything else: 1-2 sentences under 30 words.";

const SYS_DIGEST: &str = "You are Relie's background voice narrator. The user turned off do-not-disturb; these are the \
events they missed, oldest first. Give a spoken digest in 2-4 short sentences (under 60 words, plain text, no markdown): \
lead with what still needs them (questions or permissions waiting, errors), then group what finished. Don't list \
every event one by one.";

/// How long after a narration the next push-to-talk turn is treated as a possible reply to it.
const REPLY_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
/// The agent's final reply the narrator sees (it used to get the last 240 characters only).
const REPLY_CAP: usize = 2000;
/// Missed narrations kept while do-not-disturb is on.
const MISSED_CAP: usize = 40;

/// What the narrator last said about a session, so the next push-to-talk turn can answer it.
#[derive(Clone, Debug)]
struct Narrated {
    at: std::time::Instant,
    session_id: String,
    project: String,
    approval_id: Option<String>,
    /// The question(s) with their options (AskUserQuestion), what a permission is for, or the finished task's title.
    what: String,
    next_steps: Vec<String>,
}

static LAST_NARRATED: Mutex<Option<Narrated>> = Mutex::new(None);

/// One narration held back while do-not-disturb was on.
#[derive(Clone, Debug)]
struct Missed {
    at: String,
    summary: String,
    kind: MissedKind,
    approval_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum MissedKind {
    Finished,
    Error,
    Waiting,
    Other,
}

static MISSED: Mutex<Vec<Missed>> = Mutex::new(Vec::new());

/// Safety cap so a crashed/disconnected client never blocks background narrations forever.
const VOICE_ACTIVITY_TTL: std::time::Duration = std::time::Duration::from_secs(120);
/// Wait briefly after voice goes idle before flushing deferred narrations, so client TTS playback
/// of a just-finished reply has time to start and claim `duck_active`.
const DEFERRED_SETTLE: std::time::Duration = std::time::Duration::from_millis(1200);

struct VoiceActivity {
    client_idle: bool,
    client_at: Option<std::time::Instant>,
    active_asks: usize,
    duck_active: bool,
    duck_at: Option<std::time::Instant>,
    warm_until: Option<std::time::Instant>,
    flush_scheduled: bool,
}

impl VoiceActivity {
    const fn new() -> Self {
        Self {
            client_idle: true,
            client_at: None,
            active_asks: 0,
            duck_active: false,
            duck_at: None,
            warm_until: None,
            flush_scheduled: false,
        }
    }

    fn is_busy(&self) -> bool {
        if self.active_asks > 0 {
            return true;
        }
        if !self.client_idle && self.client_at.is_some_and(|t| t.elapsed() < VOICE_ACTIVITY_TTL) {
            return true;
        }
        if self.duck_active && self.duck_at.is_some_and(|t| t.elapsed() < VOICE_ACTIVITY_TTL) {
            return true;
        }
        if self.warm_until.is_some_and(|until| std::time::Instant::now() < until) {
            return true;
        }
        false
    }
}

static VOICE_ACTIVITY: Mutex<VoiceActivity> = Mutex::new(VoiceActivity::new());
static SPEAK_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Debug)]
struct PendingNarration {
    at: String,
    raw_summary: String,
    fallback_text: String,
    priority: String,
    session_id: Option<String>,
    kind: MissedKind,
    narrated: Option<Narrated>,
}

static DEFERRED: Mutex<VecDeque<PendingNarration>> = Mutex::new(VecDeque::new());

struct AskGuard(AppState);

impl AskGuard {
    fn enter(s: &AppState) -> Self {
        let mut v = VOICE_ACTIVITY.lock().unwrap();
        v.active_asks += 1;
        v.warm_until = None;
        Self(s.clone())
    }
}

impl Drop for AskGuard {
    fn drop(&mut self) {
        {
            let mut v = VOICE_ACTIVITY.lock().unwrap();
            v.active_asks = v.active_asks.saturating_sub(1);
        }
        maybe_schedule_flush(&self.0);
    }
}

pub fn is_user_voice_busy() -> bool {
    VOICE_ACTIVITY.lock().unwrap().is_busy()
}

pub fn set_client_voice_state(s: &AppState, state: &str) {
    let idle = state == "idle";
    {
        let mut v = VOICE_ACTIVITY.lock().unwrap();
        v.client_idle = idle;
        v.client_at = (!idle).then(std::time::Instant::now);
        if idle {
            v.warm_until = None;
        }
    }
    if idle {
        maybe_schedule_flush(s);
    }
}

pub fn set_duck_active(s: &AppState, active: bool) {
    {
        let mut v = VOICE_ACTIVITY.lock().unwrap();
        v.duck_active = active;
        v.duck_at = active.then(std::time::Instant::now);
    }
    if !active {
        maybe_schedule_flush(s);
    }
}

fn push_deferred(item: PendingNarration) {
    let mut d = DEFERRED.lock().unwrap();
    d.push_back(item);
    while d.len() > MISSED_CAP {
        d.pop_front();
    }
}

fn push_missed(raw_summary: String, kind: MissedKind, approval_id: Option<String>) {
    let mut m = MISSED.lock().unwrap();
    m.push(Missed {
        at: chrono::Local::now().to_rfc3339(),
        summary: raw_summary,
        kind,
        approval_id,
    });
    let excess = m.len().saturating_sub(MISSED_CAP);
    m.drain(..excess);
}

fn maybe_schedule_flush(s: &AppState) {
    if DEFERRED.lock().unwrap().is_empty() {
        return;
    }
    {
        let mut v = VOICE_ACTIVITY.lock().unwrap();
        if v.is_busy() || v.flush_scheduled {
            return;
        }
        v.flush_scheduled = true;
    }
    let s2 = s.clone();
    tokio::spawn(async move {
        tokio::time::sleep(DEFERRED_SETTLE).await;
        {
            let mut v = VOICE_ACTIVITY.lock().unwrap();
            v.flush_scheduled = false;
            if v.is_busy() {
                return;
            }
        }
        if !s2.settings.read().unwrap().talking_enabled || dnd(&s2) {
            return;
        }
        let items: Vec<PendingNarration> = DEFERRED.lock().unwrap().drain(..).collect();
        if items.is_empty() {
            return;
        }
        if items.len() == 1 {
            let item = items.into_iter().next().unwrap();
            deliver_narration(&s2, item).await;
        } else {
            let _guard = SPEAK_LOCK.lock().await;
            if is_user_voice_busy() {
                let mut d = DEFERRED.lock().unwrap();
                for item in items {
                    d.push_back(item);
                }
                while d.len() > MISSED_CAP {
                    d.pop_front();
                }
                return;
            }
            let missed: Vec<Missed> = items
                .iter()
                .map(|it| Missed {
                    at: it.at.clone(),
                    summary: it.raw_summary.clone(),
                    kind: it.kind,
                    approval_id: it.narrated.as_ref().and_then(|n| n.approval_id.clone()),
                })
                .collect();
            let fallback = digest_fallback(&missed);
            let list: Vec<String> = missed
                .iter()
                .map(|m| format!("- [{}] {}", m.at.get(11..16).unwrap_or(""), m.summary.chars().take(500).collect::<String>()))
                .collect();
            let prompt = format!("While you were talking:\n{}", list.join("\n"));
            if !speak_locked(&s2, SYS_DIGEST, &prompt, fallback, "normal", None, None, true).await {
                let mut d = DEFERRED.lock().unwrap();
                for item in items {
                    d.push_back(item);
                }
                while d.len() > MISSED_CAP {
                    d.pop_front();
                }
            }
        }
    });
}

/// Do-not-disturb lives in settings.json (`talkingDnd`), so it survives a restart.
pub fn dnd(s: &AppState) -> bool {
    s.settings.read().unwrap().talking_dnd
}

fn missed_count() -> usize {
    MISSED.lock().unwrap().len()
}

/// Turns do-not-disturb on or off. Turning it off speaks one digest of what was held back.
pub fn set_dnd(s: &AppState, on: bool) -> Value {
    let was = dnd(s);
    if was != on {
        if let Err(e) = crate::app::settings::update(s, &json!({ "talkingDnd": on })) {
            // Couldn't save it: still honour it for this run.
            eprintln!("talking: couldn't save do-not-disturb: {e:?}");
            s.settings.write().unwrap().talking_dnd = on;
        }
    }
    if was && !on {
        let missed = std::mem::take(&mut *MISSED.lock().unwrap());
        // A question answered meanwhile (in the UI, on Telegram) is no longer waiting.
        let open: HashSet<String> = s.approvals.lock().unwrap().keys().cloned().collect();
        let missed: Vec<Missed> = missed
            .into_iter()
            .filter(|m| m.approval_id.as_ref().is_none_or(|id| open.contains(id)))
            .collect();
        if !missed.is_empty() {
            let s2 = s.clone();
            tokio::spawn(async move { speak_digest(&s2, missed).await });
        }
    }
    emit(s, json!({ "type": "talking" }));
    json!({ "dnd": on, "missed": missed_count() })
}

/// The digest's zero-token version: "While you were away: 2 tasks finished and 1 question is waiting on you."
fn digest_fallback(missed: &[Missed]) -> String {
    let n = |k: MissedKind| missed.iter().filter(|m| m.kind == k).count();
    let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut parts = Vec::new();
    let waiting = n(MissedKind::Waiting);
    if waiting > 0 {
        parts.push(format!("{} waiting on you", plural(waiting, "agent is", "agents are")));
    }
    let errors = n(MissedKind::Error);
    if errors > 0 {
        parts.push(format!("{} an error", plural(errors, "task hit", "tasks hit")));
    }
    let finished = n(MissedKind::Finished);
    if finished > 0 {
        parts.push(format!("{} finished", plural(finished, "task", "tasks")));
    }
    let other = n(MissedKind::Other);
    if other > 0 {
        parts.push(plural(other, "other update", "other updates"));
    }
    match parts.len() {
        0 => "Nothing happened while you were away.".into(),
        1 => format!("While you were away, {}.", parts[0]),
        _ => {
            let last = parts.pop().unwrap();
            format!("While you were away, {} and {last}.", parts.join(", "))
        }
    }
}

async fn speak_digest(s: &AppState, missed: Vec<Missed>) {
    let _guard = SPEAK_LOCK.lock().await;
    let fallback = digest_fallback(&missed);
    let list: Vec<String> = missed
        .iter()
        .map(|m| format!("- [{}] {}", m.at.get(11..16).unwrap_or(""), m.summary.chars().take(500).collect::<String>()))
        .collect();
    let prompt = format!("Missed events:\n{}", list.join("\n"));
    let _ = speak_locked(s, SYS_DIGEST, &prompt, fallback, "normal", None, None, false).await;
}

/// The ask-turn context for a reply to the last narration, if it was recent. Taken once: one reply per narration.
fn take_recent_narrated() -> Option<String> {
    let n = LAST_NARRATED.lock().unwrap().take()?;
    let ago = n.at.elapsed();
    if ago > REPLY_WINDOW {
        return None;
    }
    Some(followup_context(&n, ago.as_secs()))
}

fn followup_context(n: &Narrated, secs_ago: u64) -> String {
    let mut out = format!(
        "You narrated this {secs_ago}s ago, about session {} (project {}): {}",
        n.session_id, n.project, n.what
    );
    match &n.approval_id {
        Some(id) => out.push_str(&format!(
            "\nIt is pending approval {id}. If the user's words answer it, call answer_approval with id={id}: for a \
question, allow=true and answers=[{{\"question\": \"<exact question text>\", \"answer\": \"<chosen option label, or \
their own words>\"}}] (an option letter means that option); for a permission, allow=true or false, with their note as message."
        )),
        None => out.push_str(&format!(
            "\nIf the user's words are an instruction for that agent (e.g. \"keep going\", \"do the first one\", \"now \
commit it\"), call send_to_session with id={} and their instruction written out as a clear prompt.",
            n.session_id
        )),
    }
    if !n.next_steps.is_empty() {
        out.push_str("\nIts next steps, in order: ");
        let steps: Vec<String> = n.next_steps.iter().enumerate().map(|(i, st)| format!("{}. {st}", i + 1)).collect();
        out.push_str(&steps.join(" "));
    }
    out.push_str("\nIf the user is clearly asking about something else, ignore this.");
    out
}

/// "Event: task finished…" with the agent's final reply (capped) and its Next up steps, for the narrator.
fn finished_summary(proj: &str, title: &str, failed: bool, reply: &str, steps: &[String]) -> String {
    let reply = reply.trim();
    let mut body: String = reply.chars().take(REPLY_CAP).collect();
    if reply.chars().count() > REPLY_CAP {
        body.push('…');
    }
    let what = if failed { "task hit an error" } else { "task finished" };
    let mut out = format!("Event: {what} in project {proj}. Task: \"{title}\".\nAgent's final reply:\n{body}");
    if !steps.is_empty() {
        out.push_str("\nNext up steps it proposed, top first:");
        for st in steps.iter().take(3) {
            out.push_str(&format!("\n- {}", st.chars().take(240).collect::<String>()));
        }
    }
    out
}

/// What a pending approval asks, in words: the AskUserQuestion questions with lettered options, or what a tool wants.
/// Returns (for the narrator, zero-token spoken version).
fn describe_approval(tool: &str, input: &Value) -> (String, String) {
    if tool == "AskUserQuestion" {
        let mut text = Vec::new();
        let mut spoken = Vec::new();
        for q in input["questions"].as_array().into_iter().flatten().take(3) {
            let question = q["question"].as_str().unwrap_or("").trim();
            if question.is_empty() {
                continue;
            }
            let opts: Vec<String> = q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| o["label"].as_str())
                .enumerate()
                .map(|(i, label)| format!("{}, {label}", (b'A' + i as u8) as char))
                .collect();
            text.push(format!("Question: \"{question}\" Options: {}", opts.join("; ")));
            spoken.push(if opts.is_empty() { question.to_string() } else { format!("{question} {}.", opts.join(". ")) });
        }
        if !text.is_empty() {
            return (text.join("\n"), spoken.join(" "));
        }
        return ("a question (no text)".into(), "a question waiting for you.".into());
    }
    let detail = ["command", "file_path", "url", "path", "pattern"]
        .iter()
        .find_map(|k| input[*k].as_str())
        .map(|d| d.replace('\n', " ").chars().take(160).collect::<String>());
    match detail {
        Some(d) => (format!("Permission to use {tool}: {d}"), format!("needs permission to use {tool}.")),
        None => (format!("Permission to use {tool}"), format!("needs permission to use {tool}.")),
    }
}

async fn narrate_event(
    s: &AppState,
    raw_summary: &str,
    fallback_text: String,
    priority: &str,
    session_id: Option<String>,
    kind: MissedKind,
    narrated: Option<Narrated>,
) {
    if !s.settings.read().unwrap().talking_enabled {
        return;
    }
    if dnd(s) {
        push_missed(raw_summary.to_string(), kind, narrated.and_then(|n| n.approval_id));
        emit(s, json!({ "type": "talking" }));
        return;
    }
    let pending = PendingNarration {
        at: chrono::Local::now().to_rfc3339(),
        raw_summary: raw_summary.to_string(),
        fallback_text,
        priority: priority.to_string(),
        session_id,
        kind,
        narrated,
    };
    if is_user_voice_busy() {
        push_deferred(pending);
        return;
    }
    deliver_narration(s, pending).await;
}

async fn deliver_narration(s: &AppState, pending: PendingNarration) {
    let _guard = SPEAK_LOCK.lock().await;
    if !s.settings.read().unwrap().talking_enabled {
        return;
    }
    if dnd(s) {
        push_missed(pending.raw_summary, pending.kind, pending.narrated.and_then(|n| n.approval_id));
        emit(s, json!({ "type": "talking" }));
        return;
    }
    if is_user_voice_busy() {
        push_deferred(pending);
        return;
    }
    let ok = speak_locked(
        s,
        SYS_EVENT,
        &pending.raw_summary,
        pending.fallback_text.clone(),
        &pending.priority,
        pending.session_id.clone(),
        pending.narrated.clone(),
        true,
    )
    .await;
    if !ok {
        push_deferred(pending);
    }
}

/// One narration (caller holds `SPEAK_LOCK`): the talking model words it (the template if that fails),
/// then the UI speaks it. Returns `false` if deferred because the user started talking mid-turn.
async fn speak_locked(
    s: &AppState,
    system: &str,
    raw_summary: &str,
    fallback_text: String,
    priority: &str,
    session_id: Option<String>,
    narrated: Option<Narrated>,
    defer_if_busy: bool,
) -> bool {
    let (engine, model) = {
        let st = s.settings.read().unwrap();
        resolve_talking_engine_and_model(s, &st)
    };
    let (spoken, cost_usd, used_cli) = match run_talking_turn(s, &engine, &model, system, raw_summary).await {
        Ok(r) if !r.text.trim().is_empty() => {
            let cost = estimate_cost(&r);
            (r.text.trim().to_string(), cost, Some(r))
        }
        _ => (fallback_text, 0.0, None),
    };
    if defer_if_busy && is_user_voice_busy() {
        return false;
    }
    if let Some(mut n) = narrated {
        n.at = std::time::Instant::now();
        *LAST_NARRATED.lock().unwrap() = Some(n);
    }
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
    true
}

/// A session's Next up steps (its latest finished turn's `<next-steps>`), top first.
fn session_steps(s: &AppState, session: &str) -> Vec<String> {
    let c = s.db.lock().unwrap();
    let Ok(mut st) = c.prepare("SELECT text FROM proposals WHERE session_id = ?1 AND kind = 'step' ORDER BY id LIMIT 3") else {
        return Vec::new();
    };
    st.query_map([session], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
}

fn session_title(s: &AppState, session: &str) -> Option<String> {
    let c = s.db.lock().unwrap();
    c.query_row("SELECT title FROM sessions WHERE id = ?1", [session], |r| r.get(0)).ok()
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
                        let proj = db::non_empty_project(sess["project"].as_str())
                            .map(str::to_string)
                            .or_else(|| {
                                let c = s.db.lock().unwrap();
                                db::resolve_session_project(&c, id)
                            })
                            .unwrap_or_else(|| "General".to_string());
                        let title = sess["title"].as_str().unwrap_or("agent").to_string();
                        let reply = sess["last"].as_str().unwrap_or("").to_string();
                        let failed = status == "error";
                        let fallback = if failed { format!("{proj} hit an error on {title}.") } else { format!("{proj} finished {title}.") };
                        let s2 = s.clone();
                        let sid = id.to_string();
                        tokio::spawn(async move {
                            let steps = if failed { Vec::new() } else { session_steps(&s2, &sid) };
                            let summary = finished_summary(&proj, &title, failed, &reply, &steps);
                            let narrated = Narrated {
                                at: std::time::Instant::now(),
                                session_id: sid.clone(),
                                project: proj,
                                approval_id: None,
                                what: format!("task \"{title}\" {}", if failed { "hit an error" } else { "finished" }),
                                next_steps: steps,
                            };
                            let (prio, kind) = if failed { ("high", MissedKind::Error) } else { ("normal", MissedKind::Finished) };
                            narrate_event(&s2, &summary, fallback, prio, Some(sid), kind, Some(narrated)).await;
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
                            let tool = ap["tool"].as_str().unwrap_or("tool").to_string();
                            let sid = ap["session"].as_str().map(String::from);
                            let proj = db::non_empty_project(ap["project"].as_str())
                                .map(str::to_string)
                                .or_else(|| {
                                    sid.as_deref().and_then(|x| {
                                        let c = s.db.lock().unwrap();
                                        db::resolve_session_project(&c, x)
                                    })
                                })
                                .unwrap_or_else(|| "General".to_string());
                            let (what, spoken) = describe_approval(&tool, &ap["input"]);
                            let fallback = if tool == "AskUserQuestion" { format!("{proj} asks: {spoken}") } else { format!("{proj} {spoken}") };
                            let s2 = s.clone();
                            let apid = id.to_string();
                            tokio::spawn(async move {
                                let title = sid.as_deref().and_then(|x| session_title(&s2, x)).unwrap_or_else(|| "agent".into());
                                let summary = format!(
                                    "Event: the agent in project {proj} (task \"{title}\") is waiting for your decision.\n{what}"
                                );
                                let narrated = sid.clone().map(|session_id| Narrated {
                                    at: std::time::Instant::now(),
                                    session_id,
                                    project: proj.clone(),
                                    approval_id: Some(apid),
                                    what,
                                    next_steps: Vec::new(),
                                });
                                narrate_event(&s2, &summary, fallback, "high", sid, MissedKind::Waiting, narrated).await;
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
                            narrate_event(&s2, &summary, fallback, "normal", None, MissedKind::Other, None).await;
                        });
                    }
                }
                "reminder" => {
                    let title = msg["task"]["title"].as_str().unwrap_or("reminder");
                    let summary = format!("Event: task reminder due: {title}.");
                    let fallback = format!("Reminder: {title}.");
                    let s2 = s.clone();
                    tokio::spawn(async move {
                        narrate_event(&s2, &summary, fallback, "high", None, MissedKind::Other, None).await;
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
    fn talking_memories_block_is_global_plus_focused_project() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        db::ensure_memories_table(&c).unwrap();
        let now = "2026-11-23T00:00:00Z";
        db::upsert_memory(&c, "editor", "VS Code", "user", None, None, now).unwrap();
        db::upsert_memory(&c, "stack", "Rust + React", "project", Some("Relie"), None, now).unwrap();
        db::upsert_memory(&c, "db", "Postgres", "project", Some("Other"), None, now).unwrap();

        let global = memories_block(&c, None);
        assert!(global.contains("editor: VS Code"));
        assert!(!global.contains("Rust + React") && !global.contains("Postgres"));

        let focused = memories_block(&c, Some("Relie"));
        assert!(focused.contains("editor: VS Code") && focused.contains("stack: Rust + React"));
        assert!(!focused.contains("Postgres"));
        assert!(focused.find("stack").unwrap() < focused.find("editor").unwrap(), "project memories come first");
        assert!(focused.len() <= MEMORIES_MAX_CHARS);

        let prompt = system_prompt_with(&focused);
        assert!(prompt.starts_with(SYS_ASK_STREAM) && prompt.ends_with(&focused));
        assert_eq!(system_prompt_with(""), SYS_ASK_STREAM);
    }

    #[test]
    fn talking_focused_project_is_trimmed_and_clearable() {
        set_focused_project(Some("  Relie "));
        assert_eq!(focused_project().as_deref(), Some("Relie"));
        set_focused_project(Some("   "));
        assert_eq!(focused_project(), None);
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
        let deltas = ["Two sessions are run", "ning. One is waiting ", "for you."];
        assert_eq!(emitted(false, &deltas), ["Two sessions are running.", "One is waiting for you."]);
        assert_eq!(emitted(true, &deltas), ["Two sessions are running. One is waiting for you."]);
        assert_eq!(emitted(true, &["All quiet.", " Nothing is running."]), ["All quiet. Nothing is running."]);
    }

    #[test]
    fn finished_summary_carries_the_full_reply_and_top_next_steps() {
        let reply = format!("Added the DND toggle. {}", "x".repeat(3000));
        let steps: Vec<String> = ["Ship it", "Write docs", "Add telemetry", "Fourth"].iter().map(|s| s.to_string()).collect();
        let s = finished_summary("Relie", "DND", false, &reply, &steps);
        assert!(s.starts_with("Event: task finished in project Relie. Task: \"DND\"."));
        assert!(s.contains("Added the DND toggle."), "keeps the start of the reply, not just its tail");
        assert!(s.contains('…'), "a long reply is capped");
        assert!(s.contains("- Ship it") && s.contains("- Add telemetry") && !s.contains("Fourth"));
        assert!(s.len() < REPLY_CAP + 400);
        let e = finished_summary("Relie", "DND", true, "boom", &[]);
        assert!(e.contains("task hit an error") && !e.contains("Next up"));
    }

    #[test]
    fn approval_questions_are_read_with_lettered_options() {
        let input = json!({ "questions": [{ "question": "Which db?", "options": [{ "label": "Postgres" }, { "label": "SQLite" }] }] });
        let (what, spoken) = describe_approval("AskUserQuestion", &input);
        assert_eq!(what, "Question: \"Which db?\" Options: A, Postgres; B, SQLite");
        assert_eq!(spoken, "Which db? A, Postgres. B, SQLite.");
        let (what, spoken) = describe_approval("Bash", &json!({ "command": "git push" }));
        assert_eq!((what.as_str(), spoken.as_str()), ("Permission to use Bash: git push", "needs permission to use Bash."));
    }

    #[test]
    fn followup_context_routes_replies_to_the_narrated_session() {
        let mut n = Narrated {
            at: std::time::Instant::now(),
            session_id: "sess-1".into(),
            project: "Relie".into(),
            approval_id: Some("ap-3".into()),
            what: "Question: \"Which db?\" Options: A, Postgres; B, SQLite".into(),
            next_steps: vec![],
        };
        let ctx = followup_context(&n, 5);
        assert!(ctx.contains("answer_approval with id=ap-3") && ctx.contains("Which db?"));
        n.approval_id = None;
        n.next_steps = vec!["Ship it".into()];
        let ctx = followup_context(&n, 5);
        assert!(ctx.contains("send_to_session with id=sess-1") && ctx.contains("1. Ship it"));
    }

    #[test]
    fn digest_fallback_leads_with_what_needs_the_user() {
        let m = |kind| Missed { at: String::new(), summary: String::new(), kind, approval_id: None };
        assert_eq!(digest_fallback(&[]), "Nothing happened while you were away.");
        assert_eq!(digest_fallback(&[m(MissedKind::Finished)]), "While you were away, 1 task finished.");
        let all = [m(MissedKind::Finished), m(MissedKind::Finished), m(MissedKind::Waiting), m(MissedKind::Error)];
        assert_eq!(
            digest_fallback(&all),
            "While you were away, 1 agent is waiting on you, 1 task hit an error and 2 tasks finished."
        );
    }

    #[test]
    fn cost_estimate_handles_claude_actual_and_agy_tokens() {
        let claude = infra_voice::CliReply { cost_usd: Some(0.00013), ..Default::default() };
        assert!((estimate_cost(&claude) - 0.00013).abs() < 1e-9);
        let agy = infra_voice::CliReply { input_tokens: 10_000, cache_read_tokens: 7_000, output_tokens: 100, ..Default::default() };
        let c = estimate_cost(&agy);
        assert!(c > 0.0 && c < 0.01);
    }

    #[test]
    fn compaction_digest_includes_recent_voice_turns_and_events() {
        let mut st = TalkingState::default();
        assert_eq!(compaction_digest_from(&st), "");
        st.voice_turns.push_back(("What is running?".into(), "Two sessions are active.".into()));
        st.history.push_back(SpokenEntry {
            id: "spk-1".into(),
            at: "now".into(),
            source: "event".into(),
            text: "Project Relie finished.".into(),
            priority: "normal".into(),
            engine: "claude".into(),
            model: "haiku".into(),
            cost_usd: 0.0,
            action_taken: None,
            session_id: Some("sess-1".into()),
        });
        let digest = compaction_digest_from(&st);
        assert!(digest.contains("- User: What is running?"));
        assert!(digest.contains("- Assistant: Two sessions are active."));
        assert!(digest.contains("- Event (event): Project Relie finished."));
    }

    #[tokio::test]
    async fn compact_snapshot_excludes_loose_and_resolves_projects() {
        let ws = std::env::temp_dir().join(format!("relie-talk-snap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let db = crate::infra::db::open(&ws).unwrap();
        let s = AppState {
            ws: ws.clone(),
            db: std::sync::Arc::new(std::sync::Mutex::new(db)),
            procs: Default::default(),
            events: tokio::sync::broadcast::channel(8).0,
            sse: Default::default(),
            mcp: Default::default(),
            port: 0,
            token: "t".into(),
            settings: Default::default(),
            approvals: Default::default(),
            queues: Default::default(),
            activity: Default::default(),
        };

        {
            let c = s.db.lock().unwrap();
            let _loose = db::loose_group(&c, Some("Alpha"), "now").unwrap();
            let g_alpha = db::add_goal(&c, Some("Alpha"), "Real Alpha Goal", "", "", "now").unwrap();
            let g_empty = db::add_goal(&c, Some(""), "Empty Proj Goal", "", "", "now").unwrap();
            let _g_none = db::add_goal(&c, None, "Unassigned Goal", "", "", "now").unwrap();

            db::add_link(&c, "gamma-repo", r"C:\repos\gamma", "now").unwrap();
            db::tag_project_item(&c, "link", "gamma-repo", Some("Gamma")).unwrap();

            // Session with NULL project inheriting from goal_id -> Alpha
            db::create_session(&c, "sess-a", "Alpha Sess", "claude", None, "now").unwrap();
            db::set_lineage(&c, "sess-a", Some(g_alpha), None, 0).unwrap();

            // Session with empty project resolving via dirs -> project_items -> Gamma (and resolving g_empty too)
            db::create_session(&c, "sess-g", "Gamma Sess", "claude", Some(""), "now").unwrap();
            db::set_lineage(&c, "sess-g", Some(g_empty), None, 0).unwrap();
            db::set_dirs(&c, "sess-g", &[r"C:\repos\gamma".to_string()]).unwrap();

            // Session with no project, no goal, no dirs -> General
            db::create_session(&c, "sess-z", "Fallback Sess", "claude", None, "now").unwrap();
        }

        let s1 = s.clone();
        let p1 = tokio::spawn(async move { super::super::approvals::ask(&s1, "sess-a", "Bash", json!({})).await });
        while s.approvals.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }

        let snap = compact_snapshot(&s);
        assert!(snap.contains("open_goals: 3\n"), "Loose group must be excluded from open_goals count: {snap}");
        assert!(!snap.contains("\"Loose\""), "Loose group must be excluded from open_goals list: {snap}");
        assert!(snap.contains("p:Alpha \"Real Alpha Goal\""), "Alpha goal: {snap}");
        assert!(snap.contains("p:Gamma \"Empty Proj Goal\""), "Empty goal resolved via session dirs/project_items: {snap}");
        assert!(snap.contains("p:General \"Unassigned Goal\""), "Unassigned goal falls back to General: {snap}");
        assert!(snap.contains("sess-a [idle] p:Alpha \"Alpha Sess\""), "Session resolved via goal_id: {snap}");
        assert!(snap.contains("sess-g [idle] p:Gamma \"Gamma Sess\""), "Empty session resolved via project_items: {snap}");
        assert!(snap.contains("sess-z [idle] p:General \"Fallback Sess\""), "Unassigned session falls back to General: {snap}");
        assert!(snap.contains("tool=Bash p:Alpha session=sess-a"), "Approval resolved via session/goal_id: {snap}");

        p1.abort();
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn voice_activity_tracks_client_state_duck_and_ask_guard() {
        let ws = std::env::temp_dir().join(format!("relie-talk-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let db = crate::infra::db::open(&ws).unwrap();
        let s = AppState {
            ws: ws.clone(),
            db: std::sync::Arc::new(std::sync::Mutex::new(db)),
            procs: Default::default(),
            events: tokio::sync::broadcast::channel(8).0,
            sse: Default::default(),
            mcp: Default::default(),
            port: 0,
            token: "t".into(),
            settings: Default::default(),
            approvals: Default::default(),
            queues: Default::default(),
            activity: Default::default(),
        };

        // Reset shared static state before assertions.
        s.settings.write().unwrap().talking_enabled = true;
        set_client_voice_state(&s, "idle");
        set_duck_active(&s, false);
        DEFERRED.lock().unwrap().clear();
        assert!(!is_user_voice_busy());

        set_client_voice_state(&s, "listening");
        assert!(is_user_voice_busy(), "listening must mark voice busy");

        // Narrating while busy defers instead of emitting immediately.
        narrate_event(&s, "Event: test", "Test finished.".into(), "normal", None, MissedKind::Finished, None).await;
        assert_eq!(DEFERRED.lock().unwrap().len(), 1);

        set_client_voice_state(&s, "idle");
        assert!(!is_user_voice_busy());

        set_duck_active(&s, true);
        assert!(is_user_voice_busy(), "duck_active must mark voice busy");
        set_duck_active(&s, false);
        assert!(!is_user_voice_busy());

        {
            let _g = AskGuard::enter(&s);
            assert!(is_user_voice_busy(), "AskGuard must mark voice busy");
        }
        assert!(!is_user_voice_busy());

        DEFERRED.lock().unwrap().clear();
        let _ = std::fs::remove_dir_all(&ws);
    }
}
