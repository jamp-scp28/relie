//! Proposals: next steps an agent offered at the end of a turn (`<next-steps>`), waiting for the user's go.
use rusqlite::{params, Connection};
use serde_json::{json, Value};

/// Returns distinct titles/descriptions of pending tasks and open proposals currently active.
pub fn list_pending_items(c: &Connection, project: Option<&str>) -> rusqlite::Result<Vec<String>> {
    let mut items = Vec::new();

    // 1. Pending tasks from tasks table
    if let Some(p) = project {
        let mut st = c.prepare(
            "SELECT title FROM tasks WHERE done_at IS NULL AND (project = ?1 COLLATE NOCASE OR project IS NULL) ORDER BY id DESC LIMIT 20",
        )?;
        let rows = st.query_map([p], |r| r.get::<_, String>(0))?;
        for r in rows.flatten() {
            if !r.trim().is_empty() {
                items.push(r.trim().to_string());
            }
        }
    } else {
        let mut st = c.prepare(
            "SELECT title FROM tasks WHERE done_at IS NULL ORDER BY id DESC LIMIT 20",
        )?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        for r in rows.flatten() {
            if !r.trim().is_empty() {
                items.push(r.trim().to_string());
            }
        }
    }

    // 2. Open proposals from active sessions
    if let Some(p) = project {
        let mut st_prop = c.prepare(
            "SELECT p.text FROM proposals p JOIN sessions s ON s.id = p.session_id WHERE s.status != 'closed' AND (s.project = ?1 COLLATE NOCASE OR s.project IS NULL) ORDER BY p.id DESC LIMIT 20",
        )?;
        let prop_rows = st_prop.query_map([p], |r| r.get::<_, String>(0))?;
        for r in prop_rows.flatten() {
            let t = r.trim().to_string();
            if !t.is_empty() && !crate::domain::agents::is_duplicate_step(&t, &items) {
                items.push(t);
            }
        }
    } else {
        let mut st_prop = c.prepare(
            "SELECT p.text FROM proposals p JOIN sessions s ON s.id = p.session_id WHERE s.status != 'closed' ORDER BY p.id DESC LIMIT 20",
        )?;
        let prop_rows = st_prop.query_map([], |r| r.get::<_, String>(0))?;
        for r in prop_rows.flatten() {
            let t = r.trim().to_string();
            if !t.is_empty() && !crate::domain::agents::is_duplicate_step(&t, &items) {
                items.push(t);
            }
        }
    }

    Ok(items)
}

/// A session's proposals after a new turn: filters out duplicates against already pending tasks,
/// other open proposals, workspace handoff items, and declined steps before inserting.
#[cfg(test)]
pub fn replace_proposals(
    c: &Connection,
    session: &str,
    steps: &[String],
    extra_existing: &[String],
    now: &str,
) -> rusqlite::Result<Vec<String>> {
    replace_proposals_in_goal(c, session, steps, extra_existing, None, i64::MAX, now)
}

/// `replace_proposals` under a goal: the goal's open proposals (from all its sessions) stay at most `max_open`.
pub fn replace_proposals_in_goal(
    c: &Connection,
    session: &str,
    steps: &[String],
    extra_existing: &[String],
    goal: Option<i64>,
    max_open: i64,
    now: &str,
) -> rusqlite::Result<Vec<String>> {
    c.execute("DELETE FROM proposals WHERE session_id = ?1", [session])?;
    let room = match goal {
        Some(g) => (max_open - crate::infra::db::open_proposals_for_goal(c, g, session)?).max(0),
        None => max_open,
    };

    // Gather existing pending items to check against
    let project: Option<String> = c
        .query_row("SELECT project FROM sessions WHERE id = ?1", [session], |r| r.get(0))
        .ok()
        .flatten();

    let mut existing = list_pending_items(c, project.as_deref()).unwrap_or_default();
    for extra in extra_existing {
        if !extra.trim().is_empty() {
            existing.push(extra.trim().to_string());
        }
    }

    // Also gather declined steps for this project (skipped for explicit `/batch-plan` wave steps so
    // re-running `/batch-plan` after dismissing an earlier plan doesn't silently drop waves).
    let declined: Vec<String> = project
        .as_deref()
        .and_then(|proj| {
            let since = (chrono::Utc::now() - chrono::Duration::days(30)).to_rfc3339();
            declined_since(c, proj, &since).ok()
        })
        .unwrap_or_default();

    // Commit/push chores: a goal's gates already ask for them; elsewhere one pending per project is enough.
    let mut vcs_pending = goal.is_some()
        || existing.iter().any(|e| crate::domain::agents::is_vcs_step(e))
        || declined.iter().any(|e| crate::domain::agents::is_vcs_step(e));
    let mut saved = Vec::new();
    for step in steps {
        let clean = step.trim();
        if clean.is_empty() {
            continue;
        }
        if saved.len() as i64 >= room {
            break;
        }
        if crate::domain::agents::is_vcs_step(clean) {
            if vcs_pending {
                continue;
            }
            vcs_pending = true;
        }
        // Check against active items, saved steps in this turn, and (for non-wave steps) recent declined steps.
        let is_wave = crate::domain::agents::is_wave_step(clean);
        if crate::domain::agents::is_duplicate_step(clean, &existing)
            || crate::domain::agents::is_duplicate_step(clean, &saved)
            || (!is_wave && crate::domain::agents::is_duplicate_step(clean, &declined))
        {
            continue;
        }
        c.execute(
            "INSERT INTO proposals (session_id, text, created_at, goal_id) VALUES (?1, ?2, ?3, ?4)",
            params![session, clean, now, goal],
        )?;
        saved.push(clean.to_string());
    }

    Ok(saved)
}

/// Every open proposal, newest session first, with its session's title and project and its goal.
pub fn list_proposals(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare(
        "SELECT p.id, p.session_id, p.text, p.created_at, s.title, s.project, s.engine,
           CASE WHEN g.kind = 'goal' THEN p.goal_id END, CASE WHEN g.kind = 'goal' THEN g.title END, p.kind, s.depth,
           CASE WHEN g.kind = 'group' THEN p.goal_id END, CASE WHEN g.kind = 'group' THEN g.title END,
           t.short
         FROM proposals p JOIN sessions s ON s.id = p.session_id LEFT JOIN goals g ON g.id = p.goal_id
         LEFT JOIN titles t ON t.kind = 'proposal' AND t.ref_id = CAST(p.id AS TEXT)
         WHERE s.status != 'closed' OR (g.kind = 'goal' AND p.kind IN ('gate', 'done', 'review'))
         ORDER BY p.created_at DESC, p.id",
    )?;
    let rows = st.query_map([], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?, "session": r.get::<_, String>(1)?, "text": r.get::<_, String>(2)?,
            "createdAt": r.get::<_, String>(3)?, "title": r.get::<_, String>(4)?, "project": r.get::<_, Option<String>>(5)?,
            "engine": r.get::<_, Option<String>>(6)?, "goal": r.get::<_, Option<i64>>(7)?, "goalTitle": r.get::<_, Option<String>>(8)?,
            "kind": r.get::<_, String>(9)?, "depth": r.get::<_, i64>(10)?,
            "group": r.get::<_, Option<i64>>(11)?, "groupTitle": r.get::<_, Option<String>>(12)?,
            "shortTitle": r.get::<_, Option<String>>(13)?,
        }))
    })?;
    rows.collect()
}

/// A proposal taken off the board.
pub struct Taken {
    pub session: String,
    pub text: String,
    pub goal: Option<i64>,
    /// step | done | review | gate
    pub kind: String,
}

/// Removes one proposal, returning it when it existed.
pub fn take_proposal(c: &Connection, id: i64) -> rusqlite::Result<Option<Taken>> {
    let found = c
        .query_row(
            "SELECT p.session_id, p.text, CASE WHEN g.kind = 'goal' THEN p.goal_id END, p.kind
             FROM proposals p LEFT JOIN goals g ON g.id = p.goal_id WHERE p.id = ?1",
            [id],
            |r| {
                Ok(Taken { session: r.get(0)?, text: r.get(1)?, goal: r.get(2)?, kind: r.get(3)? })
            },
        )
        .map(Some)
        .or_else(|e| if e == rusqlite::Error::QueryReturnedNoRows { Ok(None) } else { Err(e) })?;
    c.execute("DELETE FROM proposals WHERE id = ?1", [id])?;
    Ok(found)
}

/// Puts a proposal under a goal (promoting a Decision to a goal).
pub fn set_proposal_goal(c: &Connection, id: i64, goal: i64) -> rusqlite::Result<bool> {
    Ok(c.execute("UPDATE proposals SET goal_id = ?2 WHERE id = ?1", rusqlite::params![id, goal])? == 1)
}

/// Remembers a dismissed next step for its project.
pub fn add_declined(c: &Connection, project: &str, text: &str, now: &str) -> rusqlite::Result<()> {
    c.execute("INSERT INTO declined (project, text, created_at) VALUES (?1, ?2, ?3)", params![project, text, now])?;
    Ok(())
}

/// A project's steps the user declined since `since` (RFC 3339), newest first, at most 10.
pub fn declined_since(c: &Connection, project: &str, since: &str) -> rusqlite::Result<Vec<String>> {
    let mut st = c.prepare(
        "SELECT text FROM declined WHERE project = ?1 COLLATE NOCASE AND created_at >= ?2 ORDER BY id DESC LIMIT 10",
    )?;
    let rows = st.query_map(params![project, since], |r| r.get(0))?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::db::tasks::add_task;

    #[test]
    fn replace_proposals_filters_duplicates_against_pending_tasks_and_proposals() {
        let ws = std::env::temp_dir().join(format!("relie-prop-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::create_dir_all(&ws);
        let c = crate::infra::db::open(&ws).unwrap();

        let now = "2026-11-09T20:00:00Z";
        // Create session
        c.execute(
            "INSERT INTO sessions (id, title, status, engine, project, created_at, updated_at) VALUES ('s1', 'Test', 'idle', 'claude', 'Relie', ?1, ?1)",
            [now],
        ).unwrap();

        // Add a pending task
        add_task(&c, "Fix memory leak in parser", None, None, 2, Some("Relie"), now).unwrap();

        // Steps proposed by agent include:
        // 1. Duplicate of pending task: "fix memory leak in parser"
        // 2. New step: "Add comprehensive unit tests"
        // 3. Repeated new step within the same block: "add comprehensive unit tests."
        // 4. Duplicate of handoff: "Sync with main"
        let proposed = vec![
            "Fix memory leak in parser".to_string(),
            "Add comprehensive unit tests".to_string(),
            "add comprehensive unit tests.".to_string(),
            "Sync with main".to_string(),
        ];
        let handoff = vec!["- [ ] Sync with main".to_string()];

        let saved = replace_proposals(&c, "s1", &proposed, &handoff, now).unwrap();

        // Only "Add comprehensive unit tests" should be saved
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0], "Add comprehensive unit tests");

        let open = list_proposals(&c).unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0]["text"], "Add comprehensive unit tests");
        assert_eq!(open[0]["engine"], "claude");
    }

    #[test]
    fn list_pending_items_scopes_proposals_by_project() {
        let ws = std::env::temp_dir().join(format!("relie-prop-scope-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::create_dir_all(&ws);
        let c = crate::infra::db::open(&ws).unwrap();

        let now = "2026-11-09T20:00:00Z";
        c.execute(
            "INSERT INTO sessions (id, title, status, engine, project, created_at, updated_at) VALUES ('s1', 'Relie Ses', 'idle', 'claude', 'Relie', ?1, ?1)",
            [now],
        ).unwrap();
        c.execute(
            "INSERT INTO sessions (id, title, status, engine, project, created_at, updated_at) VALUES ('s2', 'Notes Ses', 'idle', 'claude', 'Notes', ?1, ?1)",
            [now],
        ).unwrap();

        c.execute("INSERT INTO proposals (session_id, text, created_at) VALUES ('s1', 'Improve agent prompt', ?1)", [now]).unwrap();
        c.execute("INSERT INTO proposals (session_id, text, created_at) VALUES ('s2', 'Format APA 7 citations', ?1)", [now]).unwrap();

        let relie_pending = list_pending_items(&c, Some("Relie")).unwrap();
        assert!(relie_pending.iter().any(|p| p.contains("Improve agent prompt")));
        assert!(!relie_pending.iter().any(|p| p.contains("Format APA 7 citations")));

        let all_pending = list_pending_items(&c, None).unwrap();
        assert!(all_pending.iter().any(|p| p.contains("Improve agent prompt")));
        assert!(all_pending.iter().any(|p| p.contains("Format APA 7 citations")));
    }

    #[test]
    fn list_proposals_keeps_goal_gate_done_review_from_closed_sessions() {
        let ws = std::env::temp_dir().join(format!("relie-prop-closed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::create_dir_all(&ws);
        let c = crate::infra::db::open(&ws).unwrap();

        let now = "2026-11-22T22:45:00Z";
        let g = crate::infra::db::add_goal(&c, Some("relie"), "Fix autopilot", "keep gates visible", "", now).unwrap();
        c.execute(
            "INSERT INTO sessions (id, title, status, engine, project, goal_id, created_at, updated_at) VALUES ('s-closed', 'Closed Ses', 'closed', 'claude', 'relie', ?1, ?2, ?2)",
            params![g, now],
        ).unwrap();
        c.execute(
            "INSERT INTO sessions (id, title, status, engine, project, created_at, updated_at) VALUES ('s-loose', 'Loose Closed', 'closed', 'claude', 'relie', ?1, ?1)",
            [now],
        ).unwrap();

        c.execute("INSERT INTO proposals (session_id, text, created_at, goal_id, kind) VALUES ('s-closed', 'Closed step', ?1, ?2, 'step')", params![now, g]).unwrap();
        c.execute("INSERT INTO proposals (session_id, text, created_at, goal_id, kind) VALUES ('s-closed', 'Commit files', ?1, ?2, 'gate')", params![now, g]).unwrap();
        c.execute("INSERT INTO proposals (session_id, text, created_at, goal_id, kind) VALUES ('s-closed', 'Goal met', ?1, ?2, 'done')", params![now, g]).unwrap();
        c.execute("INSERT INTO proposals (session_id, text, created_at, goal_id, kind) VALUES ('s-closed', 'Review chain', ?1, ?2, 'review')", params![now, g]).unwrap();
        c.execute("INSERT INTO proposals (session_id, text, created_at, kind) VALUES ('s-loose', 'Loose closed gate', ?1, 'gate')", [now]).unwrap();

        let open = list_proposals(&c).unwrap();
        let texts: Vec<&str> = open.iter().filter_map(|v| v["text"].as_str()).collect();
        assert_eq!(texts.len(), 3, "got {texts:?}");
        assert!(texts.contains(&"Commit files"));
        assert!(texts.contains(&"Goal met"));
        assert!(texts.contains(&"Review chain"));
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn replace_proposals_in_goal_keeps_wave_steps_even_if_declined() {
        let ws = std::env::temp_dir().join(format!("relie-prop-waves-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::create_dir_all(&ws);
        let c = crate::infra::db::open(&ws).unwrap();

        let now = chrono::Utc::now().to_rfc3339();
        let g = crate::infra::db::add_goal(&c, Some("Engineering"), "Sector inspector", "panel works", "", &now).unwrap();
        c.execute(
            "INSERT INTO sessions (id, title, status, engine, project, goal_id, created_at, updated_at) VALUES ('s1', 'Plan', 'idle', 'claude', 'Engineering', ?1, ?2, ?2)",
            params![g, now],
        ).unwrap();

        // Simulate user dismissing an earlier /batch-plan and a regular step
        add_declined(&c, "Engineering", "[Wave 1] Add metadata fields to CosmicBody in ops_model.rs", &now).unwrap();
        add_declined(&c, "Engineering", "[Wave 1] Create ops_panel.rs and export in lib.rs", &now).unwrap();
        add_declined(&c, "Engineering", "[Wave 2] Populate CosmicBody fields in ops_bridge.rs", &now).unwrap();
        add_declined(&c, "Engineering", "[Next] Add telemetry for failed restores", &now).unwrap();

        let proposed = vec![
            "[Wave 1] Add metadata fields to CosmicBody in ops_model.rs".to_string(),
            "[Wave 1] Create ops_panel.rs and export in lib.rs".to_string(),
            "[Wave 2] Populate CosmicBody fields in ops_bridge.rs".to_string(),
            "[Wave 2] Wire render_ops_panel in ops_view.rs".to_string(),
            "[Next] Add telemetry for failed restores".to_string(),
        ];

        let saved = replace_proposals_in_goal(&c, "s1", &proposed, &[], Some(g), 10, &now).unwrap();
        assert_eq!(saved.len(), 4, "all 4 wave steps should survive even when previously declined, got {saved:?}");
        assert!(!saved.iter().any(|s| s.contains("telemetry")), "non-wave declined step should still be filtered");
        let _ = std::fs::remove_dir_all(&ws);
    }
}
