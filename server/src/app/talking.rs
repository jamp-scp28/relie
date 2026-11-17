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
    let approvals_list = super::approvals::list(s);
    let clock_desc = super::clock::describe(&super::clock::get(s));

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
duck_audio, plus one `plugin_<name>` tool per Relie plugin tool (music playback, Jira, documents...). A plugin tool's \
description is its usage; pass its command-line arguments as `args`. Call a tool when the user asks you to act or to see \
something the state doesn't show. You may say one short phrase before a tool call (e.g. \"On it.\"); after it, say \
briefly what happened, or that it failed and why. Never read raw JSON or IDs aloud unless asked.";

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
    let mut convo = Convo::new(wire, endpoint, label, SYS_ASK_STREAM, user_prompt, tools);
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
            let brief = match (&res, c.args.get("args").and_then(Value::as_array)) {
                (_, Some(a)) => format!("{} {}", c.name, a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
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
    let mut actions: Vec<String> = Vec::new();
    let api = match engine.as_str() {
        "gemini" => Some((Wire::Gemini, "", "Gemini")),
        "groq" => Some((Wire::OpenAi, infra_voice::GROQ_CHAT_URL, "Groq")),
        "openai" => Some((Wire::OpenAi, infra_voice::OPENAI_CHAT_URL, "OpenAI")),
        "anthropic" => Some((Wire::Anthropic, infra_voice::ANTHROPIC_MESSAGES_URL, "Anthropic")),
        _ => None,
    };
    let cli_res = match (api, engine.as_str()) {
        (Some((wire, endpoint, label)), _) => match infra_voice::resolve_api_key(&s.ws, &engine) {
            Some((key, _)) => api_turn(s, wire, endpoint, label, &key, &model, &user_prompt, &mut on_delta, &mut actions).await,
            None => Err(format!("{label} API key not configured for Talking Agent")),
        },
        (None, "claude") => {
            infra_voice::talk_claude_stream(&model, SYS_ASK_STREAM, &user_prompt, s.port, &s.token, &mut on_delta).await
        }
        (None, "agy") => infra_voice::talk_agy_stream(&model, SYS_ASK_STREAM, &user_prompt, s.port, &s.token, &mut on_delta).await,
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
    emit(s, json!({ "type": "talking" }));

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

/// Gets the talking engine ready before the user finishes speaking. Only agy has something to warm up.
pub fn warm(s: &AppState) {
    let (engine, model) = {
        let st = s.settings.read().unwrap();
        resolve_talking_engine_and_model(s, &st)
    };
    if engine == "agy" {
        tokio::spawn(infra_voice::warm_agy_talker(model, SYS_ASK_STREAM.to_string(), s.port, s.token.to_string()));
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
    fn cost_estimate_handles_claude_actual_and_agy_tokens() {
        let claude = infra_voice::CliReply { cost_usd: Some(0.00013), ..Default::default() };
        assert!((estimate_cost(&claude) - 0.00013).abs() < 1e-9);
        let agy = infra_voice::CliReply { input_tokens: 10_000, cache_read_tokens: 7_000, output_tokens: 100, ..Default::default() };
        let c = estimate_cost(&agy);
        assert!(c > 0.0 && c < 0.01);
    }
}
