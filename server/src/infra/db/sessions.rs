//! Agent sessions and their turns.
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

pub fn create_session(c: &Connection, id: &str, title: &str, engine: &str, project: Option<&str>, now: &str) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO sessions (id, title, engine, status, created_at, updated_at, project) VALUES (?1, ?2, ?3, 'idle', ?4, ?4, ?5)",
        params![id, title, engine, now, project],
    )?;
    Ok(())
}

pub fn add_turn(c: &Connection, session: &str, role: &str, text: &str, now: &str) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO turns (session_id, role, text, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![session, role, text, now],
    )?;
    let turn_id = c.last_insert_rowid();
    super::recall::index_turn(c, turn_id, session, role, text)?;
    c.execute("UPDATE sessions SET updated_at = ?2 WHERE id = ?1", params![session, now])?;
    Ok(())
}

/// A finishing turn (idle/error) never overrides 'closed'; running (reopen) and closed always apply.
pub fn set_status(c: &Connection, session: &str, status: &str, now: &str) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE sessions SET status = ?2, updated_at = ?3
         WHERE id = ?1 AND (status != 'closed' OR ?2 IN ('running', 'closed'))",
        params![session, status, now],
    )?;
    Ok(())
}

pub fn set_cli_id(c: &Connection, session: &str, cli_id: &str) -> rusqlite::Result<()> {
    c.execute("UPDATE sessions SET cli_id = ?2 WHERE id = ?1", params![session, cli_id])?;
    Ok(())
}

pub struct SessionMeta {
    pub engine: String,
    #[allow(dead_code)]
    pub cli_id: Option<String>,
    pub project: Option<String>,
    /// Linked folders this agent may use.
    pub dirs: Vec<String>,
    /// MCP servers this agent may use.
    pub mcp: Vec<String>,
    /// Permission mode override ("acceptEdits" | "bypassPermissions" | None).
    pub permission_mode: Option<String>,
    /// Model override (None = the engine's default model from settings).
    pub model: Option<String>,
}

/// What's needed to run the next turn of a session.
pub fn session_meta(c: &Connection, session: &str) -> rusqlite::Result<SessionMeta> {
    c.query_row("SELECT engine, cli_id, dirs, mcp, project, permission_mode, model FROM sessions WHERE id = ?1", [session], |r| {
        let (dirs, mcp): (String, String) = (r.get(2)?, r.get(3)?);
        Ok(SessionMeta {
            engine: r.get(0)?,
            cli_id: r.get(1)?,
            dirs: serde_json::from_str(&dirs).unwrap_or_default(),
            mcp: serde_json::from_str(&mcp).unwrap_or_default(),
            project: r.get(4)?,
            permission_mode: r.get(5)?,
            model: r.get(6)?,
        })
    })
}

pub fn set_model(c: &Connection, session: &str, model: Option<&str>) -> rusqlite::Result<()> {
    c.execute("UPDATE sessions SET model = ?2 WHERE id = ?1", params![session, model])?;
    Ok(())
}

pub fn set_mcp(c: &Connection, session: &str, mcp: &[String]) -> rusqlite::Result<()> {
    c.execute("UPDATE sessions SET mcp = ?2 WHERE id = ?1", params![session, json!(mcp).to_string()])?;
    Ok(())
}

pub fn set_dirs(c: &Connection, session: &str, dirs: &[String]) -> rusqlite::Result<()> {
    c.execute("UPDATE sessions SET dirs = ?2 WHERE id = ?1", params![session, json!(dirs).to_string()])?;
    Ok(())
}

pub fn set_permission_mode(c: &Connection, session: &str, mode: Option<&str>) -> rusqlite::Result<()> {
    c.execute("UPDATE sessions SET permission_mode = ?2 WHERE id = ?1", params![session, mode])?;
    Ok(())
}

pub const SESSION_COLS: &str = "id, title, engine, status, created_at, updated_at, project,
  (SELECT text FROM turns t WHERE t.session_id = s.id AND t.role != 'user' ORDER BY t.id DESC LIMIT 1), permission_mode, goal_id, parent_id,
  (SELECT short FROM titles tt WHERE tt.kind = 'session' AND tt.ref_id = s.id)";

pub fn session_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?, "engine": r.get::<_, String>(2)?,
        "status": r.get::<_, String>(3)?, "createdAt": r.get::<_, String>(4)?, "updatedAt": r.get::<_, String>(5)?,
        "project": r.get::<_, Option<String>>(6)?,
        "last": r.get::<_, Option<String>>(7)?,
        "permissionMode": r.get::<_, Option<String>>(8)?,
        "goalId": r.get::<_, Option<i64>>(9)?,
        "parentId": r.get::<_, Option<String>>(10)?,
        "shortTitle": r.get::<_, Option<String>>(11)?,
    }))
}

pub fn list_projects(c: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut st = c.prepare(
        "SELECT name FROM (
           SELECT project AS name FROM sessions WHERE project IS NOT NULL AND project != ''
           UNION SELECT project AS name FROM project_items
           UNION SELECT name FROM projects WHERE deleted = 0
         )
         WHERE name COLLATE NOCASE NOT IN (SELECT name FROM projects WHERE deleted != 0)
         ORDER BY 1",
    )?;
    let rows = st.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

pub fn list_deleted_projects(c: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut st = c.prepare("SELECT name FROM projects WHERE deleted != 0 ORDER BY name COLLATE NOCASE")?;
    let rows = st.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

pub fn list_project_meta(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare("SELECT name, category, archived != 0, tools, updated_at FROM projects WHERE deleted = 0 ORDER BY name COLLATE NOCASE")?;
    let rows = st.query_map([], |r| {
        let tools: Value = serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_else(|_| json!([]));
        Ok(json!({
            "name": r.get::<_, String>(0)?,
            "category": r.get::<_, String>(1)?,
            "archived": r.get::<_, bool>(2)?,
            "tools": tools,
            "updatedAt": r.get::<_, Option<String>>(4)?.unwrap_or_default()
        }))
    })?;
    rows.collect()
}

/// Latest activity timestamp (ISO-8601) per lowercase project name across all sessions (open & closed) and project metadata.
pub fn project_activity(c: &Connection) -> rusqlite::Result<std::collections::HashMap<String, String>> {
    let mut out = std::collections::HashMap::new();
    let mut st = c.prepare(
        "SELECT lower(project), MAX(updated_at) FROM sessions WHERE project IS NOT NULL AND project != '' GROUP BY lower(project)",
    )?;
    for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        if let Ok((proj, ts)) = row {
            if !ts.is_empty() {
                out.insert(proj, ts);
            }
        }
    }
    let mut st2 = c.prepare("SELECT lower(name), updated_at FROM projects WHERE updated_at IS NOT NULL AND updated_at != ''")?;
    for row in st2.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        if let Ok((proj, ts)) = row {
            let entry = out.entry(proj).or_default();
            if ts > *entry {
                *entry = ts;
            }
        }
    }
    Ok(out)
}

pub fn set_project_meta(c: &Connection, name: &str, category: Option<&str>, archived: Option<bool>, now: &str) -> rusqlite::Result<()> {
    let existing: Option<(String, bool, bool)> = c
        .query_row("SELECT category, archived != 0, deleted != 0 FROM projects WHERE name = ?1 COLLATE NOCASE", [name], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .ok();
    let cat = category.map(str::to_string).unwrap_or_else(|| existing.as_ref().map(|e| e.0.clone()).unwrap_or_default());
    let arch = archived.unwrap_or_else(|| existing.as_ref().is_some_and(|e| e.1 && !e.2));
    c.execute(
        "INSERT INTO projects (name, category, archived, deleted, updated_at) VALUES (?1, ?2, ?3, 0, ?4)
         ON CONFLICT(name) DO UPDATE SET category = excluded.category, archived = excluded.archived, deleted = 0, updated_at = excluded.updated_at",
        params![name, cat, i32::from(arch), now],
    )?;
    Ok(())
}

/// Soft-deletes a project from the active/archived list while preserving all files, sessions, goals, and items for relinking.
pub fn delete_project(c: &Connection, name: &str, now: &str) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO projects (name, deleted, updated_at) VALUES (?1, 1, ?2)
         ON CONFLICT(name) DO UPDATE SET deleted = 1, updated_at = excluded.updated_at",
        params![name, now],
    )?;
    Ok(())
}

/// The services a project's tasks get without an @mention.
pub fn project_tools(c: &Connection, name: &str) -> rusqlite::Result<Vec<String>> {
    let raw: Option<String> = c.query_row("SELECT tools FROM projects WHERE name = ?1 COLLATE NOCASE", [name], |r| r.get(0)).optional()?;
    Ok(raw.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
}

pub fn set_project_tools(c: &Connection, name: &str, tools: &[String], now: &str) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO projects (name, updated_at, tools) VALUES (?1, ?2, ?3)
         ON CONFLICT(name) DO UPDATE SET tools = excluded.tools, updated_at = excluded.updated_at",
        params![name, now, serde_json::to_string(tools).unwrap_or_else(|_| "[]".into())],
    )?;
    Ok(())
}

/// Renames a project across `projects` and every referencing table (`sessions`, `project_items`, `goals`, `tasks`, `jobs`, `parked`, `declined`).
pub fn rename_project(c: &Connection, old_name: &str, new_name: &str, now: &str) -> rusqlite::Result<()> {
    if !old_name.eq_ignore_ascii_case(new_name) {
        c.execute("DELETE FROM projects WHERE name = ?1 COLLATE NOCASE AND deleted != 0", [new_name])?;
        // Merging into a live project: it keeps its own metadata; the old row goes.
        c.execute(
            "DELETE FROM projects WHERE name = ?1 COLLATE NOCASE AND EXISTS (SELECT 1 FROM projects WHERE name = ?2 COLLATE NOCASE)",
            params![old_name, new_name],
        )?;
    }
    let updated = c.execute(
        "UPDATE projects SET name = ?2, deleted = 0, updated_at = ?3 WHERE name = ?1 COLLATE NOCASE",
        params![old_name, new_name, now],
    )?;
    if updated == 0 {
        c.execute("INSERT OR IGNORE INTO projects (name, deleted, updated_at) VALUES (?1, 0, ?2)", params![new_name, now])?;
    }
    c.execute("UPDATE sessions SET project = ?2 WHERE project = ?1 COLLATE NOCASE", params![old_name, new_name])?;
    c.execute("UPDATE OR IGNORE project_items SET project = ?2 WHERE project = ?1 COLLATE NOCASE", params![old_name, new_name])?;
    c.execute("DELETE FROM project_items WHERE project = ?1 COLLATE NOCASE AND project != ?2", params![old_name, new_name])?;
    c.execute("UPDATE OR IGNORE project_items SET ref = ?2 WHERE kind = 'project' AND ref = ?1 COLLATE NOCASE", params![old_name, new_name])?;
    c.execute("DELETE FROM project_items WHERE kind = 'project' AND ref = ?1 COLLATE NOCASE AND ref != ?2", params![old_name, new_name])?;
    c.execute("UPDATE goals SET project = ?2 WHERE project = ?1 COLLATE NOCASE", params![old_name, new_name])?;
    c.execute("UPDATE tasks SET project = ?2 WHERE project = ?1 COLLATE NOCASE", params![old_name, new_name])?;
    c.execute("UPDATE jobs SET project = ?2 WHERE project = ?1 COLLATE NOCASE", params![old_name, new_name])?;
    c.execute("UPDATE parked SET project = ?2 WHERE project = ?1 COLLATE NOCASE", params![old_name, new_name])?;
    c.execute("UPDATE declined SET project = ?2 WHERE project = ?1 COLLATE NOCASE", params![old_name, new_name])?;
    Ok(())
}

/// Every link / library item filed under a project, as {kind, ref, project}.
pub fn list_project_items(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare("SELECT kind, ref, project FROM project_items ORDER BY project, kind, ref")?;
    let rows = st.query_map([], |r| {
        Ok(json!({ "kind": r.get::<_, String>(0)?, "ref": r.get::<_, String>(1)?, "project": r.get::<_, String>(2)? }))
    })?;
    rows.collect()
}

/// (kind, ref) of everything filed under `project` (case-insensitive, like the p: picker).
pub fn project_items_of(c: &Connection, project: &str) -> rusqlite::Result<Vec<(String, String)>> {
    let mut st = c.prepare("SELECT kind, ref FROM project_items WHERE project = ?1 COLLATE NOCASE ORDER BY kind, ref")?;
    let rows = st.query_map([project], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

/// Files an item under `project`, or takes it out with None.
pub fn tag_project_item(c: &Connection, kind: &str, rf: &str, project: Option<&str>) -> rusqlite::Result<()> {
    match project {
        Some(p) => {
            if kind != "project" {
                c.execute("DELETE FROM project_items WHERE kind = ?1 AND ref = ?2", params![kind, rf])?;
            }
            c.execute(
                "INSERT OR REPLACE INTO project_items (kind, ref, project) VALUES (?1, ?2, ?3)",
                params![kind, rf, p],
            )?;
        }
        None => {
            c.execute("DELETE FROM project_items WHERE kind = ?1 AND ref = ?2", params![kind, rf])?;
        }
    }
    Ok(())
}

/// Takes an item out from a specific project.
#[allow(dead_code)]
pub fn untag_project_item(c: &Connection, kind: &str, rf: &str, project: &str) -> rusqlite::Result<()> {
    c.execute("DELETE FROM project_items WHERE kind = ?1 AND ref = ?2 AND project = ?3 COLLATE NOCASE", params![kind, rf, project]).map(|_| ())
}

/// Moves a session to another project cubicle (None = General). False when there's no such session.
pub fn set_session_project(c: &Connection, id: &str, project: Option<&str>) -> rusqlite::Result<bool> {
    Ok(c.execute("UPDATE sessions SET project = ?2 WHERE id = ?1", params![id, project])? == 1)
}

/// The item moved (a library file renamed): its tag follows it.
pub fn move_project_item(c: &Connection, kind: &str, from: &str, to: &str) -> rusqlite::Result<()> {
    c.execute("UPDATE OR REPLACE project_items SET ref = ?3 WHERE kind = ?1 AND ref = ?2", params![kind, from, to]).map(|_| ())
}


pub fn get_session(c: &Connection, id: &str) -> rusqlite::Result<Option<Value>> {
    let mut st = c.prepare(&format!("SELECT {SESSION_COLS} FROM sessions s WHERE id = ?1"))?;
    let mut rows = st.query_map([id], session_json)?;
    rows.next().transpose()
}

/// open = everything not closed (the Office); closed = History. Newest first.
/// ponytail: LIKE scan over titles; add FTS on turns if history gets huge.
pub fn list_sessions(c: &Connection, open: bool, q: Option<&str>, limit: i64) -> rusqlite::Result<Vec<Value>> {
    let op = if open { "!=" } else { "=" };
    let mut st = c.prepare(&format!(
        "SELECT {SESSION_COLS} FROM sessions s WHERE status {op} 'closed' AND title LIKE ?1
         ORDER BY created_at DESC LIMIT ?2"
    ))?;
    let rows = st.query_map(params![format!("%{}%", q.unwrap_or("")), limit], session_json)?;
    rows.collect()
}

pub fn get_turns(c: &Connection, session: &str) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare("SELECT id, role, text, created_at FROM turns WHERE session_id = ?1 ORDER BY id")?;
    let rows = st.query_map([session], |r| {
        Ok(json!({ "id": r.get::<_, i64>(0)?, "role": r.get::<_, String>(1)?, "text": r.get::<_, String>(2)?, "createdAt": r.get::<_, String>(3)? }))
    })?;
    rows.collect()
}

/// (open sessions, closed sessions, documents)
pub fn counts(c: &Connection) -> rusqlite::Result<(i64, i64, i64)> {
    let one = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0));
    Ok((
        one("SELECT COUNT(*) FROM sessions WHERE status != 'closed'")?,
        one("SELECT COUNT(*) FROM sessions WHERE status = 'closed'")?,
        one("SELECT COUNT(*) FROM documents")?,
    ))
}

pub fn non_empty_project(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|p| !p.is_empty())
}

fn norm_path(p: &str) -> String {
    let s = p.trim().replace('\\', "/");
    let s = s.trim_end_matches('/');
    #[cfg(windows)]
    {
        s.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        s.to_string()
    }
}

/// Resolves a project from a session's `dirs` list by matching against linked repos in `project_items` (`kind = 'link'`).
pub fn resolve_project_from_dirs(c: &Connection, dirs: &[String]) -> Option<String> {
    if dirs.is_empty() {
        return None;
    }
    let mut st = c
        .prepare(
            "SELECT l.path, pi.project
             FROM project_items pi
             JOIN links l ON pi.kind = 'link' AND pi.ref = l.name COLLATE NOCASE",
        )
        .ok()?;
    let mut links: Vec<(String, String)> = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .ok()?
        .flatten()
        .filter_map(|(path, proj)| {
            let p = proj.trim().to_string();
            let n = norm_path(&path);
            if p.is_empty() || n.is_empty() {
                None
            } else {
                Some((n, p))
            }
        })
        .collect();
    // Prefer the most specific (longest) link path if nested links exist.
    links.sort_by(|a, b| b.0.len().cmp(&a.0.len()));

    for dir in dirs {
        let d = norm_path(dir);
        if d.is_empty() {
            continue;
        }
        for (link_path, proj) in &links {
            if d == *link_path || d.starts_with(&format!("{link_path}/")) {
                return Some(proj.clone());
            }
        }
    }
    None
}

/// Resolves a goal's project: its own `project` column (if non-empty), otherwise from its sessions'
/// `project` or `dirs` via `project_items`.
pub fn resolve_goal_project(c: &Connection, goal_id: i64) -> Option<String> {
    if let Ok(Some(proj)) = c.query_row("SELECT project FROM goals WHERE id = ?1", [goal_id], |r| {
        Ok(r.get::<_, Option<String>>(0)?.and_then(|s| non_empty_project(Some(&s)).map(str::to_string)))
    }) {
        return Some(proj);
    }
    let mut st = c
        .prepare("SELECT project, dirs FROM sessions WHERE goal_id = ?1 ORDER BY updated_at DESC, id DESC")
        .ok()?;
    let rows: Vec<(Option<String>, String)> = st
        .query_map([goal_id], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)))
        .ok()?
        .flatten()
        .collect();
    for (proj, _) in &rows {
        if let Some(p) = non_empty_project(proj.as_deref()) {
            return Some(p.to_string());
        }
    }
    for (_, dirs_json) in &rows {
        let dirs: Vec<String> = serde_json::from_str(dirs_json).unwrap_or_default();
        if let Some(p) = resolve_project_from_dirs(c, &dirs) {
            return Some(p);
        }
    }
    None
}

/// Resolves a session's project: its own `project` column (if non-empty), then its `goal_id`'s project,
/// then its `dirs` via `project_items` (`kind = 'link'`), then any sibling session in its `goal_id`.
pub fn resolve_session_project(c: &Connection, session_id: &str) -> Option<String> {
    let (proj, goal_id, dirs_json): (Option<String>, Option<i64>, String) = c
        .query_row(
            "SELECT project, goal_id, dirs FROM sessions WHERE id = ?1",
            [session_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok()?;
    if let Some(p) = non_empty_project(proj.as_deref()) {
        return Some(p.to_string());
    }
    if let Some(gid) = goal_id {
        if let Ok(Some(gp)) = c.query_row("SELECT project FROM goals WHERE id = ?1", [gid], |r| {
            Ok(r.get::<_, Option<String>>(0)?.and_then(|s| non_empty_project(Some(&s)).map(str::to_string)))
        }) {
            return Some(gp);
        }
    }
    let dirs: Vec<String> = serde_json::from_str(&dirs_json).unwrap_or_default();
    if let Some(p) = resolve_project_from_dirs(c, &dirs) {
        return Some(p);
    }
    if let Some(gid) = goal_id {
        return resolve_goal_project(c, gid);
    }
    None
}
