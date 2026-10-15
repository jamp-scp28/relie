//! Agent sessions: many can run at once, each keeps its CLI conversation so it can take follow-up orders,
//! and every status change / progress line is broadcast as an event for the Office view.
use super::{e500, emit, packs, AppState, Error, Result};
use crate::domain::agents::{mentions, parse_agy_event, parse_claude_event, prompt_for, service_alias, services_mentioned};
use crate::infra::{cli, db};
use serde_json::{json, Value};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    sync::oneshot,
};

/// Discovers MCP servers in the background (startup isn't blocked by their health checks), and re-lists them
/// every 10 min, adding only: a claude.ai connector can miss one listing, and newly added servers appear.
pub fn watch_mcp(s: AppState) {
    tokio::spawn(async move {
        loop {
            let found = cli::discover_mcp().await;
            {
                let mut all = s.mcp.write().unwrap();
                let new: Vec<String> = found.into_iter().filter(|f| !all.contains(f)).collect();
                if !new.is_empty() {
                    all.extend(new);
                    println!("[relie] MCP servers for claude agents: {}", all.join(", "));
                }
            }
            tokio::time::sleep(Duration::from_secs(600)).await;
        }
    });
}

/// MCP servers plus Relie's own services, everything an @mention can grant.
pub fn available_services(s: &AppState) -> Vec<String> {
    let mut v = s.mcp.read().unwrap().clone();
    for b in packs::mentions(s) {
        if !v.iter().any(|m| *m == b) {
            v.push(b);
        }
    }
    v
}

fn emit_session(s: &AppState, id: &str) {
    let session = db::get_session(&s.db.lock().unwrap(), id).ok().flatten();
    if let Some(session) = session {
        emit(s, json!({ "type": "session", "session": session }));
    }
}

/// Open sessions (the Office), or closed ones (History) when `closed`, optionally searched.
pub fn list(s: &AppState, closed: bool, q: Option<&str>) -> Result<Value> {
    let c = s.db.lock().unwrap();
    Ok(json!({ "sessions": db::list_sessions(&c, !closed, q, 200).map_err(e500)? }))
}

pub fn get(s: &AppState, id: &str) -> Result<Value> {
    let c = s.db.lock().unwrap();
    let session = db::get_session(&c, id).map_err(e500)?.ok_or_else(|| Error::NotFound("No such session".into()))?;
    Ok(json!({ "session": session, "turns": db::get_turns(&c, id).map_err(e500)? }))
}

/// Hires a new agent for `prompt` (engine: claude by default, or agy).
pub async fn create(s: &AppState, prompt: String, engine: Option<String>) -> Result<Value> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let engine = engine.or_else(|| std::env::var("RELIE_ENGINE").ok()).unwrap_or_else(|| "claude".into());
    if prompt.trim().is_empty() {
        return Err(Error::Bad("Prompt is required".into()));
    }
    if cli::engine_cmd(&engine, "", None, &[], &cli::Grants::default()).is_none() {
        return Err(Error::Bad(format!("Unknown engine \"{engine}\"")));
    }
    let now = chrono::Utc::now();
    let id = format!("sess-{}-{}", now.timestamp_millis(), SEQ.fetch_add(1, Ordering::Relaxed) % 1000);
    let title: String = prompt.trim().chars().take(120).collect();
    db::create_session(&s.db.lock().unwrap(), &id, &title, &engine, &now.to_rfc3339()).map_err(e500)?;
    start_turn(s, &id, prompt).await?;
    get(s, &id)
}

/// More orders for an existing session (also reopens a closed one).
pub async fn send(s: &AppState, id: &str, prompt: String) -> Result<Value> {
    if prompt.trim().is_empty() {
        return Err(Error::Bad("Prompt is required".into()));
    }
    start_turn(s, id, prompt).await?;
    get(s, id)
}

/// Cancel the current turn; the session stays open for more orders.
pub fn stop(s: &AppState, id: &str) {
    signal_stop(s, id);
}

/// Terminate: cancel any running turn and archive the session (moves to History).
pub fn close(s: &AppState, id: &str) {
    signal_stop(s, id);
    let _ = db::set_status(&s.db.lock().unwrap(), id, "closed", &chrono::Utc::now().to_rfc3339());
    emit_session(s, id);
}

fn signal_stop(s: &AppState, id: &str) {
    // The entry stays until the turn's task finishes, so no new turn can start mid-teardown.
    if let Some(tx) = s.procs.lock().unwrap().get_mut(id).and_then(Option::take) {
        let _ = tx.send(());
    }
}

// ---------- running a turn ----------
/// MCP servers are listed at startup, so one added later (`claude mcp add ...`) is unknown. An @name that matches
/// no link and no known service re-lists them once before the turn, so "@drive" works without restarting Relie.
async fn refresh_mcp_for(s: &AppState, names: &[String]) {
    let linked = db::links_named(&s.db.lock().unwrap(), names).unwrap_or_default();
    let known = available_services(s);
    let unknown = names
        .iter()
        .any(|n| !linked.iter().any(|(l, _)| l == n) && services_mentioned(std::slice::from_ref(n), &known).is_empty());
    if unknown {
        // Add, never drop: claude.ai connectors sometimes miss a listing, and an allow rule for an absent server is inert.
        let found = cli::discover_mcp().await;
        let mut mcp = s.mcp.write().unwrap();
        for f in found {
            if !mcp.contains(&f) {
                mcp.push(f);
            }
        }
    }
}

async fn start_turn(s: &AppState, id: &str, prompt: String) -> Result<()> {
    let names = mentions(&prompt);
    refresh_mcp_for(s, &names).await;
    let (meta, linked) = {
        let c = s.db.lock().unwrap();
        let meta = db::session_meta(&c, id).map_err(|_| Error::NotFound("No such session".into()))?;
        (meta, db::links_named(&c, &names).map_err(e500)?)
    };
    let db::SessionMeta { engine, cli_id, mut dirs, mcp: mut services } = meta;
    // @mentioned folders and services join this session for good (follow-ups keep access); nothing else is allowed.
    for (_, path) in &linked {
        if !dirs.contains(path) {
            dirs.push(path.clone());
        }
    }
    let new_services: Vec<String> =
        services_mentioned(&names, &available_services(s)).into_iter().filter(|m| !services.contains(m)).collect();
    services.extend(new_services.iter().cloned());

    let mut note = String::new();
    if !linked.is_empty() {
        let list: Vec<String> = linked.iter().map(|(n, p)| format!("- @{n}: {p}")).collect();
        note += &format!("\n\nLinked folders for this task (you may read and edit them):\n{}", list.join("\n"));
    }
    if !new_services.is_empty() {
        let list: Vec<String> = new_services.iter().map(|m| format!("@{}", service_alias(m))).collect();
        note += &format!("\n\nConnected services you may use for this task: {}.", list.join(", "));
    }
    // First turn gets the workspace briefing; follow-ups resume the CLI conversation, which already has it.
    let packs = crate::infra::packs::scan(&s.ws);
    let full = if cli_id.is_some() {
        format!("{prompt}{note}")
    } else {
        prompt_for(&s.ws, &packs::briefing(&packs, &services), &format!("{prompt}{note}"))
    };
    let mcp: Vec<String> = services.iter().filter(|m| s.mcp.read().unwrap().contains(m)).cloned().collect();
    let tools = packs::allowed_tools(&packs, &services);
    let (bin, args) = cli::engine_cmd(&engine, &full, cli_id.as_deref(), &dirs, &cli::Grants { mcp, tools, read: packs::read_dirs(&packs) })
        .ok_or_else(|| Error::Bad("Unknown engine".into()))?;

    let (cancel_tx, cancel_rx) = oneshot::channel();
    {
        let mut procs = s.procs.lock().unwrap();
        if procs.contains_key(id) {
            return Err(Error::Conflict("This agent is still working; stop it or wait".into()));
        }
        procs.insert(id.to_string(), Some(cancel_tx));
    }
    {
        let now = chrono::Utc::now().to_rfc3339();
        let c = s.db.lock().unwrap();
        db::add_turn(&c, id, "user", &prompt, &now).map_err(e500)?;
        db::set_dirs(&c, id, &dirs).map_err(e500)?;
        db::set_mcp(&c, id, &services).map_err(e500)?;
        db::set_status(&c, id, "running", &now).map_err(e500)?;
    }
    emit_session(s, id);
    println!("[relie] {id} ({engine}) ← {prompt:?}");

    // the git tool only works in the folders this agent was given: hand it exactly those.
    let links_env = db::links_json_for(&s.db.lock().unwrap(), &dirs).map_err(e500)?;
    let (s, id) = (s.clone(), id.to_string());
    tokio::spawn(async move {
        let timeout = Duration::from_millis(
            std::env::var("RELIE_TIMEOUT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(10 * 60 * 1000),
        );
        // Dropping the drive future (timeout/stop) drops the child, and kill_on_drop ends the CLI.
        let outcome = tokio::select! {
            r = tokio::time::timeout(timeout, drive(&s, &id, &engine, &bin, args, &links_env)) =>
                r.unwrap_or_else(|_| Err(format!("Timed out after {} min", timeout.as_secs() / 60))),
            _ = cancel_rx => Err("Stopped".into()),
        };

        let now = chrono::Utc::now().to_rfc3339();
        {
            let mut c = s.db.lock().unwrap();
            let (role, text, status) = match &outcome {
                Ok(out) => ("agent", out.as_str(), "idle"),
                Err(e) => ("error", e.as_str(), "error"),
            };
            let saved = db::add_turn(&c, &id, role, text, &now).and_then(|_| db::set_status(&c, &id, status, &now));
            if let Err(e) = saved {
                eprintln!("[relie] failed to save turn for {id}: {e}");
            }
            // The agent may have filed new PDFs.
            if let Err(e) = db::rescan_library(&mut c, &s.ws) {
                eprintln!("[relie] library rescan failed: {e}");
            }
        }
        s.procs.lock().unwrap().remove(&id);
        println!("[relie] {id} → {}", if outcome.is_ok() { "done" } else { "error" });
        emit_session(&s, &id);
    });
    Ok(())
}

async fn drive(s: &AppState, id: &str, engine: &str, bin: &str, args: Vec<String>, links_env: &str) -> std::result::Result<String, String> {
    let mut child = cli::spawn(bin, args, links_env, &s.ws, s.port, &s.token)?;

    let mut stderr = child.stderr.take().unwrap();
    let stderr_task = tokio::spawn(async move {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s).await;
        s
    });

    let parse = if engine == "claude" { parse_claude_event } else { parse_agy_event };
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let (mut result, mut error) = (None, None);
    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        let ev = parse(&line);
        if let Some(cli) = &ev.cli_id {
            // Saved right away so even a stopped/timed-out turn can be resumed.
            let _ = db::set_cli_id(&s.db.lock().unwrap(), id, cli);
        }
        if ev.result.is_some() {
            result = ev.result;
        }
        if ev.error.is_some() {
            error = ev.error;
        }
        if let Some(text) = ev.log.filter(|t| !t.is_empty()) {
            emit(s, json!({ "type": "log", "session": id, "text": text }));
        }
    }

    let status = child.wait().await.map_err(|e| e.to_string())?;
    let stderr = stderr_task.await.unwrap_or_default();
    if let Some(e) = error {
        return Err(e);
    }
    if !status.success() {
        return Err(if stderr.trim().is_empty() { format!("Exited with {status}") } else { stderr.trim().to_string() });
    }
    result.map(|r| r.trim().to_string()).ok_or_else(|| "Agent finished without a result".into())
}

// ---------- handlers ----------
