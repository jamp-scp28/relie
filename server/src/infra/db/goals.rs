//! Goals (a scope the next steps must serve, with hard caps), parked ideas (off-goal suggestions that never become
//! Decisions) and file claims (which session has uncommitted edits in which repo files).
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

pub struct Goal {
    pub id: i64,
    pub title: String,
    pub done_when: String,
    pub non_goals: String,
    pub status: String,
    pub max_open: i64,
    pub max_depth: i64,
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
        "INSERT INTO goals (project, title, done_when, non_goals, status, created_at) VALUES (?1, ?2, ?3, ?4, 'open', ?5)",
        params![project, title.trim(), done_when.trim(), non_goals.trim(), now],
    )?;
    Ok(c.last_insert_rowid())
}

pub fn get_goal(c: &Connection, id: i64) -> rusqlite::Result<Option<Goal>> {
    c.query_row(
        "SELECT id, title, done_when, non_goals, status, max_open, max_depth FROM goals WHERE id = ?1",
        [id],
        |r| {
            Ok(Goal {
                id: r.get(0)?,
                title: r.get(1)?,
                done_when: r.get(2)?,
                non_goals: r.get(3)?,
                status: r.get(4)?,
                max_open: r.get(5)?,
                max_depth: r.get(6)?,
            })
        },
    )
    .optional()
}

/// Edits a goal's text/caps; None leaves a field as is.
pub fn update_goal(c: &Connection, id: i64, title: Option<&str>, done_when: Option<&str>, non_goals: Option<&str>, max_open: Option<i64>) -> rusqlite::Result<bool> {
    Ok(c.execute(
        "UPDATE goals SET title = COALESCE(?2, title), done_when = COALESCE(?3, done_when),
           non_goals = COALESCE(?4, non_goals), max_open = COALESCE(?5, max_open) WHERE id = ?1",
        params![id, title, done_when, non_goals, max_open],
    )? == 1)
}

/// Closes a goal (done | dropped): its open proposals go away, nothing new is proposed under it.
pub fn close_goal(c: &Connection, id: i64, status: &str, now: &str) -> rusqlite::Result<bool> {
    let n = c.execute("UPDATE goals SET status = ?2, closed_at = ?3 WHERE id = ?1", params![id, status, now])?;
    c.execute("DELETE FROM proposals WHERE goal_id = ?1", [id])?;
    Ok(n == 1)
}

/// Open goals (and the 20 most recently closed) with progress: sessions run, deepest chain, open proposals.
pub fn list_goals(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare(
        "SELECT g.id, g.project, g.title, g.done_when, g.non_goals, g.status, g.max_open, g.max_depth, g.created_at, g.closed_at,
           (SELECT COUNT(*) FROM sessions s WHERE s.goal_id = g.id),
           (SELECT COALESCE(MAX(s.depth), 0) FROM sessions s WHERE s.goal_id = g.id),
           (SELECT COUNT(*) FROM proposals p WHERE p.goal_id = g.id),
           (SELECT COUNT(*) FROM sessions s WHERE s.goal_id = g.id AND s.status != 'closed')
         FROM goals g WHERE g.status = 'open' OR g.id IN (SELECT id FROM goals WHERE status != 'open' ORDER BY closed_at DESC LIMIT 20)
         ORDER BY g.status = 'open' DESC, g.id DESC",
    )?;
    let rows = st.query_map([], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?, "project": r.get::<_, Option<String>>(1)?, "title": r.get::<_, String>(2)?,
            "doneWhen": r.get::<_, String>(3)?, "nonGoals": r.get::<_, String>(4)?, "status": r.get::<_, String>(5)?,
            "maxOpen": r.get::<_, i64>(6)?, "maxDepth": r.get::<_, i64>(7)?, "createdAt": r.get::<_, String>(8)?,
            "closedAt": r.get::<_, Option<String>>(9)?, "sessions": r.get::<_, i64>(10)?, "depth": r.get::<_, i64>(11)?,
            "openProposals": r.get::<_, i64>(12)?, "liveSessions": r.get::<_, i64>(13)?,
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
        c.execute("UPDATE proposals SET goal_id = ?2 WHERE session_id = ?1 AND goal_id IS NULL", params![session, goal])?;
    }
    Ok(())
}

/// Open proposals under a goal from sessions other than `except`.
pub fn open_proposals_for_goal(c: &Connection, goal: i64, except: &str) -> rusqlite::Result<i64> {
    c.query_row(
        "SELECT COUNT(*) FROM proposals p JOIN sessions s ON s.id = p.session_id
         WHERE p.goal_id = ?1 AND p.session_id != ?2 AND s.status != 'closed'",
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

/// Claims other live sessions hold on `repo`, newer than `since`: (session, title, goal title, paths).
pub fn claims_by_others(c: &Connection, session: &str, repo: &str, since: &str) -> rusqlite::Result<Vec<(String, String, Option<String>, Vec<String>)>> {
    let mut st = c.prepare(
        "SELECT cl.session_id, s.title, g.title, cl.path FROM claims cl JOIN sessions s ON s.id = cl.session_id
         LEFT JOIN goals g ON g.id = s.goal_id
         WHERE cl.repo = ?2 AND cl.session_id != ?1 AND s.status != 'closed' AND cl.at >= ?3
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

    fn db() -> (Connection, std::path::PathBuf) {
        let ws = std::env::temp_dir().join(format!("relie-goals-{}-{}", std::process::id(), rand_tag()));
        std::fs::create_dir_all(&ws).unwrap();
        (crate::infra::db::open(&ws).unwrap(), ws)
    }
    fn rand_tag() -> u128 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    }

    #[test]
    fn joining_a_goal_claims_open_steps_and_resets_the_chain() {
        let (c, ws) = db();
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
        let _ = std::fs::remove_dir_all(ws);
    }

    #[test]
    fn goal_caps_open_proposals_and_closing_clears_them() {
        let (c, ws) = db();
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
        assert_eq!(list_goals(&c).unwrap()[0]["sessions"], 2);
        drop(c);
        let _ = std::fs::remove_dir_all(ws);
    }

    #[test]
    fn claims_are_seen_by_other_live_sessions_only() {
        let (c, ws) = db();
        let g = add_goal(&c, None, "G", "", "", "now").unwrap();
        create_session(&c, "a", "Fix parser", "claude", None, "now").unwrap();
        create_session(&c, "b", "Add UI", "claude", None, "now").unwrap();
        set_lineage(&c, "a", Some(g), None, 0).unwrap();
        set_dirs(&c, "a", &["C:/repo".into()]).unwrap();
        set_claims(&c, "a", "C:/repo", &["src/a.rs".into(), "src/b.rs".into()], "2026-11-12T10:00:00Z").unwrap();
        let seen = claims_by_others(&c, "b", "C:/repo", "2026-11-11T00:00:00Z").unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!((seen[0].1.as_str(), seen[0].2.as_deref(), seen[0].3.len()), ("Fix parser", Some("G"), 2));
        assert!(claims_by_others(&c, "a", "C:/repo", "2026-11-11T00:00:00Z").unwrap().is_empty(), "own claims aren't a conflict");
        assert!(claims_by_others(&c, "b", "C:/repo", "2026-11-13T00:00:00Z").unwrap().is_empty(), "stale claims expire");
        assert_eq!(live_goal_session(&c, g, &["c:/REPO".into()]).unwrap().as_deref(), Some("a"));
        assert_eq!(live_goal_session(&c, g, &["C:/other".into()]).unwrap(), None);
        set_status(&c, "a", "closed", "now").unwrap();
        assert!(claims_by_others(&c, "b", "C:/repo", "2026-11-11T00:00:00Z").unwrap().is_empty());
        assert_eq!(live_goal_session(&c, g, &[]).unwrap(), None);
        // parked ideas dedupe per project
        assert!(add_parked(&c, Some("relie"), Some(g), "a", "Try worktrees", "now").unwrap());
        assert!(!add_parked(&c, Some("RELIE"), None, "b", "Try worktrees", "now").unwrap());
        let id = list_parked(&c).unwrap()[0]["id"].as_i64().unwrap();
        assert_eq!(take_parked(&c, id).unwrap().unwrap().1, "Try worktrees");
        drop(c);
        let _ = std::fs::remove_dir_all(ws);
    }
}
