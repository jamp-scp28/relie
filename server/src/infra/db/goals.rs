//! Goals (a scope the next steps must serve, with hard caps), parked ideas (off-goal suggestions that never become
//! Decisions) and file claims (which session has uncommitted edits in which repo files).
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

pub struct Goal {
    pub id: i64,
    pub project: Option<String>,
    /// goal | group
    pub kind: String,
    pub title: String,
    pub done_when: String,
    pub non_goals: String,
    pub status: String,
    pub max_open: i64,
    pub max_depth: i64,
    pub reopen_count: i64,
}

impl Goal {
    /// A real goal that isn't closed (done/dropped). Groups never count: nothing works "toward" a bucket.
    pub fn is_open(&self) -> bool {
        self.kind == "goal" && !is_closed(&self.status)
    }
}

pub fn is_closed(status: &str) -> bool {
    matches!(status, "done" | "dropped")
}

pub fn add_goal(
    c: &Connection,
    project: Option<&str>,
    title: &str,
    done_when: &str,
    non_goals: &str,
    now: &str,
) -> rusqlite::Result<i64> {
    c.execute(
        "INSERT INTO goals (project, kind, title, done_when, non_goals, status, created_at) VALUES (?1, 'goal', ?2, ?3, ?4, 'open', ?5)",
        params![project, title.trim(), done_when.trim(), non_goals.trim(), now],
    )?;
    let id = c.last_insert_rowid();
    add_event(c, id, "created", None, &format!("title: {}", one_line(title)), now)?;
    Ok(id)
}

/// A project's open group called `name`, created when first needed.
pub fn group(c: &Connection, project: Option<&str>, name: &str, now: &str) -> rusqlite::Result<i64> {
    let found: Option<i64> = c
        .query_row(
            "SELECT id FROM goals WHERE kind = 'group' AND title = ?2 COLLATE NOCASE
               AND (project IS ?1 OR project = ?1 COLLATE NOCASE)
               AND status NOT IN ('done', 'dropped')
               ORDER BY id LIMIT 1",
            params![project, name],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = found {
        return Ok(id);
    }
    c.execute(
        "INSERT INTO goals (project, kind, title, status, created_at) VALUES (?1, 'group', ?2, 'open', ?3)",
        params![project, name.trim(), now],
    )?;
    let id = c.last_insert_rowid();
    add_event(c, id, "created", None, &format!("group: {}", one_line(name)), now)?;
    Ok(id)
}

/// The project's `Loose` group: where anything without a goal lands (deadlines, stray steps, parked ideas).
pub fn loose_group(c: &Connection, project: Option<&str>, now: &str) -> rusqlite::Result<i64> {
    group(c, project, "Loose", now)
}

pub fn get_goal(c: &Connection, id: i64) -> rusqlite::Result<Option<Goal>> {
    c.query_row(
        "SELECT id, project, kind, title, done_when, non_goals, status, max_open, max_depth, reopen_count
         FROM goals WHERE id = ?1",
        [id],
        |r| {
            Ok(Goal {
                id: r.get(0)?,
                project: r.get(1)?,
                kind: r.get(2)?,
                title: r.get(3)?,
                done_when: r.get(4)?,
                non_goals: r.get(5)?,
                status: r.get(6)?,
                max_open: r.get(7)?,
                max_depth: r.get(8)?,
                reopen_count: r.get(9)?,
            })
        },
    )
    .optional()
}

/// Edits a goal's text/caps/autopilot; None leaves a field as is.
pub fn update_goal(
    c: &Connection,
    id: i64,
    title: Option<&str>,
    done_when: Option<&str>,
    non_goals: Option<&str>,
    max_open: Option<i64>,
    autopilot: Option<bool>,
) -> rusqlite::Result<bool> {
    Ok(c.execute(
        "UPDATE goals SET title = COALESCE(?2, title), done_when = COALESCE(?3, done_when),
           non_goals = COALESCE(?4, non_goals), max_open = COALESCE(?5, max_open), autopilot = COALESCE(?6, autopilot) WHERE id = ?1",
        params![id, title, done_when, non_goals, max_open, autopilot.map(i64::from)],
    )? == 1)
}

// ---------- the event log ----------

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect()
}

/// Appends one event to a goal's log. `data` is one short `key: value` line.
pub fn add_event(c: &Connection, goal: i64, kind: &str, session: Option<&str>, data: &str, now: &str) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO goal_events (goal_id, at, kind, session_id, data) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![goal, now, kind, session, one_line(data)],
    )?;
    Ok(())
}

pub struct Event {
    pub at: String,
    pub kind: String,
    pub data: String,
}

/// A goal's newest events (newest first), at most `limit`, optionally only those at or after `since`.
pub fn goal_events(c: &Connection, goal: i64, since: Option<&str>, limit: i64) -> rusqlite::Result<Vec<Event>> {
    let mut st = c.prepare(
        "SELECT at, kind, data FROM goal_events
         WHERE goal_id = ?1 AND (?2 IS NULL OR at >= ?2) ORDER BY id DESC LIMIT ?3",
    )?;
    let rows = st.query_map(params![goal, since, limit], |r| Ok(Event { at: r.get(0)?, kind: r.get(1)?, data: r.get(2)? }))?;
    rows.collect()
}

/// A goal's events as JSON, oldest first (the goal's history view).
pub fn goal_events_json(c: &Connection, goal: i64) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare("SELECT id, at, kind, session_id, data FROM goal_events WHERE goal_id = ?1 ORDER BY id LIMIT 500")?;
    let rows = st.query_map([goal], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?, "at": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)?,
            "session": r.get::<_, Option<String>>(3)?, "data": r.get::<_, String>(4)?,
        }))
    })?;
    rows.collect()
}

/// The `lesson` events of a project's goals, newest first.
pub fn lessons(c: &Connection, project: Option<&str>, limit: i64) -> rusqlite::Result<Vec<String>> {
    let mut st = c.prepare(
        "SELECT e.data FROM goal_events e JOIN goals g ON g.id = e.goal_id
         WHERE e.kind = 'lesson' AND (g.project IS ?1 OR g.project = ?1 COLLATE NOCASE) ORDER BY e.id DESC LIMIT ?2",
    )?;
    let rows = st.query_map(params![project, limit], |r| r.get(0))?;
    rows.collect()
}

/// Moves a goal to `to` and logs a `status` event (from: x to: y). Groups only move when closing (`done` /
/// `dropped`); nothing happens when the status is already `to`. Returns whether it changed.
pub fn set_goal_status(c: &Connection, id: i64, to: &str, session: Option<&str>, reason: &str, now: &str) -> rusqlite::Result<bool> {
    let Some(g) = get_goal(c, id)? else { return Ok(false) };
    if (g.kind != "goal" && !is_closed(to)) || g.status == to {
        return Ok(false);
    }
    let closed_at = if is_closed(to) { Some(now) } else { None };
    c.execute("UPDATE goals SET status = ?2, closed_at = ?3 WHERE id = ?1", params![id, to, closed_at])?;
    let why = if reason.trim().is_empty() { String::new() } else { format!(" reason: {reason}") };
    add_event(c, id, "status", session, &format!("from: {} to: {to}{why}", g.status), now)?;
    Ok(true)
}

/// What Rust sets on its own: `working` while a session runs, `waiting` while a Decision is open. Closed goals stay
/// put, and a blocked one only moves when a session picks it up again.
pub fn auto_status(c: &Connection, id: i64, to: &str, session: Option<&str>, now: &str) -> rusqlite::Result<bool> {
    let Some(g) = get_goal(c, id)? else { return Ok(false) };
    if !g.is_open() || (g.status == "blocked" && to != "working") {
        return Ok(false);
    }
    set_goal_status(c, id, to, session, "", now)
}

/// After a turn in a goal: `waiting` if it has an open Decision, `working` while another of its sessions still runs,
/// else `open` (a reopened goal stays `reopened` until a session works on it).
pub fn settle_status(c: &Connection, id: i64, session: Option<&str>, now: &str) -> rusqlite::Result<()> {
    let open_decisions: i64 = c.query_row("SELECT COUNT(*) FROM proposals WHERE goal_id = ?1", [id], |r| r.get(0))?;
    let running: i64 = c.query_row(
        "SELECT COUNT(*) FROM sessions WHERE goal_id = ?1 AND status = 'running' AND id IS NOT ?2",
        params![id, session],
        |r| r.get(0),
    )?;
    let to = if open_decisions > 0 { "waiting" } else if running > 0 { "working" } else { "open" };
    auto_status(c, id, to, session, now)?;
    Ok(())
}

/// Closes a goal (done | dropped): its open proposals go away, nothing new is proposed under it.
/// All open/running/idle sessions under this goal are closed (moved to History), and all file claims are released.
pub fn close_goal(c: &Connection, id: i64, status: &str, now: &str) -> rusqlite::Result<bool> {
    set_goal_status(c, id, status, None, "", now)?;
    c.execute("DELETE FROM proposals WHERE goal_id = ?1", [id])?;
    let mut st = c.prepare("SELECT id FROM sessions WHERE goal_id = ?1 AND status != 'closed'")?;
    let sids: Vec<String> = st.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for sid in &sids {
        c.execute("UPDATE sessions SET status = 'closed', updated_at = ?2 WHERE id = ?1", params![sid, now])?;
        release_claims(c, sid)?;
    }
    let mut st_all = c.prepare("SELECT DISTINCT session_id FROM claims cl JOIN sessions s ON s.id = cl.session_id WHERE s.goal_id = ?1")?;
    let claim_sids: Vec<String> = st_all.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for sid in &claim_sids {
        release_claims(c, sid)?;
    }
    Ok(get_goal(c, id)?.is_some_and(|g| g.status == status))
}

/// A bug after done brings the same goal back: `reopened`, reopen_count + 1, a `reopen` event with the reason.
pub fn reopen_goal(c: &Connection, id: i64, reason: &str, session: Option<&str>, now: &str) -> rusqlite::Result<bool> {
    let Some(g) = get_goal(c, id)? else { return Ok(false) };
    if g.kind != "goal" {
        return Ok(false);
    }
    c.execute("UPDATE goals SET reopen_count = reopen_count + 1 WHERE id = ?1", [id])?;
    let reason = if reason.trim().is_empty() { "(no reason given)" } else { reason };
    add_event(c, id, "reopen", session, &format!("reason: {reason}"), now)?;
    set_goal_status(c, id, "reopened", session, "", now)?;
    Ok(true)
}

/// Moves a task, proposal or parked idea into another goal or group (a `moved` event on the target).
pub fn move_item(c: &Connection, table: &str, item: i64, goal: i64, now: &str) -> rusqlite::Result<bool> {
    let table = match table {
        "task" | "tasks" => "tasks",
        "proposal" | "proposals" => "proposals",
        "parked" => "parked",
        _ => return Ok(false),
    };
    let n = c.execute(&format!("UPDATE {table} SET goal_id = ?2 WHERE id = ?1"), params![item, goal])?;
    if n == 1 {
        add_event(c, goal, "moved", None, &format!("{table}: {item}"), now)?;
    }
    Ok(n == 1)
}

/// Goals not closed (and the 20 most recently closed) plus groups, with progress: sessions run, deepest chain, open
/// proposals, live sessions, tasks and parked ideas inside.
pub fn list_goals(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare(
        "SELECT g.id, g.project, g.title, g.done_when, g.non_goals, g.status, g.max_open, g.max_depth, g.created_at, g.closed_at,
           (SELECT COUNT(*) FROM sessions s WHERE s.goal_id = g.id),
           (SELECT COALESCE(MAX(s.depth), 0) FROM sessions s WHERE s.goal_id = g.id),
           (SELECT COUNT(*) FROM proposals p WHERE p.goal_id = g.id),
           (SELECT COUNT(*) FROM sessions s WHERE s.goal_id = g.id AND s.status = 'running'),
           g.kind, g.autopilot, g.reopen_count,
           (SELECT COUNT(*) FROM tasks t WHERE t.goal_id = g.id AND t.done_at IS NULL),
           (SELECT COUNT(*) FROM parked k WHERE k.goal_id = g.id),
           (SELECT MAX(e.at) FROM goal_events e WHERE e.goal_id = g.id),
           (SELECT COUNT(*) FROM proposals p WHERE p.goal_id = g.id AND p.kind = 'gate'),
           t.short
         FROM goals g
         LEFT JOIN titles t ON t.kind = 'goal' AND t.ref_id = CAST(g.id AS TEXT)
         WHERE g.status NOT IN ('done', 'dropped')
            OR (g.kind = 'goal' AND g.id IN (SELECT id FROM goals WHERE kind = 'goal' AND status IN ('done', 'dropped') ORDER BY closed_at DESC LIMIT 20))
         ORDER BY g.status IN ('done', 'dropped'), g.kind = 'group', g.id DESC",
    )?;
    let rows = st.query_map([], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?, "project": r.get::<_, Option<String>>(1)?, "title": r.get::<_, String>(2)?,
            "doneWhen": r.get::<_, String>(3)?, "nonGoals": r.get::<_, String>(4)?, "status": r.get::<_, String>(5)?,
            "maxOpen": r.get::<_, i64>(6)?, "maxDepth": r.get::<_, i64>(7)?, "createdAt": r.get::<_, String>(8)?,
            "closedAt": r.get::<_, Option<String>>(9)?, "sessions": r.get::<_, i64>(10)?, "depth": r.get::<_, i64>(11)?,
            "openProposals": r.get::<_, i64>(12)?, "liveSessions": r.get::<_, i64>(13)?,
            "kind": r.get::<_, String>(14)?, "autopilot": r.get::<_, i64>(15)? != 0, "reopenCount": r.get::<_, i64>(16)?,
            "tasks": r.get::<_, i64>(17)?, "parked": r.get::<_, i64>(18)?, "lastEventAt": r.get::<_, Option<String>>(19)?,
            "gates": r.get::<_, i64>(20)?, "shortTitle": r.get::<_, Option<String>>(21)?,
        }))
    })?;
    rows.collect()
}

/// A session's place in a goal: (goal_id, parent_id, depth).
pub fn session_lineage(c: &Connection, session: &str) -> rusqlite::Result<(Option<i64>, Option<String>, i64)> {
    c.query_row("SELECT goal_id, parent_id, depth FROM sessions WHERE id = ?1", [session], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
}

pub fn set_lineage(c: &Connection, session: &str, goal: Option<i64>, parent: Option<&str>, depth: i64) -> rusqlite::Result<()> {
    c.execute("UPDATE sessions SET goal_id = ?2, parent_id = ?3, depth = ?4 WHERE id = ?1", params![session, goal, parent, depth])?;
    Ok(())
}

/// One more approved step ran in this session (continuing instead of spawning still counts toward the chain).
pub fn bump_depth(c: &Connection, session: &str) -> rusqlite::Result<()> {
    c.execute("UPDATE sessions SET depth = depth + 1 WHERE id = ?1", [session])?;
    Ok(())
}

pub fn reset_depth(c: &Connection, session: &str) -> rusqlite::Result<()> {
    c.execute("UPDATE sessions SET depth = 0 WHERE id = ?1", [session])?;
    Ok(())
}

/// Puts a session under `goal` (its chain starts over); with `claim_open`, also the steps it has open that no goal
/// claims yet.
pub fn join_goal(c: &Connection, session: &str, goal: i64, claim_open: bool) -> rusqlite::Result<()> {
    c.execute("UPDATE sessions SET goal_id = ?2, depth = 0 WHERE id = ?1", params![session, goal])?;
    if claim_open {
        c.execute(
            "UPDATE proposals SET goal_id = ?2 WHERE session_id = ?1
               AND (goal_id IS NULL OR goal_id IN (SELECT id FROM goals WHERE kind = 'group'))",
            params![session, goal],
        )?;
    }
    Ok(())
}

/// Open proposals under a goal from sessions other than `except`.
pub fn open_proposals_for_goal(c: &Connection, goal: i64, except: &str) -> rusqlite::Result<i64> {
    c.query_row(
        "SELECT COUNT(*) FROM proposals p JOIN sessions s ON s.id = p.session_id
         WHERE p.goal_id = ?1 AND p.session_id != ?2 AND s.status != 'closed' AND p.kind != 'gate'",
        params![goal, except],
        |r| r.get(0),
    )
}

/// A single special proposal (kind 'done' or 'review') replacing this session's others.
pub fn put_special_proposal(c: &Connection, session: &str, goal: Option<i64>, kind: &str, text: &str, now: &str) -> rusqlite::Result<()> {
    c.execute("DELETE FROM proposals WHERE session_id = ?1", [session])?;
    c.execute(
        "INSERT INTO proposals (session_id, text, created_at, goal_id, kind) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![session, text, now, goal, kind],
    )?;
    Ok(())
}

// ---------- parked ideas ----------

pub fn add_parked(c: &Connection, project: Option<&str>, goal: Option<i64>, session: &str, text: &str, now: &str) -> rusqlite::Result<bool> {
    let exists: bool = c
        .query_row("SELECT 1 FROM parked WHERE text = ?1 AND (project IS ?2 OR project = ?2 COLLATE NOCASE)", params![text, project], |_| Ok(true))
        .optional()?
        .unwrap_or(false);
    if exists {
        return Ok(false);
    }
    c.execute(
        "INSERT INTO parked (project, goal_id, session_id, text, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![project, goal, session, text, now],
    )?;
    Ok(true)
}

pub fn list_parked(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare("SELECT id, project, goal_id, session_id, text, created_at FROM parked ORDER BY id DESC LIMIT 200")?;
    let rows = st.query_map([], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?, "project": r.get::<_, Option<String>>(1)?, "goal": r.get::<_, Option<i64>>(2)?,
            "session": r.get::<_, String>(3)?, "text": r.get::<_, String>(4)?, "createdAt": r.get::<_, String>(5)?,
        }))
    })?;
    rows.collect()
}

/// Removes a parked idea; (project, text) when it existed.
pub fn take_parked(c: &Connection, id: i64) -> rusqlite::Result<Option<(Option<String>, String)>> {
    let found = c.query_row("SELECT project, text FROM parked WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    c.execute("DELETE FROM parked WHERE id = ?1", [id])?;
    Ok(found)
}

// ---------- file claims ----------

/// Replaces a session's claims on one repo.
pub fn set_claims(c: &Connection, session: &str, repo: &str, paths: &[String], now: &str) -> rusqlite::Result<()> {
    c.execute("DELETE FROM claims WHERE session_id = ?1 AND repo = ?2", params![session, repo])?;
    for p in paths {
        c.execute(
            "INSERT OR REPLACE INTO claims (session_id, repo, path, at) VALUES (?1, ?2, ?3, ?4)",
            params![session, repo, p, now],
        )?;
    }
    Ok(())
}

/// Paths in `repo` some session claimed.
pub fn claimed_paths(c: &Connection, session: &str, repo: &str) -> rusqlite::Result<Vec<String>> {
    let mut st = c.prepare("SELECT path FROM claims WHERE session_id = ?1 AND repo = ?2 ORDER BY path")?;
    let rows = st.query_map(params![session, repo], |r| r.get(0))?;
    rows.collect()
}

/// Claims other sessions hold on `repo`, newer than `since`, while they're running a turn: (session, title, goal title, paths).
/// An idle session isn't working on anything: its claims stay (commit gates use them) but block no one.
pub fn claims_by_others(c: &Connection, session: &str, repo: &str, since: &str) -> rusqlite::Result<Vec<(String, String, Option<String>, Vec<String>)>> {
    let mut st = c.prepare(
        "SELECT cl.session_id, s.title, g.title, cl.path FROM claims cl JOIN sessions s ON s.id = cl.session_id
         LEFT JOIN goals g ON g.id = s.goal_id
         WHERE cl.repo = ?2 AND cl.session_id != ?1 AND s.status = 'running' AND cl.at >= ?3
         ORDER BY cl.session_id, cl.path",
    )?;
    let rows = st.query_map(params![session, repo, since], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, String>(3)?))
    })?;
    let mut out: Vec<(String, String, Option<String>, Vec<String>)> = Vec::new();
    for row in rows {
        let (sid, title, goal, path) = row?;
        match out.last_mut() {
            Some(last) if last.0 == sid => last.3.push(path),
            _ => out.push((sid, title, goal, vec![path])),
        }
    }
    Ok(out)
}

/// `session` now holds `paths` in `repo`: idle sessions' claims on them move over (no file has two owners).
pub fn take_over_claims(c: &Connection, session: &str, repo: &str, paths: &[String]) -> rusqlite::Result<()> {
    for p in paths {
        c.execute(
            "DELETE FROM claims WHERE repo = ?1 AND path = ?2 AND session_id != ?3
             AND session_id NOT IN (SELECT id FROM sessions WHERE status = 'running')",
            params![repo, p, session],
        )?;
    }
    Ok(())
}

/// A repo's claims on files that aren't dirty anymore (committed or reverted) go, whoever held them.
pub fn drop_clean_claims(c: &Connection, repo: &str, dirty: &std::collections::HashSet<String>) -> rusqlite::Result<()> {
    let mut st = c.prepare("SELECT DISTINCT path FROM claims WHERE repo = ?1")?;
    let paths: Vec<String> = st.query_map([repo], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    for p in paths.iter().filter(|p| !dirty.contains(*p)) {
        c.execute("DELETE FROM claims WHERE repo = ?1 AND path = ?2", params![repo, p])?;
    }
    Ok(())
}

/// Every claim of a session goes (it closed).
pub fn release_claims(c: &Connection, session: &str) -> rusqlite::Result<()> {
    c.execute("DELETE FROM claims WHERE session_id = ?1", [session])?;
    Ok(())
}

/// The newest live session in `goal` (other than `except`) whose folders include one of `dirs`.
pub fn live_goal_session(c: &Connection, goal: i64, dirs: &[String]) -> rusqlite::Result<Option<String>> {
    let mut st = c.prepare("SELECT id, dirs FROM sessions WHERE goal_id = ?1 AND status != 'closed' ORDER BY updated_at DESC")?;
    let rows = st.query_map([goal], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (id, d) = row?;
        let theirs: Vec<String> = serde_json::from_str(&d).unwrap_or_default();
        if dirs.is_empty() || theirs.iter().any(|t| dirs.iter().any(|x| x.eq_ignore_ascii_case(t))) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::db::{create_session, replace_proposals_in_goal, set_dirs, set_status, take_proposal};

    struct TestDb {
        conn: Option<Connection>,
        ws: std::path::PathBuf,
    }

    impl std::ops::Deref for TestDb {
        type Target = Connection;
        fn deref(&self) -> &Connection {
            self.conn.as_ref().unwrap()
        }
    }

    impl Drop for TestDb {
        fn drop(&mut self) {
            self.conn.take();
            let _ = std::fs::remove_dir_all(&self.ws);
        }
    }

    fn db() -> TestDb {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let ws = std::env::temp_dir().join(format!("relie-goals-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        TestDb { conn: Some(crate::infra::db::open(&ws).unwrap()), ws }
    }

    #[test]
    fn joining_a_goal_claims_open_steps_and_resets_the_chain() {
        let c = db();
        create_session(&c, "s", "t", "claude", Some("relie"), "now").unwrap();
        set_lineage(&c, "s", None, Some("p"), 3).unwrap();
        let steps: Vec<String> = ["Add goals table", "Write UI badge"].iter().map(|s| s.to_string()).collect();
        replace_proposals_in_goal(&c, "s", &steps, &[], None, 3, "now").unwrap();
        let g = add_goal(&c, Some("relie"), "Ship goals", "", "", "now").unwrap();
        join_goal(&c, "s", g, false).unwrap();
        assert_eq!(session_lineage(&c, "s").unwrap(), (Some(g), Some("p".into()), 0));
        let loose: i64 = c.query_row("SELECT COUNT(*) FROM proposals WHERE goal_id IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(loose, 2, "without claim_open the open steps stay as they were");
        join_goal(&c, "s", g, true).unwrap();
        assert_eq!(open_proposals_for_goal(&c, g, "other").unwrap(), 2);
    }

    #[test]
    fn goal_caps_open_proposals_and_closing_clears_them() {
        let c = db();
        let g = add_goal(&c, Some("relie"), "Ship goals", "tests pass", "worktrees", "now").unwrap();
        for s in ["a", "b"] {
            create_session(&c, s, "t", "claude", Some("relie"), "now").unwrap();
            set_lineage(&c, s, Some(g), None, 1).unwrap();
        }
        let steps: Vec<String> = ["Add goals table", "Wire the prompt block", "Write UI badge"].iter().map(|s| s.to_string()).collect();
        let saved = replace_proposals_in_goal(&c, "a", &steps, &[], Some(g), 3, "now").unwrap();
        assert_eq!(saved.len(), 3);
        // another session in the same goal only gets what's left of the cap
        let more: Vec<String> = ["Parse parked ideas", "Record claims"].iter().map(|s| s.to_string()).collect();
        assert!(replace_proposals_in_goal(&c, "b", &more, &[], Some(g), 3, "now").unwrap().is_empty());
        // a new turn of "a" replaces its own, so it can propose again
        let saved = replace_proposals_in_goal(&c, "a", &more, &[], Some(g), 3, "now").unwrap();
        assert_eq!(saved.len(), 2);
        let pid: i64 = c.query_row("SELECT id FROM proposals WHERE session_id = 'a' LIMIT 1", [], |r| r.get(0)).unwrap();
        let taken = take_proposal(&c, pid).unwrap().unwrap();
        assert_eq!((taken.goal, taken.kind.as_str()), (Some(g), "step"));
        assert!(close_goal(&c, g, "done", "later").unwrap());
        assert_eq!(open_proposals_for_goal(&c, g, "zzz").unwrap(), 0);
        assert_eq!(get_goal(&c, g).unwrap().unwrap().status, "done");
        let sess_a_status: String = c.query_row("SELECT status FROM sessions WHERE id = 'a'", [], |r| r.get(0)).unwrap();
        assert_eq!(sess_a_status, "closed");
        assert_eq!(list_goals(&c).unwrap()[0]["sessions"], 2);
    }

    #[test]
    fn closing_loose_group_marks_it_closed_clears_proposals_and_opens_fresh_bucket() {
        let c = db();
        let loose1 = loose_group(&c, Some("Engineering"), "t1").unwrap();
        create_session(&c, "s1", "Loose work", "claude", Some("Engineering"), "t1").unwrap();
        replace_proposals_in_goal(&c, "s1", &["[Next] Clean up".into()], &[], Some(loose1), 3, "t1").unwrap();
        assert_eq!(open_proposals_for_goal(&c, loose1, "other").unwrap(), 1);

        // Groups ignore non-closing auto_status transitions, but close_goal (done/dropped) closes them.
        assert!(!auto_status(&c, loose1, "working", None, "t2").unwrap());
        assert!(close_goal(&c, loose1, "dropped", "t3").unwrap());
        assert_eq!(get_goal(&c, loose1).unwrap().unwrap().status, "dropped");
        assert_eq!(open_proposals_for_goal(&c, loose1, "other").unwrap(), 0);
        assert!(list_goals(&c).unwrap().iter().all(|g| g["id"] != loose1), "closed groups leave list_goals");

        // Future loose work creates a fresh open Loose group instead of reviving the dropped one.
        let loose2 = loose_group(&c, Some("Engineering"), "t4").unwrap();
        assert_ne!(loose2, loose1);
        assert_eq!(get_goal(&c, loose2).unwrap().unwrap().status, "open");
    }

    #[test]
    fn claims_are_seen_by_other_live_sessions_only() {
        let c = db();
        let g = add_goal(&c, None, "G", "", "", "now").unwrap();
        create_session(&c, "a", "Fix parser", "claude", None, "now").unwrap();
        create_session(&c, "b", "Add UI", "claude", None, "now").unwrap();
        set_lineage(&c, "a", Some(g), None, 0).unwrap();
        set_dirs(&c, "a", &["C:/repo".into()]).unwrap();
        set_claims(&c, "a", "C:/repo", &["src/a.rs".into(), "src/b.rs".into()], "2026-11-12T10:00:00Z").unwrap();
        assert!(claims_by_others(&c, "b", "C:/repo", "2026-11-11T00:00:00Z").unwrap().is_empty(), "an idle session blocks no one");
        set_status(&c, "a", "running", "now").unwrap();
        let seen = claims_by_others(&c, "b", "C:/repo", "2026-11-11T00:00:00Z").unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!((seen[0].1.as_str(), seen[0].2.as_deref(), seen[0].3.len()), ("Fix parser", Some("G"), 2));
        assert!(claims_by_others(&c, "a", "C:/repo", "2026-11-11T00:00:00Z").unwrap().is_empty(), "own claims aren't a conflict");
        assert!(claims_by_others(&c, "b", "C:/repo", "2026-11-13T00:00:00Z").unwrap().is_empty(), "stale claims expire");
        assert_eq!(live_goal_session(&c, g, &["c:/REPO".into()]).unwrap().as_deref(), Some("a"));
        assert_eq!(live_goal_session(&c, g, &["C:/other".into()]).unwrap(), None);
        // a running owner keeps its claim; once idle, the claim moves to whoever edits the file next
        take_over_claims(&c, "b", "C:/repo", &["src/a.rs".into()]).unwrap();
        assert_eq!(claimed_paths(&c, "a", "C:/repo").unwrap().len(), 2);
        set_status(&c, "a", "idle", "now").unwrap();
        take_over_claims(&c, "b", "C:/repo", &["src/a.rs".into()]).unwrap();
        assert_eq!(claimed_paths(&c, "a", "C:/repo").unwrap(), vec!["src/b.rs"]);
        // committed files stop being claimed by anyone
        drop_clean_claims(&c, "C:/repo", &std::collections::HashSet::new()).unwrap();
        assert!(claimed_paths(&c, "a", "C:/repo").unwrap().is_empty());
        set_claims(&c, "a", "C:/repo", &["src/a.rs".into()], "2026-11-12T10:00:00Z").unwrap();
        set_status(&c, "a", "running", "now").unwrap();
        set_status(&c, "a", "closed", "now").unwrap();
        assert!(claims_by_others(&c, "b", "C:/repo", "2026-11-11T00:00:00Z").unwrap().is_empty());
        assert_eq!(live_goal_session(&c, g, &[]).unwrap(), None);
        // parked ideas dedupe per project
        assert!(add_parked(&c, Some("relie"), Some(g), "a", "Try worktrees", "now").unwrap());
        assert!(!add_parked(&c, Some("RELIE"), None, "b", "Try worktrees", "now").unwrap());
        let id = list_parked(&c).unwrap()[0]["id"].as_i64().unwrap();
        assert_eq!(take_parked(&c, id).unwrap().unwrap().1, "Try worktrees");
    }
}
