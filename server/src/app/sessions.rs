//! Agent sessions: many can run at once, each starts a fresh ACP session per turn with compact local context
//! (the brief built from the database + recent chat turns), and every status change / progress line is broadcast for the Office view.
use super::{e500, emit, emit_activity_if_changed, emit_session_log, plugins, AppState, Error, Result};
use crate::domain::agents::{browser_intent, mentions, prompt_for, service_alias, services_mentioned};
use crate::infra::{
    acp::{self, AcpTurnConfig},
    cli, db,
};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::sync::oneshot;

mod prompt_context;
use prompt_context::{archive_turns_for_rollover, format_prior_turns, prepare_prompt_payload};

/// Discovers MCP servers in the background (startup isn't blocked by their health checks), and re-lists them
/// every 10 min, adding only: a claude.ai connector can miss one listing, and newly added servers appear.
pub fn watch_mcp(s: AppState) {
    tokio::spawn(async move {
        loop {
            let found = crate::app::mcp::record_health(cli::discover_mcp().await);
            {
                let mut all = s.mcp.write().unwrap();
                let mut new: Vec<String> = found.into_iter().filter(|f| !all.contains(f)).collect();
                for srv in crate::infra::mcp::scan_all(&s.ws) {
                    if !all.contains(&srv.name) && !new.contains(&srv.name) {
                        new.push(srv.name);
                    }
                }
                if !new.is_empty() {
                    all.extend(new);
                    println!("[relie] MCP servers for agents: {}", all.join(", "));
                }
            }
            tokio::time::sleep(Duration::from_secs(600)).await;
        }
    });
}

/// MCP servers plus Relie's own services, everything an @mention can grant.
pub fn available_services(s: &AppState) -> Vec<String> {
    let mut v = s.mcp.read().unwrap().clone();
    for b in plugins::mentions(s) {
        if !v.contains(&b) {
            v.push(b);
        }
    }
    v
}

pub(crate) fn emit_session(s: &AppState, id: &str) {
    let session = db::get_session(&s.db.lock(), id).ok().flatten();
    if let Some(session) = session {
        emit(s, json!({ "type": "session", "session": session }));
    }
}

/// Open sessions (the Office), or closed ones (History) when `closed`, optionally searched.
pub fn list(s: &AppState, closed: bool, q: Option<&str>) -> Result<Value> {
    let c = s.db.lock();
    Ok(json!({ "sessions": db::list_sessions(&c, !closed, q, 200).map_err(e500)? }))
}

pub fn get(s: &AppState, id: &str) -> Result<Value> {
    let session_and_turns = {
        let c = s.db.lock();
        let session = db::get_session(&c, id).map_err(e500)?.ok_or_else(|| Error::NotFound("No such session".into()))?;
        let turns = db::get_turns(&c, id).map_err(e500)?;
        (session, turns)
    };
    let activity = s
        .activity
        .lock()
        .get(id)
        .map(|a| a.snapshot(true))
        .filter(|snap| {
            !snap.bullets.is_empty()
                || !snap.logs.is_empty()
                || !snap.files_changed.is_empty()
                || snap.active_step.is_some()
        });
    Ok(json!({
        "session": session_and_turns.0,
        "turns": session_and_turns.1,
        "activity": activity,
    }))
}

/// GET /projects: names for the p:Name picker (tags already used, library project folders) and
/// `items`, every link / library item filed under a project. Names: only ones a p: tag can carry (no spaces),
/// case-insensitively unique.
pub fn projects(s: &AppState) -> Result<Value> {
    let (mut names, items, meta_rows, deleted_names, mut db_activity) = {
        let c = s.db.lock();
        let v = db::list_projects(&c).map_err(e500)?;
        let items = db::list_project_items(&c).map_err(e500)?;
        let meta = db::list_project_meta(&c).map_err(e500)?;
        let deleted = db::list_deleted_projects(&c).map_err(e500)?;
        let act = db::project_activity(&c).unwrap_or_default();
        (v, items, meta, deleted, act)
    };
    let is_deleted = |name: &str| deleted_names.iter().any(|d| d.eq_ignore_ascii_case(name));
    let is_tagged_library = |dir_name: &str| {
        items.iter().any(|it| {
            it["kind"].as_str() == Some("library")
                && it["ref"].as_str().is_some_and(|r| r.eq_ignore_ascii_case(dir_name))
        })
    };
    if let Ok(dir) = std::fs::read_dir(s.ws.join("library")) {
        names.extend(
            dir.flatten()
                .filter(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink())
                        && !name.starts_with('.')
                        && !crate::domain::paths::is_ignored_dir(&name)
                        && !crate::domain::paths::is_git_worktree(&e.path())
                })
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n != "Learn" && !is_deleted(n) && !is_tagged_library(n)),
        );
    }
    if let Ok(dir) = std::fs::read_dir(s.ws.join("next")) {
        for entry in dir.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().is_some_and(|ext| ext == "md") {
                if let Some(stem) = path.file_stem().map(|s| s.to_string_lossy().to_string()) {
                    if !is_deleted(&stem) {
                        names.push(stem);
                    }
                }
            }
        }
    }
    for n in &mut names {
        if let Some(mn) = meta_rows
            .iter()
            .find_map(|m| m["name"].as_str().filter(|mn| mn.eq_ignore_ascii_case(n)))
        {
            *n = mn.to_string();
        }
    }
    names.retain(|n| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_'));
    names.sort_by_key(|a| a.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

    let file_mtime_iso = |p: &std::path::Path| -> Option<String> {
        let mtime = std::fs::metadata(p).ok()?.modified().ok()?;
        Some(chrono::DateTime::<chrono::Utc>::from(mtime).to_rfc3339())
    };

    let find_meta = |name: &str| meta_rows.iter().find(|m| m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)));
    let mut active = Vec::new();
    let mut archived = Vec::new();
    let mut contexts = serde_json::Map::new();
    let mut activity = serde_json::Map::new();
    for n in &names {
        if find_meta(n).and_then(|m| m["archived"].as_bool()).unwrap_or(false) {
            archived.push(n.clone());
        } else {
            active.push(n.clone());
        }
        let mut latest = db_activity.remove(&n.to_lowercase()).unwrap_or_default();
        if let Some(ts) = file_mtime_iso(&s.ws.join("library").join(n).join("log.md")) {
            if ts > latest {
                latest = ts;
            }
        }
        if let Some(ts) = file_mtime_iso(&s.ws.join("library").join(n).join("README.md")) {
            if ts > latest {
                latest = ts;
            }
        }
        if let Some(path) = handoff_path(&s.ws, n) {
            if let Some(ts) = file_mtime_iso(&path) {
                if ts > latest {
                    latest = ts;
                }
            }
            if let Ok(md) = std::fs::read_to_string(&path) {
                if let Ok(val) = serde_json::to_value(crate::domain::agents::parse_handoff(&md)) {
                    contexts.insert(n.clone(), val);
                }
            }
        }
        if !latest.is_empty() {
            activity.insert(n.clone(), Value::String(latest));
        }
    }
    let services: Vec<_> = available_services(s)
        .into_iter()
        .map(|srv| json!({ "server": srv, "alias": crate::domain::agents::service_alias(&srv) }))
        .collect();
    // `deleted`: soft-deleted names. Sessions/goals still tagged with one stay in the DB (re-adding relinks them), so the
    // board must file them under General instead of drawing a ghost desk for the deleted name.
    let deleted: Vec<&String> = deleted_names.iter().filter(|d| !names.iter().any(|n| n.eq_ignore_ascii_case(d))).collect();
    Ok(json!({ "projects": active, "archived": archived, "meta": meta_rows, "items": items, "services": services, "contexts": contexts, "activity": activity, "deleted": deleted }))
}

fn handoff_path(ws: &std::path::Path, project_name: &str) -> Option<std::path::PathBuf> {
    let next_dir = ws.join("next");
    if let Ok(dir) = std::fs::read_dir(&next_dir) {
        for entry in dir.flatten() {
            let p = entry.path();
            if p.is_file() && p.extension().is_some_and(|ext| ext == "md") {
                if p.file_stem().is_some_and(|st| st.to_string_lossy().eq_ignore_ascii_case(project_name)) {
                    return Some(p);
                }
            }
        }
    }
    let fallback = next_dir.join(format!("{project_name}.md"));
    if fallback.is_file() { Some(fallback) } else { None }
}

/// Updates a project's Living Context in `workspace/next/<Project>.md` (toggle a step, add a step, or save raw markdown).
pub fn update_project_context(s: &AppState, name: &str, toggle_index: Option<usize>, add_step: Option<&str>, raw: Option<&str>) -> Result<Value> {
    let name = name.trim().trim_start_matches("p:");
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
        return Err(Error::Bad("Project: letters, digits, - or _".into()));
    }
    let next_dir = s.ws.join("next");
    std::fs::create_dir_all(&next_dir).map_err(e500)?;
    let path = handoff_path(&s.ws, name).unwrap_or_else(|| next_dir.join(format!("{name}.md")));
    let current = std::fs::read_to_string(&path).unwrap_or_default();

    let updated = if let Some(raw_md) = raw {
        raw_md.to_string()
    } else if let Some(idx) = toggle_index {
        crate::domain::agents::toggle_handoff_step(&current, idx)
    } else if let Some(step) = add_step {
        crate::domain::agents::add_handoff_step(&current, step)
    } else {
        current
    };

    std::fs::write(&path, &updated).map_err(e500)?;
    emit(s, json!({ "type": "projects" }));
    let ctx = crate::domain::agents::parse_handoff(&updated);
    Ok(json!({ "name": name, "context": ctx }))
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
    let was_archived = archived.is_some();
    {
        let c = s.db.lock();
        db::set_project_meta(&c, name, cat, archived, &now).map_err(e500)?;
        if let Some(t) = &tools {
            db::set_project_tools(&c, name, t, &now).map_err(e500)?;
        }
        if let Some(arch) = archived {
            db::set_project_tasks_archived(&c, name, arch).map_err(e500)?;
        }
    }
    emit(s, json!({ "type": "projects" }));
    if was_archived {
        emit(s, json!({ "type": "tasks" }));
        emit(s, json!({ "type": "approvals", "approvals": crate::app::approvals::list(s) }));
    }
    projects(s)
}

/// Renames an existing project across all DB tables and its Living Context (`workspace/next/<Project>.md`).
/// With `merge`, renaming onto an existing project folds the old one into it (sessions, goals, items, tasks...);
/// without it that's a Conflict the UI turns into a "Merge into X?" prompt.
pub fn rename_project(s: &AppState, old_name: &str, new_name: &str, merge: bool) -> Result<Value> {
    let old_name = old_name.trim().trim_start_matches("p:");
    let new_name = new_name.trim().trim_start_matches("p:");
    let valid_new = !new_name.is_empty() && new_name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    if old_name.is_empty() || !valid_new {
        return Err(Error::Bad("Project: letters, digits, - or _ (it's used as p:Name in prompts)".into()));
    }
    if old_name.eq_ignore_ascii_case("general") || new_name.eq_ignore_ascii_case("general") {
        return Err(Error::Bad("General cannot be renamed".into()));
    }
    if old_name == new_name {
        return projects(s);
    }
    let case_only = old_name.eq_ignore_ascii_case(new_name);
    let now = chrono::Utc::now().to_rfc3339();
    let find_library_dir = |target: &str| -> Option<String> {
        std::fs::read_dir(s.ws.join("library")).ok().and_then(|dir| {
            dir.flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .find(|n| n != "Learn" && n.eq_ignore_ascii_case(target))
        })
    };
    {
        let c = s.db.lock();
        let items = db::list_project_items(&c).map_err(e500)?;
        let is_tagged_library = |dir_name: &str| {
            items.iter().any(|it| {
                it["kind"].as_str() == Some("library")
                    && it["ref"].as_str().is_some_and(|r| r.eq_ignore_ascii_case(dir_name))
            })
        };
        if !case_only {
            let existing = db::list_projects(&c).map_err(e500)?;
            let deleted = db::list_deleted_projects(&c).map_err(e500)?;
            let new_is_deleted = deleted.iter().any(|d| d.eq_ignore_ascii_case(new_name));
            let lib_conflict = !new_is_deleted
                && find_library_dir(new_name).is_some_and(|d| !is_tagged_library(&d));
            let handoff_conflict = !new_is_deleted && handoff_path(&s.ws, new_name).is_some();
            if !merge && (existing.iter().any(|p| p.eq_ignore_ascii_case(new_name)) || lib_conflict || handoff_conflict) {
                return Err(Error::Conflict(format!("Project '{new_name}' already exists")));
            }
        }
        c.execute_batch("BEGIN IMMEDIATE").map_err(e500)?;
        if let Err(e) = db::rename_project(&c, old_name, new_name, &now) {
            let _ = c.execute_batch("ROLLBACK");
            return Err(e500(e));
        }
        if !case_only {
            if let Some(lib_dir) = find_library_dir(old_name) {
                if !is_tagged_library(&lib_dir) {
                    if let Err(e) = db::tag_project_item(&c, "library", &lib_dir, Some(new_name)) {
                        let _ = c.execute_batch("ROLLBACK");
                        return Err(e500(e));
                    }
                }
            }
        }
        c.execute_batch("COMMIT").map_err(e500)?;
    }
    if let Some(old_handoff) = handoff_path(&s.ws, old_name) {
        let new_handoff = s.ws.join("next").join(format!("{new_name}.md"));
        if old_handoff != new_handoff && (case_only || !new_handoff.exists()) {
            std::fs::rename(&old_handoff, &new_handoff).map_err(e500)?;
        } else if old_handoff != new_handoff && handoff_path(&s.ws, new_name).is_some() {
            // Merged into a project that has its own Living Context: park the old one out of `next/` (a stray
            // next/<Old>.md would bring the old name back as a project) without losing it.
            let parked = s.ws.join("next").join("merged");
            std::fs::create_dir_all(&parked).map_err(e500)?;
            let stem = old_handoff.file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|| old_name.to_string());
            let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S");
            std::fs::rename(&old_handoff, parked.join(format!("{stem}-into-{new_name}-{stamp}.md"))).map_err(e500)?;
        }
    }
    emit(s, json!({ "type": "projects" }));
    emit(s, json!({ "type": "sessions" }));
    emit(s, json!({ "type": "tasks" }));
    emit(s, json!({ "type": "goals" }));
    emit(s, json!({ "type": "jobs" }));
    emit(s, json!({ "type": "approvals", "approvals": crate::app::approvals::list(s) }));
    projects(s)
}

/// What a spoken project name resolves to.
#[derive(Debug, PartialEq)]
pub enum ProjectPick {
    /// An existing project (exact up to case/spaces/accents, or a close misspelling of one).
    Existing(String),
    /// No match; the user explicitly asked for a new project with this (sanitized) name.
    New(String),
}

/// Resolves a project name from voice (or any free-text source) against the existing projects, so a misspelled
/// or mis-transcribed name ("myworkspce", "trip paris") lands on the project the user meant instead of silently
/// creating a new one. A name that matches nothing only becomes a new project with `allow_new` (the user said
/// "create a new project ..."); otherwise the error lists the projects so the assistant can ask which one.
pub fn resolve_project(s: &AppState, raw: &str, allow_new: bool) -> std::result::Result<ProjectPick, String> {
    let all = projects(s).map_err(|e| e.to_string())?;
    let mut names: Vec<String> = Vec::new();
    for key in ["projects", "archived"] {
        names.extend(all[key].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)));
    }
    pick_project(&names, raw, allow_new)
}

fn compact(raw: &str) -> String {
    super::reflex::normalize(raw).chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// Pure part of [`resolve_project`] (testable without an AppState).
fn pick_project(names: &[String], raw: &str, allow_new: bool) -> std::result::Result<ProjectPick, String> {
    let raw = raw.trim().trim_start_matches("p:").trim();
    let want = compact(raw);
    if want.is_empty() {
        return Err("project name is empty".into());
    }
    if let Some(n) = names.iter().find(|n| compact(n) == want) {
        return Ok(ProjectPick::Existing(n.clone()));
    }
    let mut scored: Vec<(f64, &String)> = names
        .iter()
        .map(|n| {
            let c = compact(n);
            let mut score = super::reflex::similarity(&want, &c);
            // "relie app" vs "Relie", "paris" vs "TripParis": a long-enough containment is a strong hint.
            if want.len() >= 4 && c.len() >= 4 && (c.contains(&want) || want.contains(&c)) {
                score = score.max(0.8);
            }
            (score, n)
        })
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    if let Some(&(best, name)) = scored.first() {
        let runner_up = scored.get(1).map_or(0.0, |x| x.0);
        // Close enough and not a toss-up between two projects.
        if best >= 0.75 && best - runner_up >= 0.1 && !allow_new {
            return Ok(ProjectPick::Existing(name.clone()));
        }
        if best >= 0.9 {
            return Ok(ProjectPick::Existing(name.clone()));
        }
    }
    if allow_new {
        // "tax prep" -> "TaxPrep": project names are letters, digits, - or _.
        let name: String = raw
            .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
            .filter(|w| !w.is_empty())
            .map(|w| {
                let mut ch = w.chars();
                ch.next().map(|f| f.to_uppercase().chain(ch).collect::<String>()).unwrap_or_default()
            })
            .collect();
        if name.is_empty() {
            return Err("project name needs letters or digits".into());
        }
        return Ok(ProjectPick::New(name));
    }
    let close: Vec<&str> = scored.iter().filter(|x| x.0 >= 0.5).take(3).map(|x| x.1.as_str()).collect();
    let listed = if close.is_empty() { names.join(", ") } else { close.join(", ") };
    Err(format!(
        "No project named \"{raw}\". {} {listed}. Ask the user which one they meant. Only if they explicitly ask to \
         create a NEW project (e.g. \"create new project {raw}\"), call again with new_project: true.",
        if close.is_empty() { "Existing projects:" } else { "Did they mean:" }
    ))
}

/// Soft-deletes a project from the Projects list while keeping all files, library folders, sessions, goals, and items intact so re-adding the same name relinks everything.
pub fn delete_project(s: &AppState, name: &str) -> Result<Value> {
    let name = name.trim().trim_start_matches("p:");
    if name.is_empty() {
        return Err(Error::Bad("Project name is required".into()));
    }
    if name.eq_ignore_ascii_case("general") {
        return Err(Error::Bad("General cannot be deleted".into()));
    }
    let now = chrono::Utc::now().to_rfc3339();
    {
        let c = s.db.lock();
        db::delete_project(&c, name, &now).map_err(e500)?;
    }
    emit(s, json!({ "type": "projects" }));
    emit(s, json!({ "type": "tasks" }));
    emit(s, json!({ "type": "goals" }));
    emit(s, json!({ "type": "approvals", "approvals": crate::app::approvals::list(s) }));
    projects(s)
}

/// Files a linked folder (kind "link", ref = its name), a library file/folder (kind "library", ref = its path),
/// another project as reference (kind "project", ref = target project name), or a session (kind "session", ref = its id)
/// under `project`; an empty project takes it out.
pub fn tag(s: &AppState, kind: &str, rf: &str, project: &str) -> Result<Value> {
    let project = project.trim().trim_start_matches("p:");
    if !project.is_empty() && !project.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
        return Err(Error::Bad("Project: letters, digits, - or _ (it's used as p:Name in prompts)".into()));
    }
    let rf = rf.trim().trim_matches('/');
    let c = s.db.lock();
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
        "project" => {
            let all = db::list_projects(&c).map_err(e500)?;
            let meta = db::list_project_meta(&c).map_err(e500)?;
            let exists = all.iter().any(|p| p.eq_ignore_ascii_case(rf))
                || meta.iter().any(|m| m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(rf)))
                || s.ws.join("next").join(format!("{rf}.md")).exists();
            if !exists {
                return Err(Error::NotFound(format!("No project \"{rf}\"")));
            }
            if let Some(p) = project_opt {
                if p.eq_ignore_ascii_case(rf) {
                    return Err(Error::Bad("Cannot link a project to itself".into()));
                }
            }
        }
        "link" | "library" => return Err(Error::NotFound(format!("No {kind} \"{rf}\""))),
        _ => return Err(Error::Bad("kind must be link, library, project or session".into())),
    }
    db::tag_project_item(&c, kind, rf, project_opt).map_err(e500)?;
    drop(c);
    emit(s, json!({ "type": "projects" }));
    Ok(json!({ "kind": kind, "ref": rf, "project": project }))
}

/// Hires a new agent for `prompt` (engine: claude by default, or agy).
pub async fn create(s: &AppState, prompt: String, engine: Option<String>, explicit_proj: Option<String>) -> Result<Value> {
    plugins::skill_note(&s.ws, &prompt)?; // validate readable /skills before a session exists (unknown /tokens are skipped)
    // `goal: ...` (+ `done when:` / `out of scope:` lines) in the prompt starts a goal this session works toward.
    let lineage = Lineage { new_goal: crate::domain::agents::goal_spec(&prompt), ..Default::default() };
    create_with(s, prompt, engine, None, explicit_proj, &[], &[], lineage).await
}

/// Where a new session sits: its goal (an existing one, or one to create from the prompt), who proposed it, its depth.
#[derive(Default)]
struct Lineage {
    goal: Option<i64>,
    new_goal: Option<(String, String, String)>,
    parent: Option<String>,
    depth: i64,
}

fn norm_link_path(p: &str) -> String {
    let trimmed = p.trim_end_matches(['/', '\\']).replace('/', "\\");
    if cfg!(windows) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed
    }
}

fn goal_project(c: &rusqlite::Connection, goal_id: i64) -> Option<String> {
    db::get_goal(c, goal_id)
        .ok()
        .flatten()
        .and_then(|g| g.project)
        .filter(|p| !p.trim().is_empty())
}

/// Infers a session's project from `@<link>` mentions in the prompt and pre-granted `dirs` via `project_items`.
/// Returns `Some(project)` only when all matched links map unambiguously to a single project.
fn infer_project_from_links_and_dirs(c: &rusqlite::Connection, prompt: &str, dirs: &[String]) -> Option<String> {
    let user_part = prompt.split("\n\n[This is a next step").next().unwrap_or(prompt);
    let mut link_names = crate::domain::agents::mentions(user_part);

    if !dirs.is_empty() {
        let dir_norms: Vec<String> = dirs.iter().map(|d| norm_link_path(d)).collect();
        for l in db::list_links(c).unwrap_or_default() {
            if let (Some(name), Some(path)) = (l["name"].as_str(), l["path"].as_str()) {
                let p_norm = norm_link_path(path);
                if dir_norms.iter().any(|d| d == &p_norm) && !link_names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                    link_names.push(name.to_string());
                }
            }
        }
    }

    if link_names.is_empty() {
        return None;
    }

    let items = db::list_project_items(c).unwrap_or_default();
    let mut projects: Vec<String> = Vec::new();
    for item in items {
        if item["kind"].as_str() != Some("link") {
            continue;
        }
        let (Some(rf), Some(proj)) = (item["ref"].as_str(), item["project"].as_str()) else {
            continue;
        };
        if proj.trim().is_empty() {
            continue;
        }
        if link_names.iter().any(|n| n.eq_ignore_ascii_case(rf))
            && !projects.iter().any(|p| p.eq_ignore_ascii_case(proj))
        {
            projects.push(proj.to_string());
        }
    }

    if projects.len() == 1 {
        projects.into_iter().next()
    } else {
        None
    }
}

/// `create`, starting with these linked folders and MCP servers already granted (an approved next step keeps its
/// predecessor's access). `model` pins this session's model (None = the engine's default in settings).
#[allow(clippy::too_many_arguments)]
async fn create_with(
    s: &AppState,
    prompt: String,
    engine: Option<String>,
    model: Option<String>,
    explicit_proj: Option<String>,
    dirs: &[String],
    mcp: &[String],
    lineage: Lineage,
) -> Result<Value> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let engine = engine.unwrap_or_else(|| s.settings.read().unwrap().engine.clone());
    if prompt.trim().is_empty() {
        return Err(Error::Bad("Prompt is required".into()));
    }
    if cli::acp_command(&engine, &[], None).is_none() {
        return Err(Error::Bad(format!("Unknown engine \"{engine}\"")));
    }
    let (parsed_proj, clean_prompt) = crate::domain::agents::extract_project(&prompt);
    let mut project = explicit_proj.filter(|p| !p.trim().is_empty()).or(parsed_proj);
    let run_prompt = if !clean_prompt.trim().is_empty() { clean_prompt } else { prompt.clone() };
    if project.is_none() {
        let c = s.db.lock();
        if let Some(g) = lineage.goal {
            project = goal_project(&c, g);
        }
        if project.is_none() {
            project = infer_project_from_links_and_dirs(&c, &run_prompt, dirs);
        }
    }

    // A fresh prompt (not an approved step, not a `goal:` line) may be work we already have a goal for.
    let mut lineage = lineage;
    let mut linked_note = None;
    if lineage.goal.is_none() && lineage.new_goal.is_none() && lineage.parent.is_none() {
        let (pick, _) = super::dedup::pick(&s.db, project.as_deref(), &run_prompt).await;
        let when = chrono::Utc::now().to_rfc3339();
        match pick {
            super::dedup::Pick::Continue(g) => {
                lineage.goal = Some(g);
                linked_note = Some(format!("🔗 Continues goal #{g} (the prompt matches it)"));
            }
            super::dedup::Pick::Reopen(g) => {
                let why = format!("a new prompt brought it back: {}", run_prompt.chars().take(120).collect::<String>());
                db::reopen_goal(&s.db.lock(), g, &why, None, &when).map_err(e500)?;
                lineage.goal = Some(g);
                linked_note = Some(format!("🔁 Reopened goal #{g} (the prompt reports a problem in it)"));
            }
            super::dedup::Pick::New => {}
        }
    }
    let now = chrono::Utc::now();
    let id = format!("sess-{}-{}", now.timestamp_millis(), SEQ.fetch_add(1, Ordering::Relaxed) % 1000);
    let title: String = run_prompt.trim().chars().take(120).collect();
    {
        let c = s.db.lock();
        if project.is_none() {
            if let Some(g) = lineage.goal {
                project = goal_project(&c, g);
            }
        }
        db::create_session(&c, &id, &title, &engine, project.as_deref(), &now.to_rfc3339()).map_err(e500)?;
        db::set_dirs(&c, &id, dirs).map_err(e500)?;
        db::set_mcp(&c, &id, mcp).map_err(e500)?;
        if let Some(m) = model.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
            db::set_model(&c, &id, Some(m)).map_err(e500)?;
        }
        let goal = match &lineage.new_goal {
            Some((t, d, n)) => Some(db::add_goal(&c, project.as_deref(), t, d, n, &now.to_rfc3339()).map_err(e500)?),
            None => lineage.goal,
        };
        db::set_lineage(&c, &id, goal, lineage.parent.as_deref(), lineage.depth).map_err(e500)?;
        if lineage.new_goal.is_some() || linked_note.is_some() {
            emit(s, json!({ "type": "goals" }));
        }
        if let Some(ref p) = project {
            if !p.eq_ignore_ascii_case("general") {
                let exists: bool = c.query_row("SELECT 1 FROM projects WHERE name = ?1 COLLATE NOCASE", [p], |_| Ok(true)).unwrap_or(false);
                if !exists {
                    let _ = db::set_project_meta(&c, p, None, Some(false), &now.to_rfc3339());
                }
            }
        }
    }
    if project.is_some() {
        emit(s, json!({ "type": "projects" }));
    }
    if let Some(text) = linked_note {
        emit(s, json!({ "type": "log", "session": id, "text": text }));
    }
    start_turn(s.clone(), id.clone(), run_prompt).await?;
    get(s, &id)
}

/// Spawns a depth-1 leaf worker session for a parallel batch task and links it in `batch_tasks` before starting its turn.
#[allow(clippy::too_many_arguments)]
pub async fn create_batch_worker(
    s: &AppState,
    task_id: i64,
    prompt: String,
    engine: Option<String>,
    model: Option<String>,
    project: Option<String>,
    dirs: &[String],
    mcp: &[String],
    goal_id: Option<i64>,
    parent_id: String,
    worktree_path: &str,
    branch_name: &str,
) -> Result<Value> {
    static BSEQ: AtomicU64 = AtomicU64::new(0);
    let engine = engine.unwrap_or_else(|| s.settings.read().unwrap().engine.clone());
    if cli::acp_command(&engine, &[], None).is_none() {
        return Err(Error::Bad(format!("Unknown engine \"{engine}\"")));
    }
    let now = chrono::Utc::now();
    let now_str = now.to_rfc3339();
    let id = format!("sess-{}-b{}", now.timestamp_millis(), BSEQ.fetch_add(1, Ordering::Relaxed) % 1000);
    let title: String = prompt.trim().chars().take(120).collect();
    {
        let c = s.db.lock();
        db::create_session(&c, &id, &title, &engine, project.as_deref(), &now_str).map_err(e500)?;
        db::set_dirs(&c, &id, dirs).map_err(e500)?;
        db::set_mcp(&c, &id, mcp).map_err(e500)?;
        if let Some(m) = model.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
            db::set_model(&c, &id, Some(m)).map_err(e500)?;
        }
        db::set_lineage(&c, &id, goal_id, Some(&parent_id), 1).map_err(e500)?;
        db::update_task_running(&c, task_id, &id, worktree_path, branch_name, &now_str).map_err(e500)?;
    }
    emit_session(s, &id);
    start_turn(s.clone(), id.clone(), prompt).await?;
    get(s, &id)
}


/// GET /proposals: next steps agents proposed, waiting for a go.
pub fn proposals(s: &AppState) -> Result<Value> {
    Ok(json!({ "proposals": db::list_proposals(&s.db.lock()).map_err(e500)? }))
}

/// Dismisses a proposed next step and remembers it for the project, so its agents don't propose it again.
pub fn dismiss_proposal(s: &AppState, pid: i64) -> Result<Value> {
    {
        let c = s.db.lock();
        if let Some(t) = db::take_proposal(&c, pid).map_err(e500)? {
            let now = chrono::Utc::now().to_rfc3339();
            // A dismissed review / "goal met?" / gate isn't an idea to remember as declined.
            if t.kind == "step" {
                if let Some(project) = db::session_meta(&c, &t.session).ok().and_then(|m| m.project) {
                    db::add_declined(&c, &project, &t.text, &now).map_err(e500)?;
                }
            }
            if let Some(g) = t.goal {
                db::add_event(&c, g, "decision", None, &format!("dismissed {}: {}", t.kind, t.text), &now).map_err(e500)?;
                db::settle_status(&c, g, None, &now).map_err(e500)?;
                emit(s, json!({ "type": "goals" }));
            }
        }
    }
    emit(s, json!({ "type": "proposals" }));
    Ok(json!({ "ok": true }))
}

/// Approves a proposed next step.
/// - `[Done]` (kind done): the goal is marked done and its other proposals go; no agent starts.
/// - In a goal, the step continues in the goal's live session on the same repo (queued if it's busy) instead of
///   spawning a parallel one, unless `fresh` or another engine is asked for.
/// - Otherwise a new session on the same project takes it over with what it needs: the step, the user's optional
///   instructions, the previous agent's last reply, its folders and services (the brief comes with the project).
///   For non-goal sessions, this links `parent_id` back to the originating session so the UI can group the thread.
///   `[Review]` (kind review) continues with a fresh chain budget.
pub async fn approve_proposal(s: &AppState, pid: i64, details: Option<&str>, engine: Option<String>, fresh: bool) -> Result<Value> {
    let taken =
        db::take_proposal(&s.db.lock(), pid).map_err(e500)?.ok_or_else(|| Error::NotFound("That step was already handled".into()))?;
    emit(s, json!({ "type": "proposals" }));
    let from = taken.session.clone();
    if let Some(g) = taken.goal {
        let now = chrono::Utc::now().to_rfc3339();
        let c = s.db.lock();
        db::add_event(&c, g, "decision", None, &format!("approved {}: {}", taken.kind, taken.text), &now).map_err(e500)?;
        // Approving the promote gate is the release: later promote gates count from here.
        if let Some(rest) = taken.text.strip_prefix("[Gate] Promote ") {
            let repo = rest.split(" (").next().unwrap_or(rest);
            db::add_event(&c, g, "promote", None, &format!("repo: {repo}"), &now).map_err(e500)?;
        }
    }
    if taken.kind == "gate" {
        if let Some(bid) = taken
            .text
            .rsplit("(batch #")
            .next()
            .and_then(|rest| rest.strip_suffix(')'))
            .and_then(|n| n.parse::<i64>().ok())
        {
            return super::batches::merge_batch_to_base(s, bid).await;
        }
    }
    if taken.kind == "done" {
        if let Some(g) = taken.goal {
            let sids: Vec<String> = {
                let c = s.db.lock();
                let mut st = c.prepare("SELECT id FROM sessions WHERE goal_id = ?1 AND status = 'running'").map_err(e500)?;
                let rows = st.query_map([g], |r| r.get(0)).map_err(e500)?;
                rows.collect::<rusqlite::Result<Vec<_>>>().map_err(e500)?
            };
            db::close_goal(&s.db.lock(), g, "done", &chrono::Utc::now().to_rfc3339()).map_err(e500)?;
            for sid in &sids {
                signal_stop(s, sid, crate::app::StopReason::UserStop);
                emit_session(s, sid);
            }
            emit(s, json!({ "type": "goals" }));
            emit(s, json!({ "type": "proposals" }));
        }
        return Ok(json!({ "goalDone": taken.goal }));
    }
    let (meta, title, last, (from_goal, _, from_depth)) = {
        let c = s.db.lock();
        let meta = db::session_meta(&c, &from).map_err(|_| Error::NotFound("The session that proposed it is gone".into()))?;
        let title: String = c.query_row("SELECT title FROM sessions WHERE id = ?1", [&from], |r| r.get(0)).unwrap_or_default();
        let turns = db::get_turns(&c, &from).unwrap_or_default();
        // ponytail: last reply only (3000 chars); the full conversation stays in that session's history
        let last: String = turns.iter().rev().find(|t| t["role"] == "agent").and_then(|t| t["text"].as_str()).unwrap_or("").chars().take(3000).collect();
        (meta, title, last, db::session_lineage(&c, &from).unwrap_or((None, None, 0)))
    };
    let review = taken.kind == "review";
    // A gate (commit/push/promote) isn't another step of the chain.
    let gate = taken.kind == "gate";
    let goal = taken.goal.or(from_goal);
    let step = if review {
        if from_goal.is_some() {
            "The user reviewed this chain of work and chose to continue it. Check where it stands (the brief, last reply, git \
             status) and do the next most important thing toward the goal's DONE WHEN."
                .to_string()
        } else {
            "The user reviewed this chain of work and chose to continue it. Check where it stands (last reply, git status) \
             and do the next most important thing."
                .to_string()
        }
    } else {
        taken.text.clone()
    };
    let details = details.map(str::trim).filter(|d| !d.is_empty());
    let engine = engine.filter(|e| !e.trim().is_empty());
    let same_engine = engine.as_deref().is_none_or(|e| e == meta.engine);

    // Continue, don't spawn: the goal's live session on this repo already has the context and owns its edits.
    // Non-goal sessions intentionally spawn a new session linked via `parent_id` so the UI can group the thread.
    if let (Some(g), false, true) = (goal, fresh, same_engine) {
        let target = db::live_goal_session(&s.db.lock(), g, &meta.dirs).map_err(e500)?;
        if let Some(target) = target {
            let extra = details.map(|d| format!("\n\n[User's additional instructions / details:]\n{d}")).unwrap_or_default();
            let prompt = format!("{step}{extra}\n\n[An approved next step for this goal, continued in this session.]");
            {
                let c = s.db.lock();
                if review {
                    db::reset_depth(&c, &target).map_err(e500)?;
                } else if !gate {
                    db::bump_depth(&c, &target).map_err(e500)?;
                }
            }
            let busy = s.procs.lock().contains_key(&target);
            let mut out = send(s, &target, prompt, None, Some(busy)).await?;
            out["continued"] = json!(target);
            return Ok(out);
        }
    }

    let target_engine = engine.unwrap_or_else(|| meta.engine.clone());
    let prompt = if let Some(d) = details {
        format!(
            "{step}\n\n[User's additional instructions / details:]\n{d}\n\n[This is a next step the user approved with custom instructions. The agent of the session \"{title}\" proposed it when it finished; its last reply, for context:]\n{last}"
        )
    } else {
        format!(
            "{step}\n\n[This is a next step the user approved. The agent of the session \"{title}\" proposed it when it \
             finished; its last reply, for context:]\n{last}"
        )
    };
    let depth = if review { 0 } else if gate { from_depth } else { from_depth + 1 };
    let lineage = Lineage { goal, new_goal: None, parent: Some(from), depth };
    // Same engine: the step keeps its predecessor's pinned model.
    let model = if target_engine == meta.engine { meta.model } else { None };
    create_with(s, prompt, Some(target_engine), model, meta.project, &meta.dirs, &meta.mcp, lineage).await
}

/// POST /goals/{id}/start: a new chat on an open goal, e.g. after its steps were all dismissed and its chats closed.
/// It gets the goal's last chat's folders, services and engine (unless another is asked for), that chat's last reply
/// for context, and a fresh chain budget. `instructions` says what to do; empty means "the next thing toward DONE WHEN".
/// `model` pins the new chat's model; without one it keeps the last chat's (same engine) or the engine's default.
pub async fn start_for_goal(s: &AppState, goal_id: i64, instructions: &str, engine: Option<String>, model: Option<String>) -> Result<Value> {
    let (goal, goal_project, prev) = {
        let c = s.db.lock();
        let g = db::get_goal(&c, goal_id).map_err(e500)?.ok_or_else(|| Error::NotFound("No such goal".into()))?;
        let project: Option<String> = c.query_row("SELECT project FROM goals WHERE id = ?1", [goal_id], |r| r.get(0)).map_err(e500)?;
        let prev: Option<String> = c
            .query_row("SELECT id FROM sessions WHERE goal_id = ?1 ORDER BY updated_at DESC LIMIT 1", [goal_id], |r| r.get(0))
            .ok();
        let prev = prev.and_then(|id| {
            let meta = db::session_meta(&c, &id).ok()?;
            let title: String = c.query_row("SELECT title FROM sessions WHERE id = ?1", [&id], |r| r.get(0)).unwrap_or_default();
            let turns = db::get_turns(&c, &id).unwrap_or_default();
            let last: String =
                turns.iter().rev().find(|t| t["role"] == "agent").and_then(|t| t["text"].as_str()).unwrap_or("").chars().take(3000).collect();
            Some((id, meta, title, last))
        });
        (g, project, prev)
    };
    if !goal.is_open() {
        return Err(Error::Bad("That goal is closed (or is a group); reopen it first".into()));
    }
    let ask = instructions.trim();
    let mut prompt = if ask.is_empty() {
        "Check where this goal stands (the brief, git status, what earlier chats left) and do the next most important thing \
         toward its DONE WHEN."
            .to_string()
    } else {
        ask.to_string()
    };
    prompt += &format!("\n\n[A new chat the user started for the goal \"{}\".", goal.title);
    if !goal.done_when.is_empty() {
        prompt += &format!(" Done when: {}.", goal.done_when);
    }
    match &prev {
        Some((_, _, title, last)) if !last.is_empty() => {
            prompt += &format!(" Earlier steps were dismissed or their chats closed. The last chat on it, \"{title}\", ended with:]\n{last}");
        }
        _ => prompt += "]",
    }
    let pick = engine.filter(|e| !e.trim().is_empty());
    let pick_model = model.filter(|m| !m.trim().is_empty());
    let (engine, model, project, dirs, mcp, parent) = match prev {
        Some((id, meta, _, _)) => {
            let same_engine = pick.as_deref().is_none_or(|e| e == meta.engine);
            let model = pick_model.or(if same_engine { meta.model } else { None });
            let proj = meta.project.or(goal_project);
            let dirs = if let Some(ref p) = proj {
                let c = s.db.lock();
                let items = db::project_items_of(&c, p).unwrap_or_default();
                let mut valid_names: Vec<String> = items.into_iter().filter(|(k, _)| k == "link").map(|(_, r)| r).collect();
                if !valid_names.iter().any(|n| n.eq_ignore_ascii_case(p)) {
                    valid_names.push(p.clone());
                }
                let valid_paths: HashSet<String> = db::links_named(&c, &valid_names).unwrap_or_default().into_iter().map(|(_, path)| path).collect();
                meta.dirs.into_iter().filter(|d| valid_paths.contains(d)).collect()
            } else {
                meta.dirs
            };
            (pick.or(Some(meta.engine)), model, proj, dirs, meta.mcp, Some(id))
        }
        None => (pick, pick_model, goal_project, Vec::new(), Vec::new(), None),
    };
    let lineage = Lineage { goal: Some(goal_id), new_goal: None, parent, depth: 0 };
    let out = create_with(s, prompt, engine, model, project, &dirs, &mcp, lineage).await?;
    emit(s, json!({ "type": "goals" }));
    Ok(out)
}

/// More orders for an existing session (also reopens a closed one).
/// If `queue` is true, queues the message to run when the current turn finishes.
/// If the agent is currently working and not queued, it stops the current turn and immediately
/// resumes the session with this new prompt (midway redirection like Claude Code).
pub async fn send(s: &AppState, id: &str, prompt: String, redirect: Option<bool>, queue: Option<bool>) -> Result<Value> {
    let _ = redirect;
    if prompt.trim().is_empty() {
        return Err(Error::Bad("Prompt is required".into()));
    }
    plugins::skill_note(&s.ws, &prompt)?; // validate readable /skills before queueing (unknown /tokens are skipped)
    // `goal: ...` in a follow-up scopes this session from now on, like it does in a first prompt: its open steps and
    // the ones it proposes next belong to the goal. Re-stating the session's current goal only refreshes its text.
    if let Some((title, done, non)) = crate::domain::agents::goal_spec(&prompt) {
        let current = {
            let c = s.db.lock();
            let g = db::session_lineage(&c, id).ok().and_then(|l| l.0);
            g.and_then(|g| db::get_goal(&c, g).ok().flatten()).filter(|g| g.is_open())
        };
        match current {
            Some(g) if g.title.eq_ignore_ascii_case(title.trim()) => {
                let mut patch = serde_json::Map::new();
                if !done.is_empty() {
                    patch.insert("doneWhen".into(), json!(done));
                }
                if !non.is_empty() {
                    patch.insert("nonGoals".into(), json!(non));
                }
                if !patch.is_empty() {
                    super::goals::update(s, g.id, &Value::Object(patch))?;
                }
            }
            _ => {
                super::goals::create(s, None, &title, &done, &non, Some(id))?;
            }
        }
    }
    // Only a running turn pops the queue (its teardown, in start_turn's task). Queuing onto an idle session would
    // leave the order there forever, so then it runs now instead. Checked and pushed while holding `procs`, so a
    // teardown (which removes its procs entry before popping the queue) either sees the push or we see it gone.
    if queue.unwrap_or(false) {
        let procs = s.procs.lock();
        if procs.contains_key(id) {
            let mut q = s.queues.lock();
            q.entry(id.to_string()).or_default().push_back(prompt.clone());
            let list: Vec<String> = q.get(id).map(|items| items.iter().cloned().collect()).unwrap_or_default();
            drop(q);
            drop(procs);
            emit(s, json!({ "type": "queue", "session": id, "queue": list }));
            return Ok(json!({ "ok": true, "queued": true, "prompt": prompt, "queue": list }));
        }
    }

    // Midway redirection: the new order jumps the queue and the current turn is stopped; the turn's own teardown
    // (start_turn's task) then runs it, resuming the same CLI conversation. No waiting here, so nothing can race or
    // time out and drop the order. Pushed while holding `procs`, so the teardown (which removes its procs entry
    // before popping the queue) can't miss it.
    {
        let procs = s.procs.lock();
        if procs.contains_key(id) {
            s.queues.lock().entry(id.to_string()).or_default().push_front(prompt);
            drop(procs);
            println!("[relie] midway redirection for session {id}");
            signal_stop(s, id, crate::app::StopReason::Redirect);
            return get(s, id);
        }
    }

    start_turn(s.clone(), id.to_string(), prompt).await?;
    get(s, id)
}

/// Cancel the current turn; the session stays open for more orders.
pub fn stop(s: &AppState, id: &str) {
    signal_stop(s, id, crate::app::StopReason::UserStop);
    let mut q = s.queues.lock();
    if let Some(list) = q.get_mut(id) {
        list.clear();
        emit(s, json!({ "type": "queue", "session": id, "queue": Vec::<String>::new() }));
    }
}

/// Terminate: cancel any running turn and archive the session (moves to History).
pub fn close(s: &AppState, id: &str) {
    signal_stop(s, id, crate::app::StopReason::UserStop);
    crate::app::surfaces::drop_owner(s, id);
    let mut q = s.queues.lock();
    if let Some(list) = q.get_mut(id) {
        list.clear();
    }
    let goal_settled = {
        let now = chrono::Utc::now().to_rfc3339();
        let c = s.db.lock();
        let _ = db::set_status(&c, id, "closed", &now);
        let _ = db::release_claims(&c, id);
        if let Ok((Some(g), _, _)) = db::session_lineage(&c, id) {
            let _ = db::settle_status(&c, g, Some(id), &now);
            true
        } else {
            false
        }
    };
    emit_session(s, id);
    if goal_settled {
        emit(s, json!({ "type": "goals" }));
    }
}

pub(crate) fn signal_stop(s: &AppState, id: &str, reason: crate::app::StopReason) {
    // The entry stays until the turn's task finishes, so no new turn can start mid-teardown.
    if let Some(tx) = s.procs.lock().get_mut(id).and_then(Option::take) {
        let _ = tx.send(reason);
    }
}

pub fn get_queue(s: &AppState, id: &str) -> Vec<String> {
    s.queues.lock().get(id).map(|items| items.iter().cloned().collect()).unwrap_or_default()
}

pub fn remove_from_queue(s: &AppState, id: &str, index: usize) -> Vec<String> {
    let mut q = s.queues.lock();
    if let Some(list) = q.get_mut(id) {
        if index < list.len() {
            list.remove(index);
        }
    }
    let remaining: Vec<String> = q.get(id).map(|items| items.iter().cloned().collect()).unwrap_or_default();
    drop(q);
    emit(s, json!({ "type": "queue", "session": id, "queue": remaining }));
    remaining
}

// ---------- running a turn ----------
/// MCP servers are listed at startup, so one added later (`claude mcp add ...`) is unknown. An @name that matches
/// no link and no known service re-lists them once before the turn, so "@drive" works without restarting Relie.
async fn refresh_mcp_for(s: &AppState, names: &[String]) {
    let linked = db::links_named(&s.db.lock(), names).unwrap_or_default();
    let known = available_services(s);
    let unknown = names
        .iter()
        .any(|n| !linked.iter().any(|(l, _)| l == n) && services_mentioned(std::slice::from_ref(n), &known).is_empty());
    // `claude mcp list` health-checks every server (seconds) and the order isn't saved until it's done. Pasted text is
    // full of @words that aren't servers (emails, @decorators, @someone), so rescan at most every 5 minutes.
    static LAST_SCAN: parking_lot::Mutex<Option<std::time::Instant>> = parking_lot::Mutex::new(None);
    let due = {
        let mut last = LAST_SCAN.lock();
        let due = last.is_none_or(|t| t.elapsed() > Duration::from_secs(300));
        if unknown && due {
            *last = Some(std::time::Instant::now());
        }
        due
    };
    if unknown && due {
        // Add, never drop: claude.ai connectors sometimes miss a listing, and an allow rule for an absent server is inert.
        let found = crate::app::mcp::record_health(cli::discover_mcp().await);
        let mut mcp = s.mcp.write().unwrap();
        for f in found {
            if !mcp.contains(&f) {
                mcp.push(f);
            }
        }
    }
}

pub(crate) async fn start_turn(s: AppState, id: String, prompt: String) -> Result<()> {
    let s = &s;
    let id = id.as_str();
    let names = mentions(&prompt);
    refresh_mcp_for(s, &names).await;
    let (all_links, meta, mut linked) = {
        let c = s.db.lock();
        let all = db::list_links(&c).unwrap_or_default();
        let meta = db::session_meta(&c, id).map_err(|_| Error::NotFound("No such session".into()))?;
        let lk = db::links_named(&c, &names).map_err(e500)?;
        (all, meta, lk)
    };
    // Also detect any known linked folder referenced in the prompt in plain text (without needing @)
    // Only inspect the actual user instruction before synthetic context wrappers (\n\n[...).
    // Never match the "relie" repository via plain-text unless this session's project is "relie",
    // because "relie" is the application itself and appears in normal conversational prompts.
    let user_input = prompt.split("\n\n[").next().unwrap_or(&prompt);
    let user_input_lower = user_input.to_ascii_lowercase();
    let is_relie_project = meta.project.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("relie"));
    for l in all_links {
        if let (Some(name), Some(path)) = (l["name"].as_str(), l["path"].as_str()) {
            let n_lower = name.to_ascii_lowercase();
            if n_lower == "relie" && !is_relie_project {
                // Must be explicitly @relie if outside the relie project
                continue;
            }
            // If the session has an assigned project (e.g. Website), folders outside that project require explicit @mentions.
            if meta.project.is_some() && !meta.project.as_deref().unwrap_or("").eq_ignore_ascii_case(name) {
                continue;
            }
            let is_mentioned = user_input_lower
                .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
                .any(|word| word == n_lower);
            if is_mentioned && !linked.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
                linked.push((name.to_string(), path.to_string()));
            }
        }
    }
    let db::SessionMeta { engine, cli_id: _, project, mut dirs, mcp: mut services, permission_mode, model: session_model } = meta;
    // A project's linked folders and tools come with it, as if @mentioned (tagging one is the grant); its library items are pointed to.
    let mut proj_files = Vec::new();
    let mut proj_tools = Vec::new();
    let mut ref_projects: Vec<(String, bool, Option<String>)> = Vec::new();
    if let Some(ref p) = project {
        let known = available_services(s);
        let c = s.db.lock();
        let items = db::project_items_of(&c, p).map_err(e500)?;
        let links: Vec<_> = items.iter().filter(|(k, _)| k == "link").map(|(_, r)| r.clone()).collect();
        let files: Vec<_> = items.iter().filter(|(k, _)| k == "library").map(|(_, r)| r.clone()).collect();
        let linked_projs: Vec<_> = items.iter().filter(|(k, _)| k == "project").map(|(_, r)| r.clone()).collect();

        proj_tools = db::project_tools(&c, p).map_err(e500)?.into_iter().filter(|t| known.contains(t)).collect();
        let mut names: Vec<String> = links;
        if !names.iter().any(|n| n.eq_ignore_ascii_case(p)) {
            names.push(p.clone());
        }
        for l in db::links_named(&c, &names).map_err(e500)? {
            if std::path::Path::new(&l.1).is_dir() && !dirs.contains(&l.1) && !linked.contains(&l) {
                linked.push(l);
            }
        }
        proj_files = files.into_iter().map(|f| format!("library/{f}")).collect();

        let meta_list = db::list_project_meta(&c).unwrap_or_default();
        for ref_p in linked_projs {
            let is_arch = meta_list.iter().find(|m| m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&ref_p)))
                .and_then(|m| m["archived"].as_bool()).unwrap_or(false);

            // Also grant access to linked repositories of the referenced project
            let ref_items = db::project_items_of(&c, &ref_p).unwrap_or_default();
            let mut ref_links: Vec<String> = ref_items.into_iter().filter(|(k, _)| k == "link").map(|(_, r)| r).collect();
            if !ref_links.iter().any(|n| n.eq_ignore_ascii_case(&ref_p)) {
                ref_links.push(ref_p.clone());
            }
            for l in db::links_named(&c, &ref_links).unwrap_or_default() {
                if std::path::Path::new(&l.1).is_dir() && !dirs.contains(&l.1) && !linked.contains(&l) {
                    linked.push(l);
                }
            }

            let handoff_text = Some(super::brief::build(&c, &super::brief::Opts { tldr: true, ..super::brief::Opts::for_project(Some(&ref_p)) }).unwrap_or_default())
                .filter(|t| !t.is_empty());

            ref_projects.push((ref_p, is_arch, handoff_text));
        }
    }

    // Check if the prompt references additional projects via ref:ProjectName
    for word in prompt.split_whitespace() {
        if let Some(clean_word) = word.strip_prefix("ref:") {
            let ref_clean = clean_word.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
            if !ref_clean.is_empty() && !ref_projects.iter().any(|(n, _, _)| n.eq_ignore_ascii_case(ref_clean)) {
                let c = s.db.lock();
                let meta_list = db::list_project_meta(&c).unwrap_or_default();
                let is_arch = meta_list.iter().find(|m| m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(ref_clean)))
                    .and_then(|m| m["archived"].as_bool()).unwrap_or(false);

                let ref_items = db::project_items_of(&c, ref_clean).unwrap_or_default();
                let mut ref_links: Vec<String> = ref_items.into_iter().filter(|(k, _)| k == "link").map(|(_, r)| r).collect();
                if !ref_links.iter().any(|n| n.eq_ignore_ascii_case(ref_clean)) {
                    ref_links.push(ref_clean.to_string());
                }
                for l in db::links_named(&c, &ref_links).unwrap_or_default() {
                    if std::path::Path::new(&l.1).is_dir() && !dirs.contains(&l.1) && !linked.contains(&l) {
                        linked.push(l);
                    }
                }

                let handoff_text = Some(super::brief::build(&c, &super::brief::Opts { tldr: true, ..super::brief::Opts::for_project(Some(ref_clean)) }).unwrap_or_default())
                    .filter(|t| !t.is_empty());

                ref_projects.push((ref_clean.to_string(), is_arch, handoff_text));
            }
        }
    }
    // Linked folders and services join this session for good (follow-ups keep access).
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
    // Claude in Chrome costs ~6k tokens of system prompt per turn, so it's only on when asked for: @chrome, or a
    // prompt that clearly needs a real browser. agy has no Claude in Chrome at all, so it never gets it.
    if engine == "claude" {
        if !new_services.iter().any(|m| m == cli::CHROME) && browser_intent(&prompt) {
            new_services.push(cli::CHROME.into());
        }
    } else {
        new_services.retain(|m| m != cli::CHROME);
    }
    new_services.retain(|m| !services.contains(m));
    services.extend(new_services.iter().cloned());

    let mut note = String::new();
    // Right after a redirect the CLI was killed mid-turn, so its transcript can end abruptly (no reply, a tool call
    // without its result). Say so and repeat what it was doing, so it carries on with the change instead of losing the thread.
    let turns = db::get_turns(&s.db.lock(), id).unwrap_or_default();
    if let Some(prev) = interrupted_order(&turns) {
        note += &format!(
            "\n\n[The user interrupted your previous turn mid-way. You were working on: \"{prev}\". Some of that may already be \
             done (check before redoing it). The message above redirects or adds to that task: continue from where you were, with this change.]"
        );
    }
    if !linked.is_empty() {
        // Repos with a code map get it refreshed now (changed files only) and pointed at, next to their path.
        let maps = super::links::refresh_maps(s, &linked).await;
        let list: Vec<String> = linked.iter().zip(&maps).map(|((n, p), m)| format!("- \"{n}\" (path: {p}){m}")).collect();
        note += &format!(
            "\n\nApproved project folders & repositories (granted via --add-dir; you have full read/write access; do NOT ask the user to @mention them):\n{}",
            list.join("\n")
        );
        if maps.iter().any(|m| !m.is_empty()) {
            note += "\nmap = CODEMAP.md in the workspace (the repo's key definitions with line numbers, fresh as of this turn); \
                     architecture = ARCHITECTURE.md in the repo. Read them before exploring the repo; the codemap skill says \
                     when to update ARCHITECTURE.md.";
        }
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
    if !ref_projects.is_empty() {
        note += "\n\nReferenced / linked projects attached to this task:";
        for (ref_name, is_arch, handoff_text) in &ref_projects {
            let arch_badge = if *is_arch { " [ARCHIVED REFERENCE]" } else { "" };
            note += &format!("\n- \"{ref_name}\"{arch_badge}:");
            if s.ws.join("library").join(ref_name).is_dir() {
                note += &format!(" documentation at library/{ref_name}/;");
            }
            if let Some(handoff) = handoff_text {
                note += &format!("\n  Its goals (brief.ps1 -Project \"{ref_name}\" for more):\n{handoff}");
            }
        }
    }

    // The brief: where the work on this project stands, built from the database (goals, their last events, gates,
    // claims, the Loose group, recent chats, lessons). It replaces the old next/<Project>.md handoff: Rust keeps the
    // state, so there's no file for the agent to rewrite.
    let brief_project = project.clone().or_else(|| linked.first().map(|(n, _)| n.clone()));
    {
        let c = s.db.lock();
        let brief = super::brief::build(&c, &super::brief::Opts::for_project(brief_project.as_deref())).unwrap_or_default();
        let key = brief_project.as_deref().unwrap_or("(no project)");
        note += &format!(
            "\n\nState of \"{key}\" (Relie's brief, from its database; there is no handoff file to write, Relie records what \
             happens). For more mid-turn, run the brief tool: brief.ps1 [-Goal N] [-Only goals,gates,events,claims,lessons,declined,recent,loose] [-Since 30d] [-All] [-Tldr]."
        );
        if brief.is_empty() {
            note += "\n(no goals, open steps or recent chats yet)";
        } else {
            note += &format!("\n{brief}");
        }
    }
    // Skills this message asks for with /name (this message only; checked in create/send already).
    note += &plugins::skill_note(&s.ws, &prompt).unwrap_or_default();
    // Every turn: end-of-turn continuation steps ("Next up"), kept apart from mid-task AskUserQuestion.
    // ...or, when it works toward a goal, the goal's scope and caps (enforced again in Rust when the turn ends).
    note += &super::goals::turn_rule_for_prompt(&s.db.lock(), id, &prompt);
    // Parallel sessions on the same repo: what the others have uncommitted edits in.
    note += &super::goals::claims_note(&s.db.lock(), id, &dirs);
    // Pending priorities and open decisions so the agent avoids proposing duplicates
    let pending_items = db::list_pending_items(&s.db.lock(), project.as_deref()).unwrap_or_default();
    if !pending_items.is_empty() {
        let list: Vec<String> = pending_items.iter().take(15).map(|item| format!("- {item}")).collect();
        note += &format!(
            "\n\nAlready pending in the user's Priorities / Decisions board (do NOT duplicate or re-propose these in <next-steps>):\n{}",
            list.join("\n")
        );
    }

    // If this session has prior turns in SQLite, attach a compact summary of recent turns (and dump full history
    // to disk if there are older turns) so follow-ups in the same chat keep full conversational continuity with minimal tokens.
    // Autocompact: a long chat gets archived to disk and restarted from a short digest, so the context sent with
    // every turn stays small however long the session runs.
    let turns = if !prompt.trim_start().starts_with("/compact") && compaction_due(&turns) {
        let hist_rel = archive_turns_for_rollover(s, id);
        let now = chrono::Utc::now().to_rfc3339();
        let c = s.db.lock();
        db::add_turn(&c, id, "agent", &format!("{COMPACTED} automatically (it grew long; full transcript at `{hist_rel}`)."), &now)
            .map_err(e500)?;
        let turns = db::get_turns(&c, id).unwrap_or_default();
        drop(c);
        emit(s, json!({ "type": "log", "session": id, "text": format!("🗜 Auto-compacted this chat (history saved to {hist_rel})") }));
        turns
    } else {
        turns
    };
    let prior_context = format_prior_turns(s, id, &turns);
    if !prior_context.is_empty() {
        note += &prior_context;
    }

    let compact = prompt.trim_start().starts_with("/compact");
    if compact {
        let hist_rel = archive_turns_for_rollover(s, id);
        let now = chrono::Utc::now().to_rfc3339();
        let c = s.db.lock();
        db::add_turn(&c, id, "user", &prompt, &now).map_err(e500)?;
        db::add_turn(
            &c,
            id,
            "agent",
            &format!("{COMPACTED} (full transcript saved at `{hist_rel}`)."),
            &now,
        )
        .map_err(e500)?;
        db::set_status(&c, id, "idle", &now).map_err(e500)?;
        drop(c);
        emit_session(s, id);
        return Ok(());
    }

    // Offload massive pasted dumps (> 30,000 chars) to `workspace/downloads/prompts/<id>-<ts>.md` so the ACP
    // context window stays lean.
    let (cli_user_prompt, saved_context_path) = prepare_prompt_payload(&s.ws, id, &prompt);

    let mut plugins = crate::infra::plugins::scan(&s.ws);
    if let Some(learned) = super::learned_skills::learned_plugin(&s.ws) {
        plugins.push(learned);
    }
    let mut briefing_str = super::tool_catalog::blueprint(s, &plugins, &services, project.as_deref());
    let mem_block = {
        let c = s.db.lock();
        db::list_memories(&c, project.as_deref())
            .ok()
            .map(|ms| db::format_memories_block(&ms, 2400))
            .unwrap_or_default()
    };
    if !mem_block.is_empty() {
        briefing_str.push_str("\n\n");
        briefing_str.push_str(&mem_block);
    }
    let full = prompt_for(&s.ws, id, &briefing_str, &format!("{cli_user_prompt}{note}"));
    let mcp: Vec<String> = services.iter().filter(|m| s.mcp.read().unwrap().contains(m)).cloned().collect();
    let tools = plugins::allowed_tools(&plugins, &services);
    let read_dirs = plugins::read_dirs(&plugins);
    let (default_perm, model) = {
        let st = s.settings.read().unwrap();
        // A model picked for this session wins over the engine's default in settings.
        let model = session_model.filter(|m| !m.trim().is_empty()).or_else(|| st.model_for(&engine).map(String::from));
        (st.permission_mode.clone(), model)
    };
    let perm = permission_mode.as_deref().unwrap_or(&default_perm).to_string();
    if cli::acp_command(&engine, &dirs, Some(&perm)).is_none() {
        return Err(Error::Bad("Unknown engine".into()));
    }

    // What's already uncommitted in the repos, so the files this turn touches can be told apart afterwards.
    let git_before = super::goals::snapshot(&dirs).await;
    let heads_before = super::gates::heads(&dirs).await;
    let _ = std::fs::create_dir_all(s.ws.join("scratch").join(id)); // the agent's throwaway space (prompt_for)
    let started = std::time::SystemTime::now();
    let (cancel_tx, cancel_rx) = oneshot::channel();
    {
        let mut procs = s.procs.lock();
        if procs.contains_key(id) {
            return Err(Error::Conflict("This agent is still working; stop it or wait".into()));
        }
        procs.insert(id.to_string(), Some(cancel_tx));
    }
    // From here on the slot is freed however this turn ends: an early `?`, a panic in the turn task, or teardown.
    let procs_guard = ProcsGuard::new(s, id);
    {
        let now = chrono::Utc::now().to_rfc3339();
        let c = s.db.lock();
        db::add_turn(&c, id, "user", &prompt, &now).map_err(e500)?;
        db::set_dirs(&c, id, &dirs).map_err(e500)?;
        db::set_mcp(&c, id, &services).map_err(e500)?;
        db::set_status(&c, id, "running", &now).map_err(e500)?;
        if let Ok((Some(g), _, _)) = db::session_lineage(&c, id) {
            let _ = db::auto_status(&c, g, "working", Some(id), &now);
            emit(s, json!({ "type": "goals" }));
        }
    }
    {
        let mut map = s.activity.lock();
        map.insert(id.to_string(), crate::domain::activity::TurnActivity::new());
    }
    emit(s, json!({
        "type": "session_activity",
        "session": id,
        "reset": true,
        "activity": crate::domain::activity::SessionActivitySnapshot::default()
    }));
    emit_session(s, id);
    if let Some(ref rel_file) = saved_context_path {
        emit_session_log(
            s,
            id,
            format!("📎 Saved large pasted context ({} chars) to {rel_file}", prompt.chars().count()),
        );
    }
    let tag = model.as_deref().map(|m| format!("{engine}/{m}")).unwrap_or_else(|| engine.clone());
    println!("[relie] {id} (ACP {tag}) ← {} chars", prompt.len());

    // expose all registered links to plugin tools via RELIE_LINKS.
    let links_env = db::all_links_json(&s.db.lock()).map_err(e500)?;
    let (s, id) = (s.clone(), id.to_string());
    tokio::spawn(async move {
        let procs_guard = procs_guard; // owned by the task, so a panic anywhere below still frees the slot
        // An idle limit, not a turn limit: long turns run as long as the agent keeps working over ACP.
        let idle = Duration::from_secs(s.settings.read().unwrap().agent_timeout_min as u64 * 60);
        let grants = cli::Grants {
            mcp,
            tools,
            read: read_dirs,
        };
        let mut turn_mcp = crate::app::mcp::get_acp_servers(&s, &services);
        // The token is bound to this session (guard.rs), so the server knows who is calling; `?session=` is only a label.
        let relie_mcp_url = format!("http://127.0.0.1:{}/api/mcp/relie?session={id}", s.port);
        let session_token = crate::app::session_token(&s, &id);
        turn_mcp.acp.push(json!({
            "type": "http",
            "name": "relie-backend",
            "url": &relie_mcp_url,
            "headers": [{ "name": crate::api::http::TOKEN_HEADER, "value": &session_token }]
        }));
        turn_mcp.native.insert(
            "relie-backend".into(),
            json!({
                "type": "http",
                "url": &relie_mcp_url,
                "headers": { crate::api::http::TOKEN_HEADER: &session_token }
            }),
        );
        for (name, why) in &turn_mcp.skipped {
            let fix = if why.to_ascii_lowercase().contains("auth") {
                format!(" Sign in once: run `claude` in a terminal, type /mcp, pick {name} and authenticate; the next turn picks it up.")
            } else {
                String::new()
            };
            emit_session_log(&s, &id, format!("⚠ MCP @{name} left out of this turn: {why}.{fix}"));
        }
        // Dropping the run_turn future (idle/stop) drops the child, and kill_on_drop ends the ACP process.
        let outcome = tokio::select! {
            r = acp::run_turn(
                &s,
                &id,
                AcpTurnConfig {
                    engine: &engine,
                    prompt: &full,
                    dirs: &dirs,
                    grants: &grants,
                    permission_mode: &perm,
                    model: model.as_deref(),
                    links_env: &links_env,
                    idle,
                    mcp_servers: &turn_mcp.acp,
                    claude_mcp: &turn_mcp.native,
                    claude_ai_connectors: !turn_mcp.cloud.is_empty(),
                },
            ) => r,
            reason = cancel_rx => match reason {
                Ok(crate::app::StopReason::Redirect) => Err("Redirected by user".into()),
                _ => Err("Stopped".into()),
            },
        };

        let now = chrono::Utc::now().to_rfc3339();
        // Hashed before taking the db lock: the walk is disk I/O, and most turns leave the library untouched.
        let library_fp = db::library_fingerprint(&s.ws);
        {
            let mut c = s.db.lock();
            // A finished turn's <next-steps> become Decisions (replacing this session's older ones); the reply keeps the rest.
            let (reply, steps) = match &outcome {
                Ok(out) => crate::domain::agents::split_next_steps(out),
                Err(_) => (String::new(), Vec::new()),
            };
            let (reply, parked) = crate::domain::agents::split_parked(&reply);
            let (reply, goal_status) = crate::domain::agents::split_goal_status(&reply);
            let (reply, lesson) = crate::domain::agents::split_lesson(&reply);
            let (reply, spoken) = crate::domain::agents::split_spoken(&reply);
            if let Some(sp) = spoken {
                super::talking::set_session_spoken(&id, sp);
            }
            let (role, text, status) = match &outcome {
                Ok(_) => ("agent", reply.as_str(), "idle"),
                Err(e) if e == "Redirected by user" => ("agent", REDIRECTED, "idle"),
                Err(e) => ("error", e.as_str(), "error"),
            };
            let was_closed = c
                .query_row("SELECT status FROM sessions WHERE id = ?1", [&id], |r| r.get::<_, String>(0))
                .map(|st| st == "closed")
                .unwrap_or(false);
            let saved = db::add_turn(&c, &id, role, text, &now).and_then(|_| {
                if was_closed {
                    Ok(())
                } else {
                    db::set_status(&c, &id, status, &now)
                }
            });
            if let Err(e) = saved {
                eprintln!("[relie] failed to save turn for {id}: {e}");
            }
            if outcome.is_ok() {
                let project_name: Option<String> = c.query_row("SELECT project FROM sessions WHERE id = ?1", [&id], |r| r.get(0)).ok().flatten();
                let handoff_steps = project_name
                    .as_deref()
                    .and_then(|k| handoff_path(&s.ws, k))
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .map(|md| {
                        crate::domain::agents::parse_handoff(&md)
                            .next
                            .into_iter()
                            .map(|st| st.text)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();

                let end = super::goals::TurnEnd { steps: steps.clone(), parked: parked.clone(), status: goal_status, lesson };
                match super::goals::save_steps(&c, &id, &end, &handoff_steps, &now) {
                    Ok(saved) => {
                        if steps.len() > saved {
                            println!("[relie] {id}: saved {saved} of {} next steps (duplicates, goal cap or chain limit)", steps.len());
                        }
                        emit(&s, json!({ "type": "proposals" }));
                        if !parked.is_empty() {
                            emit(&s, json!({ "type": "goals" }));
                        }
                    }
                    Err(e) => eprintln!("[relie] failed to save next steps for {id}: {e}"),
                }
            }
            // The agent may have filed new PDFs: rescan unless the library is as the last turn's rescan saw it.
            // (Startup, the Index button and jobs rescan on their own, so a skip never leaves the index older than disk.)
            static LAST_LIBRARY: parking_lot::Mutex<Option<u64>> = parking_lot::Mutex::new(None);
            let mut last = LAST_LIBRARY.lock();
            if *last != Some(library_fp) {
                match db::rescan_library(&mut c, &s.ws) {
                    Ok(_) => *last = Some(library_fp),
                    Err(e) => eprintln!("[relie] library rescan failed: {e}"),
                }
            }
        }
        super::goals::record_claims(&s, &id, git_before, started).await;
        // Commits/pushes become events, gates become Decisions, and the goal settles (waiting / open).
        super::gates::after_turn(&s, &id, heads_before).await;
        let final_snap = {
            let mut map = s.activity.lock();
            map.get_mut(&id).and_then(|act| {
                act.finish_turn();
                act.take_if_changed()
            })
        };
        emit_activity_if_changed(&s, &id, final_snap);
        procs_guard.release();
        println!("[relie] {id} → {}", if outcome.is_ok() { "done" } else { "error" });
        emit_session(&s, &id);
        emit(&s, json!({ "type": "projects" }));

        let s_batch = s.clone();
        let id_batch = id.clone();
        let ok_batch = outcome.is_ok();
        let err_batch = outcome.as_ref().err().map(|e| e.to_string());
        tokio::spawn(async move {
            super::batches::on_session_done(&s_batch, &id_batch, ok_batch, err_batch.as_deref()).await;
        });

        // Check if there is a queued follow-up prompt to run next
        let next_queued = s.queues.lock().get_mut(&id).and_then(|q| q.pop_front());
        if let Some(next_p) = next_queued {
            let remaining: Vec<String> = s.queues.lock().get(&id).map(|q| q.iter().cloned().collect()).unwrap_or_default();
            emit(&s, json!({ "type": "queue", "session": id, "queue": remaining }));
            spawn_queued_turn(s.clone(), id.clone(), next_p);
        } else if outcome.is_ok() {
            super::autopilot::nudge();
        }
    });
    Ok(())
}

/// What a turn records when a redirect stops it.
const REDIRECTED: &str = "↷ Redirected by user mid-turn.";
/// The turn a compaction (/compact or automatic) records; only what comes after it is sent with later turns.
const COMPACTED: &str = "🗜 Conversation compacted";
/// Autocompact once this many user/agent turns, or this many characters, piled up since the last compaction.
const AUTO_COMPACT_TURNS: usize = 16;
const AUTO_COMPACT_CHARS: usize = 40_000;

fn is_compaction(t: &Value) -> bool {
    t["role"] == "agent" && t["text"].as_str().is_some_and(|x| x.starts_with(COMPACTED) || x.starts_with("Conversation compacted"))
}

/// Turns after the last compaction, and (when there was one) a digest of what came before: the session's first order
/// and the last reply before compacting.
fn since_compaction(turns: &[Value]) -> (Option<String>, &[Value]) {
    let Some(i) = turns.iter().rposition(is_compaction) else {
        return (None, turns);
    };
    let usable = |t: &&Value| {
        !is_compaction(t) && t["text"] != REDIRECTED && t["text"].as_str().is_some_and(|x| !x.trim().is_empty() && !x.trim_start().starts_with("/compact"))
    };
    let before = &turns[..i];
    let first = before.iter().filter(|t| t["role"] == "user").find(usable);
    let last = before.iter().rev().filter(|t| t["role"] == "agent").find(usable);
    let mut d = String::new();
    if let Some(t) = first.and_then(|t| t["text"].as_str()) {
        d += &format!("**First order**: {}\n", t.chars().take(600).collect::<String>());
    }
    if let Some(t) = last.and_then(|t| t["text"].as_str()) {
        d += &format!("**Last reply before compacting**: {}\n", t.chars().take(1500).collect::<String>());
    }
    (Some(d), &turns[i + 1..])
}

/// Whether the chat since its last compaction is long enough to compact before this turn.
fn compaction_due(turns: &[Value]) -> bool {
    let (_, recent) = since_compaction(turns);
    let talk: Vec<&str> =
        recent.iter().filter(|t| t["role"] == "user" || t["role"] == "agent").filter_map(|t| t["text"].as_str()).collect();
    talk.len() > AUTO_COMPACT_TURNS || talk.iter().map(|t| t.chars().count()).sum::<usize>() > AUTO_COMPACT_CHARS
}

/// The order the agent was working on when the user redirected it: set only when the last turn is a redirect stop.
fn interrupted_order(turns: &[Value]) -> Option<String> {
    let (last, before) = turns.split_last()?;
    if last["role"] != "agent" || last["text"] != REDIRECTED {
        return None;
    }
    let order = before.iter().rev().find(|t| t["role"] == "user")?["text"].as_str()?;
    // ponytail: the first 1500 chars; the full order is still in the CLI transcript and the History panel.
    Some(order.chars().take(1500).collect())
}

/// A session's claimed `procs` slot. `release()` frees it on the normal path; if the guard is dropped while still
/// armed (an early return after claiming, or the turn task panicking), `Drop` frees the slot and, when the session
/// is still marked `running`, records an error turn and sets it to `error`, so the session doesn't answer
/// "still working" forever. Drop never panics: it tolerates poisoned locks, since a panic while unwinding aborts.
struct ProcsGuard {
    s: AppState,
    id: String,
    armed: bool,
}

impl ProcsGuard {
    fn new(s: &AppState, id: &str) -> Self {
        Self { s: s.clone(), id: id.to_string(), armed: true }
    }

    /// Frees the slot (normal teardown).
    fn release(mut self) {
        self.armed = false;
        self.s.procs.lock().remove(&self.id);
    }
}

impl Drop for ProcsGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.s.procs.lock().remove(&self.id);
        let panicked = std::thread::panicking();
        eprintln!("[relie] {}: turn ended without teardown{}; freed its slot", self.id, if panicked { " (panic)" } else { "" });
        let now = chrono::Utc::now().to_rfc3339();
        let session = {
            let c = self.s.db.lock();
            let running = c
                .query_row("SELECT status FROM sessions WHERE id = ?1", [&self.id], |r| r.get::<_, String>(0))
                .is_ok_and(|st| st == "running");
            if running {
                let why = if panicked { "Internal error: the turn crashed. Send the order again." } else { "Internal error: the turn could not start." };
                let _ = db::add_turn(&c, &self.id, "error", why, &now);
                let _ = db::set_status(&c, &self.id, "error", &now);
            }
            db::get_session(&c, &self.id).ok().flatten()
        };
        if let Some(session) = session {
            emit(&self.s, json!({ "type": "session", "session": session }));
        }
    }
}

fn spawn_queued_turn(s: AppState, id: String, prompt: String) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        if let Err(e) = start_turn(s, id, prompt).await {
            eprintln!("[relie] queued turn failed: {e}");
        }
    });
}

// ---------- permissions management ----------

/// Returns the current permissions granted to session `id`, plus all available links and services.
pub fn get_permissions(s: &AppState, id: &str) -> Result<Value> {
    let c = s.db.lock();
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
    if let Some(m) = &mcp {
        let known = available_services(s);
        if let Some(bad) = m.iter().find(|x| !known.contains(x)) {
            return Err(Error::Bad(format!("Unknown service: {bad}")));
        }
    }
    {
        let c = s.db.lock();
        let meta = db::session_meta(&c, id).map_err(|_| Error::NotFound("No such session".into()))?;
        // Folders become --add-dir: validate newly added folders exist in full, while allowing
        // stale/deleted dirs already in meta.dirs so they don't block other permission updates.
        if let Some(ref d) = dirs {
            if let Some(bad) = d.iter().find(|dir| {
                !meta.dirs.iter().any(|existing| existing.eq_ignore_ascii_case(dir))
                    && (!std::path::Path::new(dir.as_str()).is_absolute()
                        || !std::path::Path::new(dir.as_str()).is_dir())
            }) {
                return Err(Error::Bad(format!("Not an existing folder (full path needed): {bad}")));
            }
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
        let is_running = s.procs.lock().contains_key(id);
        if !is_running && !prompt.trim().is_empty() {
            start_turn(s.clone(), id.to_string(), prompt).await?;
        }
    }
    get_permissions(s, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_note_names_the_interrupted_order() {
        let t = |role: &str, text: &str| json!({ "role": role, "text": text });
        let turns = [t("user", "build the API"), t("agent", "done"), t("user", "now the reports page"), t("agent", REDIRECTED)];
        assert_eq!(interrupted_order(&turns).as_deref(), Some("now the reports page"));
        assert_eq!(interrupted_order(&turns[..3]), None, "only right after a redirect");
        assert_eq!(interrupted_order(&[]), None);
    }

    #[tokio::test]
    async fn redirect_jumps_the_queue_and_stops_the_turn() {
        let (s, ws) = test_app_state("redirect");
        crate::infra::db::create_session(&s.db.lock(), "sess-r", "R", "claude", None, "now").unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        s.procs.lock().insert("sess-r".into(), Some(tx));
        s.queues.lock().entry("sess-r".into()).or_default().push_back("queued later".into());
        send(&s, "sess-r", "use Postgres instead".into(), Some(true), None).await.unwrap();
        assert!(matches!(rx.await, Ok(crate::app::StopReason::Redirect)));
        let q: Vec<String> = s.queues.lock()["sess-r"].iter().cloned().collect();
        assert_eq!(q, ["use Postgres instead", "queued later"], "the redirect runs next, the queue keeps its order");
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn queue_waits_behind_a_running_turn_without_stopping_it() {
        let (s, ws) = test_app_state("queue-busy");
        crate::infra::db::create_session(&s.db.lock(), "sess-q", "Q", "claude", None, "now").unwrap();
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        s.procs.lock().insert("sess-q".into(), Some(tx));
        let out = send(&s, "sess-q", "then bump the version".into(), None, Some(true)).await.unwrap();
        assert_eq!(out["queued"], true);
        assert_eq!(get_queue(&s, "sess-q"), ["then bump the version"]);
        assert!(rx.try_recv().is_err(), "queuing must not stop the running turn");
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn procs_guard_frees_the_slot_on_release() {
        let (s, ws) = test_app_state("guard-release");
        s.procs.lock().insert("sess-g".into(), None);
        ProcsGuard::new(&s, "sess-g").release();
        assert!(!s.procs.lock().contains_key("sess-g"));
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn procs_guard_frees_the_slot_when_the_turn_panics() {
        let (s, ws) = test_app_state("guard-panic");
        crate::infra::db::create_session(&s.db.lock(), "sess-p", "P", "claude", None, "now").unwrap();
        crate::infra::db::set_status(&s.db.lock(), "sess-p", "running", "now").unwrap();
        s.procs.lock().insert("sess-p".into(), None);
        let guard = ProcsGuard::new(&s, "sess-p");
        let task = tokio::spawn(async move {
            let _guard = guard;
            panic!("boom");
        });
        assert!(task.await.unwrap_err().is_panic());
        assert!(!s.procs.lock().contains_key("sess-p"), "a panic must not wedge the session");
        let status: String = s.db.lock().query_row("SELECT status FROM sessions WHERE id = 'sess-p'", [], |r| r.get(0)).unwrap();
        assert_eq!(status, "error");
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn procs_guard_dropped_early_leaves_an_idle_session_alone() {
        let (s, ws) = test_app_state("guard-early");
        crate::infra::db::create_session(&s.db.lock(), "sess-e", "E", "claude", None, "now").unwrap();
        s.procs.lock().insert("sess-e".into(), None);
        drop(ProcsGuard::new(&s, "sess-e"));
        assert!(!s.procs.lock().contains_key("sess-e"));
        let status: String = s.db.lock().query_row("SELECT status FROM sessions WHERE id = 'sess-e'", [], |r| r.get(0)).unwrap();
        assert_ne!(status, "error", "only a session left `running` is marked failed");
        let _ = std::fs::remove_dir_all(&ws);
    }

    /// A fresh workspace per test (`tag`), so tests running in parallel don't delete each other's.
    fn test_app_state(tag: &str) -> (AppState, std::path::PathBuf) {
        let ws = std::env::temp_dir().join(format!("relie-sess-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("next")).unwrap();
        std::fs::create_dir_all(ws.join("library/Alpha")).unwrap();
        let db = crate::infra::db::open(&ws).unwrap();
        let s = AppState {
            ws: ws.clone(),
            db: std::sync::Arc::new(parking_lot::Mutex::new(db)),
            procs: Default::default(),
            events: tokio::sync::broadcast::channel(8).0,
            sse: Default::default(),
            mcp: Default::default(),
            port: 0,
            token: "t".into(), agent_token: "agent-t".into(), talk_token: "talk-t".into(), session_tokens: Default::default(),
            settings: Default::default(),
            approvals: Default::default(),
            queues: Default::default(),
            activity: Default::default(),
        };
        (s, ws)
    }

    #[test]
    fn project_archival_and_linking() {
        let (s, ws) = test_app_state("archival");

        // 1. Create project Alpha and add a task for it
        update_project(&s, "Alpha", Some("Software"), Some(false), None).unwrap();
        crate::app::tasks::add(&s, &json!({ "title": "Alpha Task 1", "project": "Alpha" })).unwrap();
        let tasks = crate::app::tasks::list(&s, false).unwrap();
        assert_eq!(tasks["tasks"].as_array().unwrap().len(), 1);

        // 2. Archive Alpha -> tasks are archived
        update_project(&s, "Alpha", None, Some(true), None).unwrap();
        let active_tasks = crate::app::tasks::list(&s, false).unwrap();
        assert_eq!(active_tasks["tasks"].as_array().unwrap().len(), 0);
        let all_tasks = crate::app::tasks::list(&s, true).unwrap();
        assert_eq!(all_tasks["tasks"].as_array().unwrap().len(), 1);

        // 3. Unarchive Alpha -> tasks reopen
        update_project(&s, "Alpha", None, Some(false), None).unwrap();
        let reopened_tasks = crate::app::tasks::list(&s, false).unwrap();
        assert_eq!(reopened_tasks["tasks"].as_array().unwrap().len(), 1);

        // 4. Create an archived project Legacy and link it to Alpha
        update_project(&s, "Legacy", Some("Software"), Some(true), None).unwrap();
        let tag_res = tag(&s, "project", "Legacy", "Alpha").unwrap();
        assert_eq!(tag_res["kind"], "project");
        assert_eq!(tag_res["ref"], "Legacy");
        assert_eq!(tag_res["project"], "Alpha");

        // Verify it shows in project_items
        let c = s.db.lock();
        let items = db::project_items_of(&c, "Alpha").unwrap();
        assert!(items.iter().any(|(k, r)| k == "project" && r == "Legacy"));

        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn autocompact_triggers_and_keeps_a_digest() {
        let turn = |role: &str, text: &str| json!({ "role": role, "text": text });
        let mut turns: Vec<Value> = (0..8).flat_map(|i| [turn("user", &format!("order {i}")), turn("agent", &format!("reply {i}"))]).collect();
        assert!(!compaction_due(&turns), "16 short turns is not long yet");
        turns.push(turn("user", "order 8"));
        assert!(compaction_due(&turns));
        assert!(compaction_due(&[turn("user", &"x".repeat(AUTO_COMPACT_CHARS + 1))]), "one huge paste counts too");
        turns.push(turn("agent", &format!("{COMPACTED} automatically (…)")));
        turns.push(turn("user", "after"));
        assert!(!compaction_due(&turns), "only what came after the last compaction counts");
        let (digest, rest) = since_compaction(&turns);
        let digest = digest.unwrap();
        assert!(digest.contains("order 0") && digest.contains("reply 7"), "{digest}");
        assert_eq!(rest.len(), 1);
        // legacy /compact marker still counts
        let legacy = [turn("user", "first"), turn("user", "/compact"), turn("agent", "Conversation compacted (old)")];
        assert!(since_compaction(&legacy).0.unwrap().contains("first"));
    }

    #[test]
    fn format_prior_turns_keeps_recent_context_compact() {
        let (s, ws) = test_app_state("prior-turns");
        let t = |role: &str, text: &str| json!({ "role": role, "text": text });
        assert!(format_prior_turns(&s, "s1", &[]).is_empty());

        let turns = [
            t("user", "First question"),
            t("agent", "First answer"),
            t("user", "Follow-up question"),
            t("agent", REDIRECTED),
        ];
        let summary = format_prior_turns(&s, "s1", &turns);
        assert!(summary.contains("**User**: First question"));
        assert!(summary.contains("**Agent**: First answer"));
        assert!(summary.contains("**User**: Follow-up question"));
        assert!(!summary.contains(REDIRECTED));
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn closing_running_goal_session_settles_goal_status() {
        let (s, ws) = test_app_state("close-goal");
        let mut rx = s.events.subscribe();
        let g = {
            let c = s.db.lock();
            let g = db::add_goal(&c, Some("Alpha"), "Goal", "", "", "t0").unwrap();
            db::create_session(&c, "sess-1", "t", "claude", Some("Alpha"), "t0").unwrap();
            db::set_lineage(&c, "sess-1", Some(g), None, 0).unwrap();
            db::set_status(&c, "sess-1", "running", "t1").unwrap();
            db::auto_status(&c, g, "working", Some("sess-1"), "t1").unwrap();
            g
        };

        close(&s, "sess-1");

        let goal = db::get_goal(&s.db.lock(), g).unwrap().unwrap();
        assert_eq!(goal.status, "open");
        let mut types = Vec::new();
        while let Ok(msg) = rx.try_recv() {
            let v: Value = serde_json::from_str(&msg).unwrap();
            if let Some(t) = v["type"].as_str() {
                types.push(t.to_string());
            }
        }
        assert!(types.contains(&"session".to_string()));
        assert!(types.contains(&"goals".to_string()));
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn pick_project_snaps_misspellings_and_gates_new() {
        let names: Vec<String> = ["MyWorkspace", "TripParis", "TaxPrep", "Relie", "Frontend", "General"].iter().map(|x| x.to_string()).collect();
        let ex = |n: &str| Ok(ProjectPick::Existing(n.to_string()));
        assert_eq!(pick_project(&names, "myworkspace", false), ex("MyWorkspace"));
        assert_eq!(pick_project(&names, "MyWorkspce", false), ex("MyWorkspace"));
        assert_eq!(pick_project(&names, "my workspace", false), ex("MyWorkspace"));
        assert_eq!(pick_project(&names, "trip paris", false), ex("TripParis"));
        assert_eq!(pick_project(&names, "p:tax prep", false), ex("TaxPrep"));
        assert_eq!(pick_project(&names, "Riley", false), Err(pick_project(&names, "Riley", false).unwrap_err()));
        // A near-duplicate never becomes a new project, even when asked.
        assert_eq!(pick_project(&names, "MyWorkspce", true), ex("MyWorkspace"));
        // Unknown name: an error for the model unless the user asked for a new project.
        let err = pick_project(&names, "Garden Plans", false).unwrap_err();
        assert!(err.contains("new_project: true"), "{err}");
        assert_eq!(pick_project(&names, "garden plans", true), Ok(ProjectPick::New("GardenPlans".into())));
    }

    #[tokio::test]
    async fn approving_non_goal_step_spawns_child_linked_to_originator() {
        let (s, ws) = test_app_state("approve-non-goal");
        let pid = {
            let c = s.db.lock();
            crate::infra::db::create_session(&c, "sess-nongoal", "Explore", "claude", Some("relie"), "now").unwrap();
            let end = super::super::goals::TurnEnd {
                steps: vec!["Check the logs".into()],
                parked: vec![],
                status: None,
                lesson: None,
            };
            super::super::goals::save_steps(&c, "sess-nongoal", &end, &[], "now").unwrap();
            c.query_row("SELECT id FROM proposals WHERE session_id = 'sess-nongoal'", [], |r| r.get::<_, i64>(0)).unwrap()
        };

        let out = approve_proposal(&s, pid, None, None, false).await.unwrap();
        let child_id = out["session"]["id"].as_str().expect("spawned child session id").to_string();
        assert_ne!(child_id, "sess-nongoal");
        assert_eq!(out["session"]["parentId"], "sess-nongoal");
        assert!(out["session"]["goalId"].is_null());

        let count: i64 = s.db.lock().query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 2, "should spawn a new child session linked to the originator");
        let (goal_id, parent_id, depth) = crate::infra::db::session_lineage(&s.db.lock(), &child_id).unwrap();
        assert_eq!(goal_id, None);
        assert_eq!(parent_id.as_deref(), Some("sess-nongoal"));
        assert_eq!(depth, 1);

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn infer_project_from_links_and_dirs_cases() {
        let (s, ws) = test_app_state("infer-proj");
        {
            let c = s.db.lock();
            db::add_link(&c, "Relie", r"C:\repos\relie", "now").unwrap();
            db::add_link(&c, "RelieUI", r"C:\repos\relie\ui", "now").unwrap();
            db::add_link(&c, "Emagnas", r"C:\repos\Emagnas", "now").unwrap();
            db::tag_project_item(&c, "link", "Relie", Some("Engineering")).unwrap();
            db::tag_project_item(&c, "link", "RelieUI", Some("Engineering")).unwrap();
            db::tag_project_item(&c, "link", "Emagnas", Some("Emagnas")).unwrap();

            assert_eq!(
                infer_project_from_links_and_dirs(&c, "fix bug in @relie", &[]),
                Some("Engineering".into())
            );
            assert_eq!(
                infer_project_from_links_and_dirs(&c, "fix @relie and @relieui", &[]),
                Some("Engineering".into())
            );
            assert_eq!(
                infer_project_from_links_and_dirs(&c, "sync @relie and @emagnas", &[]),
                None,
                "ambiguous across two projects"
            );
            assert_eq!(
                infer_project_from_links_and_dirs(&c, "check @gmail and @relie", &[]),
                Some("Engineering".into()),
                "non-link mentions do not block inference"
            );
            assert_eq!(
                infer_project_from_links_and_dirs(&c, "fix the bug", &["C:/repos/relie/".into()]),
                Some("Engineering".into())
            );
            assert_eq!(
                infer_project_from_links_and_dirs(&c, "fix @emagnas", &[r"C:\repos\relie".into()]),
                None,
                "conflict between @mention and dirs is ambiguous"
            );
            assert_eq!(
                infer_project_from_links_and_dirs(
                    &c,
                    "fix @relie\n\n[This is a next step...]\nmentioned @emagnas earlier",
                    &[]
                ),
                Some("Engineering".into()),
                "synthetic context after next-step marker should not cause ambiguity"
            );
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn create_with_infers_from_link_and_inherits_from_goal() {
        let (s, ws) = test_app_state("create-infer");
        let goal_id = {
            let c = s.db.lock();
            db::add_link(&c, "Relie", r"C:\repos\relie", "now").unwrap();
            db::tag_project_item(&c, "link", "Relie", Some("Engineering")).unwrap();
            db::add_goal(&c, Some("Engineering"), "Ship fix", "tests pass", "", "now").unwrap()
        };

        // 1. Infers project from @<link> when no explicit project or p: tag is given.
        let inferred = create_with(
            &s,
            "investigate @relie issue".into(),
            None,
            None,
            None,
            &[],
            &[],
            Lineage::default(),
        )
        .await
        .unwrap();
        assert_eq!(inferred["session"]["project"], "Engineering");

        // 2. Explicit p: tag wins over @<link> inference.
        let explicit = create_with(
            &s,
            "p:Personal investigate @relie issue".into(),
            None,
            None,
            None,
            &[],
            &[],
            Lineage::default(),
        )
        .await
        .unwrap();
        assert_eq!(explicit["session"]["project"], "Personal");

        // 3. Inherits project from goal_id when session project is missing.
        let from_goal = create_with(
            &s,
            "continue goal work".into(),
            None,
            None,
            None,
            &[],
            &[],
            Lineage { goal: Some(goal_id), ..Default::default() },
        )
        .await
        .unwrap();
        assert_eq!(from_goal["session"]["project"], "Engineering");

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn update_permissions_allows_stale_existing_dirs_but_rejects_new_missing_dirs() {
        let (s, ws) = test_app_state("sess-perms");
        let valid_dir = ws.join("valid-repo");
        std::fs::create_dir_all(&valid_dir).unwrap();
        let stale_dir = ws.join("deleted-repo").display().to_string();
        let valid_str = valid_dir.display().to_string();

        {
            let c = s.db.lock();
            db::create_session(&c, "s-perm", "Test", "claude", None, "2026-12-01T00:00:00Z").unwrap();
            db::set_dirs(&c, "s-perm", std::slice::from_ref(&stale_dir)).unwrap();
        }

        // Adding a valid folder succeeds even when a stale folder is already in meta.dirs.
        let res = update_permissions(
            &s,
            "s-perm",
            Some(vec![stale_dir.clone(), valid_str.clone()]),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(res["dirs"], json!([stale_dir, valid_str]));

        // Adding a genuinely non-existent folder still fails with the full-path error.
        let new_missing = ws.join("never-existed").display().to_string();
        let err = update_permissions(
            &s,
            "s-perm",
            Some(vec![valid_str.clone(), new_missing.clone()]),
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, Error::Bad(ref m) if m.contains("Not an existing folder (full path needed)")),
            "unexpected err: {err:?}"
        );

        let _ = std::fs::remove_dir_all(&ws);
    }
}
