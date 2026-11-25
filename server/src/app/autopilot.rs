//! Goal Autopilot: runs the open next steps of goals switched to `autopilot:on`, one at a time, without waiting for
//! the user's go. It stops at anything that is the user's call:
//! - a gate (commit / push / promote), a "goal met?" ([Done]) or a chain review ([Review]) on the board;
//! - an agent waiting on the user (a permission prompt or AskUserQuestion) or a `blocked` goal;
//! - an empty quota window for the step's engine/model (app::limits), until it refills.
//!
//! Bounded: one tick at a time, at most `MAX_LAUNCHES_PER_TICK` steps started per tick, and a goal with a session
//! still running is left alone (its turn ends with new steps, the next tick takes the first one). Each start or
//! pause is a `note` in the goal log; a pause is logged once, not every tick.
use super::{emit, AppState, Result};
use crate::infra::db;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, OnceLock,
    },
    time::Duration,
};
use tokio::sync::Notify;

/// How often the autopilot looks for work.
pub const EVERY: Duration = Duration::from_secs(60);
/// Steps started per tick, across all goals.
const MAX_LAUNCHES_PER_TICK: usize = 1;

/// What the autopilot does with one goal this tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Approve this proposal (a plain next step).
    Run { proposal: i64, session: String, text: String },
    /// Hold until the user acts.
    Pause(String),
    /// Nothing to do now (a turn is running, or no open steps).
    Idle,
}

/// Goals with autopilot on that are still open (not done / dropped), oldest first.
fn autopilot_goals(c: &Connection) -> rusqlite::Result<Vec<(i64, String)>> {
    let mut st = c.prepare(
        "SELECT id, status FROM goals WHERE autopilot != 0 AND kind = 'goal' AND status NOT IN ('done', 'dropped') ORDER BY id",
    )?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

/// Decides what to do with one goal. `live` says whether a session has a CLI process; `waiting` whether its agent
/// waits on the user.
pub fn plan_goal(c: &Connection, goal: i64, status: &str, live: &dyn Fn(&str) -> bool, waiting: &dyn Fn(&str) -> bool) -> rusqlite::Result<Plan> {
    if status == "blocked" {
        return Ok(Plan::Pause("the goal is blocked".into()));
    }
    let sessions: Vec<(String, String)> = {
        let mut st = c.prepare("SELECT id, status FROM sessions WHERE goal_id = ?1 AND status != 'closed'")?;
        let rows = st.query_map([goal], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    if let Some((sid, _)) = sessions.iter().find(|(sid, _)| waiting(sid)) {
        return Ok(Plan::Pause(format!("session {sid} is waiting on your answer")));
    }
    if sessions.iter().any(|(sid, st)| st == "running" || live(sid)) {
        return Ok(Plan::Idle);
    }
    let batch_running: bool = c
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM batches WHERE goal_id = ?1 AND status = 'running')",
            [goal],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if batch_running {
        return Ok(Plan::Idle);
    }
    let proposals: Vec<(i64, String, String, String)> = {
        let mut st = c.prepare(
            "SELECT p.id, p.session_id, p.text, p.kind FROM proposals p JOIN sessions s ON s.id = p.session_id
             WHERE p.goal_id = ?1 AND (s.status != 'closed' OR p.kind IN ('gate', 'done', 'review')) ORDER BY p.id",
        )?;
        let rows = st.query_map([goal], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    // The user's calls come first: more steps would stack edits on an uncommitted gate or past a review.
    if let Some((_, _, text, _)) = proposals.iter().find(|p| p.3 == "gate") {
        return Ok(Plan::Pause(format!("gate waiting for you: {}", clip(text, 120))));
    }
    if proposals.iter().any(|p| p.3 == "done") {
        return Ok(Plan::Pause("an agent says the goal is met; confirm or reopen it".into()));
    }
    if proposals.iter().any(|p| p.3 == "review") {
        return Ok(Plan::Pause("the chain reached its step budget; review it to continue".into()));
    }
    if proposals.iter().any(|p| p.3 == "step" && super::goals::is_wave_step(&p.2)) {
        return Ok(Plan::Pause("wave plan ready — review and click Run All in Parallel".into()));
    }
    Ok(match proposals.into_iter().find(|p| p.3 == "step") {
        Some((proposal, session, text, _)) => Plan::Run { proposal, session, text },
        None => Plan::Idle,
    })
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

/// Last pause reason logged per goal, so a pause is noted once.
fn paused() -> &'static Mutex<HashMap<i64, String>> {
    static P: OnceLock<Mutex<HashMap<i64, String>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

/// Logs a pause in the goal log when it's new for that goal. Returns whether it was new.
fn note_pause(s: &AppState, goal: i64, reason: &str) -> bool {
    let mut map = paused().lock().unwrap();
    if map.get(&goal).is_some_and(|r| r == reason) {
        return false;
    }
    map.insert(goal, reason.to_string());
    drop(map);
    let now = chrono::Utc::now().to_rfc3339();
    let _ = db::add_event(&s.db.lock().unwrap(), goal, "note", None, &format!("autopilot paused: {reason}"), &now);
    true
}

static TICKING: AtomicBool = AtomicBool::new(false);

/// Releases the tick guard even if a tick panics.
struct Ticking;
impl Drop for Ticking {
    fn drop(&mut self) {
        TICKING.store(false, Ordering::SeqCst);
    }
}

/// One pass over the autopilot goals: starts at most `MAX_LAUNCHES_PER_TICK` steps and notes new pauses.
/// Returns `{ launched: [{goal, proposal, text}], paused: [{goal, reason}], skipped? }`.
pub async fn tick(s: &AppState) -> Result<Value> {
    if TICKING.swap(true, Ordering::SeqCst) {
        return Ok(json!({ "launched": [], "paused": [], "skipped": "a tick is already running" }));
    }
    let _guard = Ticking;

    let plans: Vec<(i64, Plan)> = {
        let live = |sid: &str| s.procs.lock().unwrap().contains_key(sid);
        let waiting = |sid: &str| super::approvals::waiting(s, sid);
        let c = s.db.lock().unwrap();
        let goals = autopilot_goals(&c).map_err(super::e500)?;
        let mut out = Vec::with_capacity(goals.len());
        for (g, status) in goals {
            out.push((g, plan_goal(&c, g, &status, &live, &waiting).map_err(super::e500)?));
        }
        out
    };
    // Goals no longer on autopilot (or closed) forget their last pause.
    paused().lock().unwrap().retain(|g, _| plans.iter().any(|(p, _)| p == g));

    let mut launched = Vec::new();
    let mut paused_now = Vec::new();
    let mut changed = false;
    for (goal, plan) in plans {
        match plan {
            Plan::Idle => {}
            Plan::Pause(reason) => {
                changed |= note_pause(s, goal, &reason);
                paused_now.push(json!({ "goal": goal, "reason": reason }));
            }
            Plan::Run { proposal, session, text } => {
                if launched.len() >= MAX_LAUNCHES_PER_TICK {
                    continue;
                }
                let meta = db::session_meta(&s.db.lock().unwrap(), &session).ok();
                let (engine, model) = meta.map(|m| (m.engine, m.model)).unwrap_or_else(|| ("claude".into(), None));
                if let Some(block) = super::limits::gate(s, &engine, model.as_deref()).await {
                    let reason = block.message();
                    changed |= note_pause(s, goal, &reason);
                    paused_now.push(json!({ "goal": goal, "reason": reason }));
                    continue;
                }
                paused().lock().unwrap().remove(&goal);
                let now = chrono::Utc::now().to_rfc3339();
                match super::sessions::approve_proposal(s, proposal, None, None, false).await {
                    Ok(_) => {
                        let _ = db::add_event(&s.db.lock().unwrap(), goal, "note", None, &format!("autopilot started: {}", clip(&text, 160)), &now);
                        launched.push(json!({ "goal": goal, "proposal": proposal, "text": text }));
                    }
                    Err(e) => {
                        let reason = format!("couldn't start a step: {}", e);
                        let _ = note_pause(s, goal, &reason);
                        paused_now.push(json!({ "goal": goal, "reason": reason }));
                    }
                }
                changed = true;
            }
        }
    }
    let out = json!({ "launched": launched, "paused": paused_now });
    if changed {
        emit(s, json!({ "type": "autopilot", "launched": out["launched"], "paused": out["paused"] }));
        emit(s, json!({ "type": "goals" }));
    }
    Ok(out)
}

static NOTIFY: OnceLock<Notify> = OnceLock::new();

fn notify() -> &'static Notify {
    NOTIFY.get_or_init(Notify::new)
}

/// Wakes the autopilot loop to run a tick immediately (e.g. when a goal's autopilot is turned on or a session finishes).
pub fn nudge() {
    notify().notify_one();
}

/// Runs `tick` every `EVERY` (or when nudged) while Relie runs (the first timed tick after a full interval, so startup settles first).
pub fn spawn(s: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval_at(tokio::time::Instant::now() + EVERY, EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let n = notify();
        loop {
            tokio::select! {
                _ = every.tick() => {}
                _ = n.notified() => {}
            }
            if let Err(e) = tick(&s).await {
                eprintln!("[relie] autopilot: {}", e);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::db::{add_goal, create_session, put_special_proposal, replace_proposals_in_goal, set_lineage, update_goal};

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
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let ws = std::env::temp_dir().join(format!("relie-autopilot-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        TestDb { conn: Some(db::open(&ws).unwrap()), ws }
    }

    fn goal_with_steps(c: &Connection, steps: &[&str]) -> i64 {
        let g = add_goal(c, Some("relie"), "Ship autopilot", "tick runs steps", "", "now").unwrap();
        update_goal(c, g, None, None, None, None, Some(true)).unwrap();
        create_session(c, "s1", "t", "claude", Some("relie"), "now").unwrap();
        set_lineage(c, "s1", Some(g), None, 1).unwrap();
        c.execute("UPDATE sessions SET status = 'idle' WHERE id = 's1'", []).unwrap();
        let steps: Vec<String> = steps.iter().map(|s| s.to_string()).collect();
        replace_proposals_in_goal(c, "s1", &steps, &[], Some(g), 5, "now").unwrap();
        g
    }

    const NO: &dyn Fn(&str) -> bool = &|_| false;

    #[test]
    fn picks_the_first_open_step() {
        let c = db();
        let g = goal_with_steps(&c, &["[Immediate] Write the tick loop", "[Next] Add a test for pauses"]);
        assert_eq!(autopilot_goals(&c).unwrap(), vec![(g, "open".to_string())]);
        match plan_goal(&c, g, "open", NO, NO).unwrap() {
            Plan::Run { session, text, .. } => {
                assert_eq!(session, "s1");
                assert!(text.contains("tick loop"), "{text}");
            }
            other => panic!("expected Run, got {other:?}"),
        }
    }

    #[test]
    fn pauses_on_gates_reviews_and_questions() {
        let c = db();
        let g = goal_with_steps(&c, &["[Next] Add a test for pauses"]);
        let yes: &dyn Fn(&str) -> bool = &|_| true;
        assert!(matches!(plan_goal(&c, g, "open", NO, yes).unwrap(), Plan::Pause(r) if r.contains("waiting on your answer")));
        assert_eq!(plan_goal(&c, g, "open", yes, NO).unwrap(), Plan::Idle, "a live turn is left alone");
        assert!(matches!(plan_goal(&c, g, "blocked", NO, NO).unwrap(), Plan::Pause(_)));

        put_special_proposal(&c, "s1", Some(g), "review", "[Review] Continue?", "now").unwrap();
        assert!(matches!(plan_goal(&c, g, "open", NO, NO).unwrap(), Plan::Pause(r) if r.contains("budget")));
        put_special_proposal(&c, "s1", Some(g), "gate", "[Gate] Commit 2 files", "now").unwrap();
        assert!(matches!(plan_goal(&c, g, "open", NO, NO).unwrap(), Plan::Pause(r) if r.starts_with("gate")));
    }

    #[test]
    fn skips_goals_off_autopilot_or_closed_and_running_sessions() {
        let c = db();
        let g = goal_with_steps(&c, &["[Next] Add a test"]);
        c.execute("UPDATE sessions SET status = 'running' WHERE id = 's1'", []).unwrap();
        assert_eq!(plan_goal(&c, g, "working", NO, NO).unwrap(), Plan::Idle);
        update_goal(&c, g, None, None, None, None, Some(false)).unwrap();
        assert!(autopilot_goals(&c).unwrap().is_empty());
        update_goal(&c, g, None, None, None, None, Some(true)).unwrap();
        c.execute("UPDATE goals SET status = 'done' WHERE id = ?1", [g]).unwrap();
        assert!(autopilot_goals(&c).unwrap().is_empty());
    }

    #[test]
    fn pauses_on_gate_done_and_review_even_when_session_is_closed() {
        let c = db();
        let g = goal_with_steps(&c, &["[Next] Closed step should not run"]);
        c.execute("UPDATE sessions SET status = 'closed' WHERE id = 's1'", []).unwrap();
        assert_eq!(plan_goal(&c, g, "open", NO, NO).unwrap(), Plan::Idle, "plain steps on closed sessions stay ignored");

        for (kind, text, expected) in [
            ("review", "[Review] Continue?", "budget"),
            ("done", "[Done] Goal met", "goal is met"),
            ("gate", "[Gate] Commit 2 files", "gate waiting for you"),
        ] {
            put_special_proposal(&c, "s1", Some(g), kind, text, "now").unwrap();
            assert!(
                matches!(plan_goal(&c, g, "open", NO, NO).unwrap(), Plan::Pause(r) if r.contains(expected)),
                "expected Pause containing {expected:?} for closed session {kind}"
            );
        }
    }

    #[test]
    fn defaults_off_persists_toggle_and_resumes_after_running_session() {
        let c = db();
        let g = add_goal(&c, Some("relie"), "Toggle test", "autopilot persists", "", "now").unwrap();
        let listed = db::list_goals(&c).unwrap();
        let row = listed.iter().find(|v| v["id"] == g).unwrap();
        assert_eq!(row["autopilot"], json!(false), "new goals must default to autopilot off");
        assert!(autopilot_goals(&c).unwrap().is_empty());

        create_session(&c, "s1", "t", "claude", Some("relie"), "now").unwrap();
        set_lineage(&c, "s1", Some(g), None, 1).unwrap();
        // Session is running when user toggles autopilot ON.
        c.execute("UPDATE sessions SET status = 'running' WHERE id = 's1'", []).unwrap();
        update_goal(&c, g, None, None, None, None, Some(true)).unwrap();
        let listed = db::list_goals(&c).unwrap();
        assert_eq!(listed.iter().find(|v| v["id"] == g).unwrap()["autopilot"], json!(true));
        assert_eq!(autopilot_goals(&c).unwrap(), vec![(g, "open".to_string())]);
        assert_eq!(plan_goal(&c, g, "open", NO, NO).unwrap(), Plan::Idle, "running session stays undisturbed");

        // Session finishes and proposes next pending steps -> autopilot picks up the first step.
        c.execute("UPDATE sessions SET status = 'idle' WHERE id = 's1'", []).unwrap();
        let steps = vec!["[Next] Pick up after turn".to_string()];
        replace_proposals_in_goal(&c, "s1", &steps, &[], Some(g), 5, "now").unwrap();
        assert!(matches!(plan_goal(&c, g, "open", NO, NO).unwrap(), Plan::Run { session, .. } if session == "s1"));

        // Toggling autopilot OFF ceases automatic execution and persists.
        update_goal(&c, g, None, None, None, None, Some(false)).unwrap();
        let listed = db::list_goals(&c).unwrap();
        assert_eq!(listed.iter().find(|v| v["id"] == g).unwrap()["autopilot"], json!(false));
        assert!(autopilot_goals(&c).unwrap().is_empty());
    }

    #[test]
    fn pauses_on_wave_plan_steps_and_active_batches() {
        let c = db();
        let g = goal_with_steps(&c, &["[Wave 1] Task A", "[W2] Task B"]);
        assert!(
            matches!(plan_goal(&c, g, "open", NO, NO).unwrap(), Plan::Pause(r) if r.contains("Run All in Parallel")),
            "wave-tagged proposals must pause autopilot for parallel batch launch"
        );

        // Once wave proposals are replaced by a normal follow-up step, autopilot resumes.
        let follow_up = vec!["[Next] Verify merged batch".to_string()];
        replace_proposals_in_goal(&c, "s1", &follow_up, &[], Some(g), 5, "now").unwrap();
        assert!(matches!(plan_goal(&c, g, "open", NO, NO).unwrap(), Plan::Run { session, .. } if session == "s1"));

        // While a parallel batch is running for the goal, autopilot stays idle.
        c.execute(
            "INSERT INTO batches (goal_id, source_session_id, title, project, repo_root, base_branch, integration_branch, status, max_concurrency, created_at, updated_at)
             VALUES (?1, 's1', 'Batch #1', 'relie', '', 'main', 'relie/b1', 'running', 3, 'now', 'now')",
            [g],
        )
        .unwrap();
        assert_eq!(plan_goal(&c, g, "open", NO, NO).unwrap(), Plan::Idle);
    }
}
