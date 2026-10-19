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
        if !v.contains(&b) {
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

/// GET /projects: names for the p:Name picker (tags already used, library project folders) and
/// `items`, every link / library item filed under a project. Names: only ones a p: tag can carry (no spaces),
/// case-insensitively unique.
pub fn projects(s: &AppState) -> Result<Value> {
    let (mut names, items, meta_rows) = {
        let c = s.db.lock().unwrap();
        let v = db::list_projects(&c).map_err(e500)?;
        let items = db::list_project_items(&c).map_err(e500)?;
        let meta = db::list_project_meta(&c).map_err(e500)?;
        (v, items, meta)
    };
    if let Ok(dir) = std::fs::read_dir(s.ws.join("library")) {
        names.extend(dir.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n != "Learn"));
    }
    names.retain(|n| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_'));
    names.sort_by_key(|a| a.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

    let find_meta = |name: &str| meta_rows.iter().find(|m| m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)));
    let mut active = Vec::new();
    let mut archived = Vec::new();
    for n in &names {
        if find_meta(n).and_then(|m| m["archived"].as_bool()).unwrap_or(false) {
            archived.push(n.clone());
        } else {
            active.push(n.clone());
        }
    }
    let services: Vec<_> = available_services(s)
        .into_iter()
        .map(|srv| json!({ "server": srv, "alias": crate::domain::agents::service_alias(&srv) }))
        .collect();
    Ok(json!({ "projects": active, "archived": archived, "meta": meta_rows, "items": items, "services": services }))
}

/// Creates or updates a project's metadata (category, archived state, tools its tasks get).
pub fn update_project(s: &AppState, name: &str, category: Option<&str>, archived: Option<bool>, tools: Option<Vec<String>>) -> Result<Value> {
    let name = name.trim().trim_start_matches("p:");
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
        return Err(Error::Bad("Project: letters, digits, - or _ (it's used as p:Name in prompts)".into()));
    }
    if name.eq_ignore_ascii_case("general") && archived == Some(true) {
        return Err(Error::Bad("General cannot be archived".into()));
    }
    if let Some(t) = &tools {
        let known = available_services(s);
        if let Some(bad) = t.iter().find(|x| !known.contains(x)) {
            return Err(Error::Bad(format!("Unknown service: {bad}")));
        }
    }
    let cat = category.map(str::trim);
    let now = chrono::Utc::now().to_rfc3339();
    {
        let c = s.db.lock().unwrap();
        db::set_project_meta(&c, name, cat, archived, &now).map_err(e500)?;
        if let Some(t) = &tools {
            db::set_project_tools(&c, name, t, &now).map_err(e500)?;
        }
    }
    emit(s, json!({ "type": "projects" }));
    projects(s)
}

/// Files a linked folder (kind "link", ref = its name), a library file/folder (kind "library", ref = its path) or
/// a session (kind "session", ref = its id) under `project`; an empty project takes it out.
pub fn tag(s: &AppState, kind: &str, rf: &str, project: &str) -> Result<Value> {
    let project = project.trim().trim_start_matches("p:");
    if !project.is_empty() && !project.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
        return Err(Error::Bad("Project: letters, digits, - or _ (it's used as p:Name in prompts)".into()));
    }
    let rf = rf.trim().trim_matches('/');
    let c = s.db.lock().unwrap();
    let project_opt = Some(project).filter(|p| !p.is_empty());
    if kind == "session" {
        if !db::set_session_project(&c, rf, project_opt).map_err(e500)? {
            return Err(Error::NotFound(format!("No session \"{rf}\"")));
        }
        drop(c);
        emit_session(s, rf);
        return Ok(json!({ "kind": kind, "ref": rf, "project": project }));
    }
    match kind {
        "link" if db::get_link(&c, rf).map_err(e500)?.is_some() => {}
        "library" if crate::domain::paths::inside(&s.ws.join("library"), rf).map_err(Error::Bad)?.exists() => {}
        "link" | "library" => return Err(Error::NotFound(format!("No {kind} \"{rf}\""))),
        _ => return Err(Error::Bad("kind must be link, library or session".into())),
    }
    db::tag_project_item(&c, kind, rf, project_opt).map_err(e500)?;
    drop(c);
    emit(s, json!({ "type": "projects" }));
    Ok(json!({ "kind": kind, "ref": rf, "project": project }))
}

/// Hires a new agent for `prompt` (engine: claude by default, or agy).
pub async fn create(s: &AppState, prompt: String, engine: Option<String>, explicit_proj: Option<String>) -> Result<Value> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let engine = engine.unwrap_or_else(|| s.settings.read().unwrap().engine.clone());
    if prompt.trim().is_empty() {
        return Err(Error::Bad("Prompt is required".into()));
    }
    if cli::engine_cmd(&engine, "", None, &[], &cli::Grants::default(), None, None).is_none() {
        return Err(Error::Bad(format!("Unknown engine \"{engine}\"")));
    }
    let (parsed_proj, clean_prompt) = crate::domain::agents::extract_project(&prompt);
    let project = explicit_proj.filter(|p| !p.trim().is_empty()).or(parsed_proj);
    let run_prompt = if !clean_prompt.trim().is_empty() { clean_prompt } else { prompt.clone() };

    let now = chrono::Utc::now();
    let id = format!("sess-{}-{}", now.timestamp_millis(), SEQ.fetch_add(1, Ordering::Relaxed) % 1000);
    let title: String = run_prompt.trim().chars().take(120).collect();
    {
        let c = s.db.lock().unwrap();
        db::create_session(&c, &id, &title, &engine, project.as_deref(), &now.to_rfc3339()).map_err(e500)?;
        if let Some(ref p) = project {
            if !p.eq_ignore_ascii_case("general") {
                let _ = db::set_project_meta(&c, p, None, Some(false), &now.to_rfc3339());
            }
        }
    }
    if project.is_some() {
        emit(s, json!({ "type": "projects" }));
    }
    start_turn(s, &id, run_prompt).await?;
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
    let (meta, mut linked) = {
        let c = s.db.lock().unwrap();
        let meta = db::session_meta(&c, id).map_err(|_| Error::NotFound("No such session".into()))?;
        (meta, db::links_named(&c, &names).map_err(e500)?)
    };
    let db::SessionMeta { engine, cli_id, project, mut dirs, mcp: mut services, permission_mode } = meta;
    // A project's linked folders and tools come with it, as if @mentioned (tagging one is the grant); its library items are pointed to.
    let mut proj_files = Vec::new();
    let mut proj_tools = Vec::new();
    if let Some(ref p) = project {
        let known = available_services(s);
        let c = s.db.lock().unwrap();
        let (links, files): (Vec<_>, Vec<_>) = db::project_items_of(&c, p).map_err(e500)?.into_iter().partition(|(k, _)| k == "link");
        proj_tools = db::project_tools(&c, p).map_err(e500)?.into_iter().filter(|t| known.contains(t)).collect();
        let names: Vec<String> = links.into_iter().map(|(_, n)| n).collect();
        for l in db::links_named(&c, &names).map_err(e500)? {
            if !dirs.contains(&l.1) && !linked.contains(&l) {
                linked.push(l);
            }
        }
        proj_files = files.into_iter().map(|(_, f)| format!("library/{f}")).collect();
    }
    // @mentioned folders and services join this session for good (follow-ups keep access); nothing else is allowed.
    for (_, path) in &linked {
        if !dirs.contains(path) {
            dirs.push(path.clone());
        }
    }
    let mut new_services: Vec<String> = services_mentioned(&names, &available_services(s));
    for t in proj_tools {
        if !new_services.contains(&t) {
            new_services.push(t);
        }
    }
    new_services.retain(|m| !services.contains(m));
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
    if let Some(ref proj) = project {
        note += &format!("\n\nProject context: This task is assigned to project \"{proj}\".");
        if s.ws.join("library").join(proj).is_dir() {
            note += &format!(" You can consult its project documentation at library/{proj}/README.md.");
        }
        if !proj_files.is_empty() {
            // ponytail: the first 50; a project with more should get a library folder + wiki instead
            let more = if proj_files.len() > 50 { format!(" (and {} more)", proj_files.len() - 50) } else { String::new() };
            note += &format!(" Files and folders filed under it: {}{more}.", proj_files[..proj_files.len().min(50)].join(", "));
        }
    }

    // Handoff file: where the work on this project (or the first linked folder) left off. A new session gets it on
    // its first turn and keeps it current, so the next conversation can pick up from there.
    let handoff_key = project.clone().or_else(|| linked.first().map(|(n, _)| n.clone()));
    if let (Some(key), None) = (&handoff_key, &cli_id) {
        let rel = format!("next/{key}.md");
        note += &format!(
            "\n\nHandoff: {rel} in the workspace says where the work on \"{key}\" left off. When you finish this task \
             (and after each later order), rewrite it in under 20 lines: \"## Last done (YYYY-MM-DD)\" with 1-3 lines of \
             what you did, \"## Next\" as a short checklist of the next concrete steps, optionally \"## Notes\" for \
             decisions or blockers worth remembering. Replace, don't append: it's a snapshot, not a log."
        );
        if let Ok(text) = std::fs::read_to_string(s.ws.join(&rel)) {
            let text: String = text.chars().take(4000).collect();
            note += &format!("\nCurrent {rel}:\n{text}");
        }
    }

    // /compact asks the CLI to summarize its own conversation: it goes through as typed, with nothing appended.
    let compact = prompt.trim_start().starts_with("/compact");
    if compact && (engine != "claude" || cli_id.is_none()) {
        return Err(Error::Bad("Only a claude agent with a conversation can be compacted".into()));
    }

    // First turn gets the workspace briefing; follow-ups resume the CLI conversation, which already has it.
    let packs = crate::infra::packs::scan(&s.ws);
    let full = if compact {
        prompt.trim().to_string()
    } else if cli_id.is_some() {
        format!("{prompt}{note}")
    } else {
        prompt_for(&s.ws, &packs::briefing(&packs, &services), &format!("{prompt}{note}"))
    };
    let mcp: Vec<String> = services.iter().filter(|m| s.mcp.read().unwrap().contains(m)).cloned().collect();
    let tools = packs::allowed_tools(&packs, &services);
    let (default_perm, model) = {
        let st = s.settings.read().unwrap();
        (st.permission_mode.clone(), st.model_for(&engine).map(String::from))
    };
    let perm = permission_mode.as_deref().unwrap_or(&default_perm);
    let (bin, args) = cli::engine_cmd(
        &engine,
        &full,
        cli_id.as_deref(),
        &dirs,
        &cli::Grants { mcp, tools, read: packs::read_dirs(&packs), ask: Some(ask_config(s, id)) },
        Some(perm),
        model.as_deref(),
    )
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
    let tag = model.as_deref().map(|m| format!("{engine}/{m}")).unwrap_or_else(|| engine.clone());
    println!("[relie] {id} ({tag}) ← {prompt:?}");

    // the git tool only works in the folders this agent was given: hand it exactly those.
    let links_env = db::links_json_for(&s.db.lock().unwrap(), &dirs).map_err(e500)?;
    let (s, id) = (s.clone(), id.to_string());
    tokio::spawn(async move {
        // An idle limit, not a turn limit: long turns run as long as the agent keeps working (drive).
        let idle = Duration::from_secs(s.settings.read().unwrap().agent_timeout_min as u64 * 60);
        // Dropping the drive future (idle/stop) drops the child, and kill_on_drop ends the CLI.
        let outcome = tokio::select! {
            r = drive(&s, &id, &engine, &bin, args, &links_env, idle) => r,
            _ = cancel_rx => Err("Stopped".into()),
        };

        let now = chrono::Utc::now().to_rfc3339();
        {
            let mut c = s.db.lock().unwrap();
            let (role, text, status) = match &outcome {
                Ok(out) if compact && out.trim().is_empty() => ("agent", "Conversation compacted.", "idle"),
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

/// The --mcp-config that sends this session's permission prompts to Relie (api/http/approvals.rs).
fn ask_config(s: &AppState, id: &str) -> String {
    json!({ "mcpServers": { "relie": {
        "type": "http",
        "url": format!("http://127.0.0.1:{}/api/mcp/{id}", s.port),
        "headers": { "x-relie-token": &*s.token }, // api/http/guard.rs TOKEN_HEADER
    }}})
    .to_string()
}

/// Runs one turn. `idle`: how long the CLI may go without printing anything (a stuck agent) before it's stopped;
/// waiting on the user's answer to an approval card doesn't count.
async fn drive(s: &AppState, id: &str, engine: &str, bin: &str, args: Vec<String>, links_env: &str, idle: Duration) -> std::result::Result<String, String> {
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
    loop {
        // next_line is cancel-safe: a timed-out wait loses nothing
        let line = match tokio::time::timeout(idle, lines.next_line()).await {
            Ok(r) => match r.map_err(|e| e.to_string())? {
                Some(line) => line,
                None => break,
            },
            Err(_) if crate::app::approvals::waiting(s, id) => continue,
            Err(_) => {
                return Err(format!(
                    "Stopped: the agent printed nothing for {} min, so it looked stuck. (Settings → Agent idle limit)",
                    idle.as_secs() / 60
                ))
            }
        };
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

// ---------- permissions management ----------

/// Returns the current permissions granted to session `id`, plus all available links and services.
pub fn get_permissions(s: &AppState, id: &str) -> Result<Value> {
    let c = s.db.lock().unwrap();
    let meta = db::session_meta(&c, id).map_err(|_| Error::NotFound("No such session".into()))?;
    let available_links = db::list_links(&c).map_err(e500)?;
    let available_services: Vec<_> = available_services(s)
        .into_iter()
        .map(|srv| json!({ "server": srv, "alias": crate::domain::agents::service_alias(&srv) }))
        .collect();
    let default_mode = s.settings.read().unwrap().permission_mode.clone();
    Ok(json!({
        "sessionId": id,
        "engine": meta.engine,
        "dirs": meta.dirs,
        "mcp": meta.mcp,
        "permissionMode": meta.permission_mode,
        "defaultPermissionMode": default_mode,
        "availableLinks": available_links,
        "availableServices": available_services,
    }))
}

/// Updates the session's permissions (linked folders, MCP servers, and/or permission mode).
/// If `resume_prompt` is provided and the agent is not currently running, it triggers a resume turn to unblock it.
pub async fn update_permissions(
    s: &AppState,
    id: &str,
    dirs: Option<Vec<String>>,
    mcp: Option<Vec<String>>,
    permission_mode: Option<Option<String>>,
    resume_prompt: Option<String>,
) -> Result<Value> {
    if let Some(Some(m)) = &permission_mode {
        if !matches!(m.as_str(), "acceptEdits" | "auto" | "bypassPermissions") {
            return Err(Error::Bad("Permission mode must be acceptEdits, auto or bypassPermissions".into()));
        }
    }
    // Folders become --add-dir: whole, existing folders only. Services: only ones Relie knows (MCP or pack mentions).
    if let Some(bad) = dirs.iter().flatten().find(|d| !std::path::Path::new(d.as_str()).is_absolute() || !std::path::Path::new(d.as_str()).is_dir()) {
        return Err(Error::Bad(format!("Not an existing folder (full path needed): {bad}")));
    }
    if let Some(m) = &mcp {
        let known = available_services(s);
        if let Some(bad) = m.iter().find(|x| !known.contains(x)) {
            return Err(Error::Bad(format!("Unknown service: {bad}")));
        }
    }
    {
        let c = s.db.lock().unwrap();
        let _ = db::session_meta(&c, id).map_err(|_| Error::NotFound("No such session".into()))?;
        if let Some(ref d) = dirs {
            db::set_dirs(&c, id, d).map_err(e500)?;
        }
        if let Some(ref m) = mcp {
            db::set_mcp(&c, id, m).map_err(e500)?;
        }
        if let Some(ref pm) = permission_mode {
            db::set_permission_mode(&c, id, pm.as_deref()).map_err(e500)?;
        }
    }
    emit_session(s, id);
    if let Some(prompt) = resume_prompt {
        let is_running = s.procs.lock().unwrap().contains_key(id);
        if !is_running && !prompt.trim().is_empty() {
            start_turn(s, id, prompt).await?;
        }
    }
    get_permissions(s, id)
}
