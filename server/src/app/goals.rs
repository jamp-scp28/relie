//! Goals: the scope a chain of approved next steps must serve. Scope is enforced here, in code, not left to the agent:
//! open proposals per goal are capped, a chain stops after `max_depth` approved steps and asks the user to review the
//! goal, `[Done]` closes it once the user confirms, and off-goal ideas are parked instead of becoming Decisions.
//! Also file claims: which uncommitted files each live session edited in a shared repo.
use super::{e500, emit, AppState, Error, Result};
pub(crate) use crate::domain::agents::is_wave_step;
use crate::domain::agents::{done_step, goal_rule_with_cap, GoalStatus, NEXT_STEPS_RULE};
use crate::infra::{db, gitstatus};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::SystemTime;

/// A chain without a goal still stops after this many approved steps.
pub const MAX_DEPTH_NO_GOAL: i64 = 4;
/// Open proposals a session without a goal may keep.
const MAX_OPEN_NO_GOAL: i64 = 3;
/// Claims older than this belong to a session that crashed or was forgotten.
const CLAIM_TTL_HOURS: i64 = 24;

fn changed(s: &AppState) {
    emit(s, json!({ "type": "goals" }));
    emit(s, json!({ "type": "proposals" }));
}

/// GET /goals: goals and groups with progress, and the parked ideas.
pub fn list(s: &AppState) -> Result<Value> {
    let c = s.db.lock().unwrap();
    Ok(json!({ "goals": db::list_goals(&c).map_err(e500)?, "parked": db::list_parked(&c).map_err(e500)? }))
}

/// GET /goals/{id}/events: the goal's log, oldest first.
pub fn events(s: &AppState, id: i64) -> Result<Value> {
    let c = s.db.lock().unwrap();
    db::get_goal(&c, id).map_err(e500)?.ok_or_else(|| Error::NotFound("No such goal".into()))?;
    Ok(json!({ "events": db::goal_events_json(&c, id).map_err(e500)? }))
}

/// POST /goals: a new goal; with `session`, that session works toward it: the steps it has open and the ones it
/// proposes from now on belong to the goal. (Also what a `goal:` line in a follow-up message does.)
pub fn create(s: &AppState, project: Option<&str>, title: &str, done_when: &str, non_goals: &str, session: Option<&str>) -> Result<Value> {
    if title.trim().is_empty() {
        return Err(Error::Bad("A goal needs a title".into()));
    }
    let now = chrono::Utc::now().to_rfc3339();
    let c = s.db.lock().unwrap();
    let project = project.map(str::trim).filter(|p| !p.is_empty()).map(String::from).or_else(|| {
        session.and_then(|sid| db::session_meta(&c, sid).ok()).and_then(|m| m.project)
    });
    let id = db::add_goal(&c, project.as_deref(), title, done_when, non_goals, &now).map_err(e500)?;
    if let Some(sid) = session {
        db::join_goal(&c, sid, id, true).map_err(e500)?;
        db::settle_status(&c, id, None, &now).map_err(e500)?;
    }
    drop(c);
    changed(s);
    if let Some(sid) = session {
        crate::app::sessions::emit_session(s, sid);
    }
    Ok(json!({ "id": id }))
}

/// POST /sessions/{id}/goal {goalId}: links a session to an existing open goal (or unlinks when null).
pub fn link_session(s: &AppState, session_id: &str, goal_id: Option<i64>) -> Result<Value> {
    let now = chrono::Utc::now().to_rfc3339();
    let c = s.db.lock().unwrap();
    let sess = db::get_session(&c, session_id).map_err(e500)?.ok_or_else(|| Error::NotFound("No such session".into()))?;
    let prev_goal = sess["goalId"].as_i64();
    if let Some(gid) = goal_id {
        let g = db::get_goal(&c, gid).map_err(e500)?.ok_or_else(|| Error::NotFound("No such goal".into()))?;
        if g.kind != "goal" {
            return Err(Error::Bad("Cannot link a session to a group".into()));
        }
        if !g.is_open() {
            return Err(Error::Bad("That goal is already closed".into()));
        }
        db::join_goal(&c, session_id, gid, true).map_err(e500)?;
        db::add_event(&c, gid, "linked", Some(session_id), "", &now).map_err(e500)?;
        db::settle_status(&c, gid, None, &now).map_err(e500)?;
    } else {
        c.execute("UPDATE sessions SET goal_id = NULL, depth = 0 WHERE id = ?1", [session_id]).map_err(e500)?;
    }
    if let Some(old_gid) = prev_goal.filter(|&g| Some(g) != goal_id) {
        let _ = db::settle_status(&c, old_gid, None, &now);
    }
    drop(c);
    changed(s);
    crate::app::sessions::emit_session(s, session_id);
    Ok(json!({ "ok": true, "goalId": goal_id }))
}

/// POST /goals with kind "group": a bucket for loose things in a project (e.g. "Q1 deadlines").
pub fn create_group(s: &AppState, project: Option<&str>, title: &str) -> Result<Value> {
    if title.trim().is_empty() {
        return Err(Error::Bad("A group needs a name".into()));
    }
    let project = project.map(str::trim).filter(|p| !p.is_empty());
    let id = db::group(&s.db.lock().unwrap(), project, title, &chrono::Utc::now().to_rfc3339()).map_err(e500)?;
    changed(s);
    Ok(json!({ "id": id }))
}

/// PATCH /goals/{id}: edit the text, cap or autopilot, or set a status the user may set: done | dropped (closes it and
/// clears its open proposals), blocked, or open/reopened (brings a closed goal back, like POST /goals/{id}/reopen).
/// working and waiting are Rust's to set.
pub fn update(s: &AppState, id: i64, r: &Value) -> Result<Value> {
    let now = chrono::Utc::now().to_rfc3339();
    let c = s.db.lock().unwrap();
    let g = db::get_goal(&c, id).map_err(e500)?.ok_or_else(|| Error::NotFound("No such goal".into()))?;
    let str_of = |k: &str| r[k].as_str();
    db::update_goal(&c, id, str_of("title"), str_of("doneWhen"), str_of("nonGoals"), r["maxOpen"].as_i64().map(|n| n.clamp(1, 10)), r["autopilot"].as_bool())
        .map_err(e500)?;
    let reason = str_of("reason").unwrap_or("");
    match str_of("status") {
        Some(st @ ("done" | "dropped")) => {
            let sids: Vec<(String, String)> = {
                let mut st = c.prepare("SELECT id, status FROM sessions WHERE goal_id = ?1 AND status != 'closed'").map_err(e500)?;
                let rows = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e500)?;
                rows.collect::<rusqlite::Result<Vec<_>>>().map_err(e500)?
            };
            db::close_goal(&c, id, st, &now).map_err(e500)?;
            drop(c);
            for (sid, prev_status) in &sids {
                if prev_status == "running" {
                    crate::app::sessions::signal_stop(s, sid, crate::app::StopReason::UserStop);
                }
                if let Some(list) = s.queues.lock().unwrap().get_mut(sid.as_str()) {
                    list.clear();
                }
                crate::app::sessions::emit_session(s, sid);
            }
            changed(s);
            return Ok(json!({ "ok": true }));
        }
        Some("open" | "reopened") if db::is_closed(&g.status) => {
            db::reopen_goal(&c, id, reason, None, &now).map_err(e500)?;
        }
        Some("open" | "reopened") => {}
        Some("blocked") => {
            db::set_goal_status(&c, id, "blocked", None, reason, &now).map_err(e500)?;
        }
        Some(st @ ("working" | "waiting")) => return Err(Error::Bad(format!("Relie sets \"{st}\" itself"))),
        Some(other) => return Err(Error::Bad(format!("Unknown goal status \"{other}\""))),
        None => {}
    }
    drop(c);
    changed(s);
    if r["autopilot"].as_bool() == Some(true) {
        super::autopilot::nudge();
    }
    Ok(json!({ "ok": true }))
}

/// POST /goals/{id}/reopen {reason}: a bug after done brings the same goal back (its history stays in one row).
pub fn reopen(s: &AppState, id: i64, reason: &str) -> Result<Value> {
    let c = s.db.lock().unwrap();
    let g = db::get_goal(&c, id).map_err(e500)?.ok_or_else(|| Error::NotFound("No such goal".into()))?;
    if g.kind != "goal" {
        return Err(Error::Bad("Groups don't close, so they can't be reopened".into()));
    }
    db::reopen_goal(&c, id, reason, None, &chrono::Utc::now().to_rfc3339()).map_err(e500)?;
    drop(c);
    changed(s);
    Ok(json!({ "ok": true }))
}

/// POST /goals/{id}/items {kind: task|proposal|parked, id}: moves an item into this goal or group.
pub fn move_into(s: &AppState, goal: i64, kind: &str, item: i64) -> Result<Value> {
    let c = s.db.lock().unwrap();
    db::get_goal(&c, goal).map_err(e500)?.ok_or_else(|| Error::NotFound("No such goal".into()))?;
    if !db::move_item(&c, kind, item, goal, &chrono::Utc::now().to_rfc3339()).map_err(e500)? {
        return Err(Error::NotFound(format!("No such {kind}")));
    }
    drop(c);
    changed(s);
    emit(s, json!({ "type": "tasks" }));
    Ok(json!({ "ok": true }))
}

/// POST /proposals/{id}/goal: "make this a goal". The step becomes a goal's title and stays as its first Decision.
pub fn promote_proposal(s: &AppState, pid: i64, done_when: &str, non_goals: &str) -> Result<Value> {
    let now = chrono::Utc::now().to_rfc3339();
    let c = s.db.lock().unwrap();
    let (session, text): (String, String) = c
        .query_row("SELECT session_id, text FROM proposals WHERE id = ?1", [pid], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|_| Error::NotFound("That step was already handled".into()))?;
    let project = db::session_meta(&c, &session).ok().and_then(|m| m.project);
    let title = strip_category(&text);
    let id = db::add_goal(&c, project.as_deref(), &title, done_when, non_goals, &now).map_err(e500)?;
    db::set_proposal_goal(&c, pid, id).map_err(e500)?;
    // The session that proposed it works toward the goal from now on (unless it already serves another open one),
    // so its next steps land under the goal instead of asking to be made goals again.
    let current = db::session_lineage(&c, &session).ok().and_then(|l| l.0);
    if current.and_then(|g| db::get_goal(&c, g).ok().flatten()).is_none_or(|g| !g.is_open()) {
        db::join_goal(&c, &session, id, false).map_err(e500)?;
    }
    db::settle_status(&c, id, None, &now).map_err(e500)?;
    drop(c);
    changed(s);
    Ok(json!({ "id": id }))
}

/// DELETE /parked/{id}
pub fn dismiss_parked(s: &AppState, id: i64) -> Result<Value> {
    db::take_parked(&s.db.lock().unwrap(), id).map_err(e500)?;
    emit(s, json!({ "type": "goals" }));
    Ok(json!({ "ok": true }))
}

/// True when the user's prompt invokes `/batch-plan`.
fn is_batch_plan_prompt(prompt: &str) -> bool {
    prompt
        .split_whitespace()
        .any(|tok| tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '/' && c != '-').eq_ignore_ascii_case("/batch-plan"))
}

/// The end-of-turn rule for this session: its goal's block, or the generic next-steps rule (with the chain cap).
#[cfg(test)]
pub fn turn_rule(c: &rusqlite::Connection, session: &str) -> String {
    turn_rule_for_prompt(c, session, "")
}

/// Like [`turn_rule`], but raises the step cap when the prompt invokes `/batch-plan`.
pub fn turn_rule_for_prompt(c: &rusqlite::Connection, session: &str, prompt: &str) -> String {
    let (goal, _, depth) = db::session_lineage(c, session).unwrap_or((None, None, 0));
    if let Some(g) = goal.and_then(|g| db::get_goal(c, g).ok().flatten()).filter(|g| g.is_open()) {
        let batch_plan = is_batch_plan_prompt(prompt);
        let max_open = if batch_plan { g.max_open.max(10) } else { g.max_open };
        let step_cap = if batch_plan { 8 } else { 2 };
        let room = max_open - db::open_proposals_for_goal(c, g.id, session).unwrap_or(0);
        let mut rule = goal_rule_with_cap(&g.title, &g.done_when, &g.non_goals, depth, g.max_depth, room, step_cap);
        if g.status == "reopened" {
            rule += &postmortem_note(c, &g);
        }
        return rule;
    }
    let mut rule = NEXT_STEPS_RULE.to_string();
    if depth + 1 >= MAX_DEPTH_NO_GOAL {
        rule += "\nThis session is the last of a chain of approved steps: don't propose next steps this time (Relie asks the \
                 user whether to continue); just report where things stand.";
    }
    rule
}

/// A reopened goal: why it came back, and the postmortem + lesson the agent owes.
fn postmortem_note(c: &rusqlite::Connection, g: &db::Goal) -> String {
    let reason = db::goal_events(c, g.id, None, 50)
        .unwrap_or_default()
        .into_iter()
        .find(|e| e.kind == "reopen")
        .map(|e| e.data.trim_start_matches("reason:").trim().to_string())
        .unwrap_or_default();
    let project = g.project.as_deref().unwrap_or("Relie");
    format!(
        "\nThis goal was marked done and came back (reopened {} time(s)): {reason}. Fix it, then write \
         library/{project}/wiki/postmortems/{}.md (at most 15 lines: what broke, why it got past done, what would have \
         caught it) and end with one line <lesson>the takeaway for future work</lesson>.",
        g.reopen_count, g.id
    )
}

/// What a finished turn said: its `<next-steps>`, `<parked>` ideas, `<goal-status>` and `<lesson>`.
#[derive(Default)]
pub struct TurnEnd {
    pub steps: Vec<String>,
    pub parked: Vec<String>,
    pub status: Option<GoalStatus>,
    pub lesson: Option<String>,
}

/// After a finished turn: the steps become Decisions within the session's caps. A done status (or a `[Done]` step)
/// turns into a "goal met?" Decision, a chain at its depth limit into a "review the goal" one, and `parked` ideas go
/// to the Ideas list. `blocked` / `reopen` move the goal and a `<lesson>` is logged on it. Whatever has no goal lands
/// in the project's Loose group. Returns how many steps were saved.
pub fn save_steps(c: &rusqlite::Connection, session: &str, end: &TurnEnd, handoff: &[String], now: &str) -> rusqlite::Result<usize> {
    if db::is_batch_worker(c, session) {
        return Ok(0);
    }
    let (goal_id, parent_id, mut depth) = db::session_lineage(c, session)?;
    // A reopen works on the session's goal even when it's closed: that's the point of it.
    if let (Some(GoalStatus::Reopen(why)), Some(g)) = (&end.status, goal_id) {
        db::reopen_goal(c, g, why, Some(session), now)?;
    }
    if let (Some(lesson), Some(g)) = (&end.lesson, goal_id) {
        db::add_event(c, g, "lesson", Some(session), &format!("lesson: {lesson}"), now)?;
    }
    let mut goal = goal_id.and_then(|g| db::get_goal(c, g).ok().flatten()).filter(|g| g.is_open());
    if let (Some(GoalStatus::Blocked(why)), Some(g)) = (&end.status, &goal) {
        db::set_goal_status(c, g.id, "blocked", Some(session), why, now)?;
    }
    let project = db::session_meta(c, session).ok().and_then(|m| m.project);
    // Wave plans emitted outside an open goal are promoted to their own Goal automatically.
    if goal.is_none() && is_wave_plan(&end.steps) {
        let sess_title: Option<String> = c
            .query_row("SELECT title FROM sessions WHERE id = ?1", [session], |r| r.get(0))
            .ok()
            .map(|t: String| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let fallback = end.steps.first().map(|s| strip_category(s)).filter(|t| !t.is_empty());
        let title = sess_title.or(fallback).unwrap_or_else(|| "Wave Plan".to_string());
        let new_id = db::add_goal(c, project.as_deref(), &title, "", "", now)?;
        depth = 0;
        db::set_lineage(c, session, Some(new_id), parent_id.as_deref(), depth)?;
        goal = db::get_goal(c, new_id)?;
    }
    let home = match &goal {
        Some(g) => g.id,
        None => db::loose_group(c, project.as_deref(), now)?,
    };
    for idea in &end.parked {
        db::add_parked(c, project.as_deref(), Some(home), session, idea, now)?;
    }
    let saved = place_steps(c, session, goal.as_ref(), depth, end, handoff, now)?;
    // Steps without a goal belong to the Loose group (nothing floats without a parent).
    c.execute("UPDATE proposals SET goal_id = ?2 WHERE session_id = ?1 AND goal_id IS NULL", rusqlite::params![session, home])?;
    Ok(saved)
}

fn place_steps(
    c: &rusqlite::Connection,
    session: &str,
    goal: Option<&db::Goal>,
    depth: i64,
    end: &TurnEnd,
    handoff: &[String],
    now: &str,
) -> rusqlite::Result<usize> {
    if let Some(g) = goal {
        let declared = match &end.status {
            Some(GoalStatus::Done(ev)) => Some(ev.clone()),
            _ => done_step(&end.steps),
        };
        if let Some(evidence) = declared {
            let ev = if evidence.is_empty() { "the agent says it's met".to_string() } else { evidence };
            db::put_special_proposal(c, session, Some(g.id), "done", &format!("[Done] Goal \"{}\": {ev}", g.title), now)?;
            db::add_event(c, g.id, "decision", Some(session), &format!("done proposed: {ev}"), now)?;
            return Ok(1);
        }
    }
    let steps: Vec<String> = end.steps.iter().filter(|s| !s.trim_start().to_lowercase().starts_with("[done]")).cloned().collect();
    let max_depth = goal.map_or(MAX_DEPTH_NO_GOAL, |g| g.max_depth);
    if depth + 1 >= max_depth && (goal.is_some() || !steps.is_empty()) {
        let what = match goal {
            Some(g) => format!("Goal \"{}\"", g.title),
            None => "This chain of approved steps".to_string(),
        };
        let first = steps.first().map(|s| format!(" The agent would go on with: {s}")).unwrap_or_default();
        let text = format!("[Review] {what} ran {} steps. Approve to continue it, dismiss to stop here, or close the goal.{first}", depth + 1);
        db::put_special_proposal(c, session, goal.map(|g| g.id), "review", &text, now)?;
        if let Some(g) = goal {
            db::add_event(c, g.id, "decision", Some(session), &format!("review: chain ran {} steps", depth + 1), now)?;
        }
        return Ok(1);
    }
    let base_cap = goal.map_or(MAX_OPEN_NO_GOAL, |g| g.max_open);
    let cap = if is_wave_plan(&steps) { base_cap.max(10) } else { base_cap };
    let saved = db::replace_proposals_in_goal(c, session, &steps, handoff, goal.map(|g| g.id), cap, now)?;
    if let (Some(g), false) = (goal, saved.is_empty()) {
        db::add_event(c, g.id, "decision", Some(session), &format!("steps: {}", saved.len()), now)?;
    }
    Ok(saved.len())
}
/// True when the agent emitted wave-tagged steps (`[Wave 1]`, `[W2]`, ...), e.g. via `/batch-plan`.
fn is_wave_plan(steps: &[String]) -> bool {
    steps.iter().any(|s| is_wave_step(s))
}

/// "[Next] Do x" → "Do x".
fn strip_category(step: &str) -> String {
    let t = step.trim();
    let t = match (t.starts_with('['), t.find(']')) {
        (true, Some(i)) if i < 14 => t[i + 1..].trim(),
        _ => t,
    };
    t.chars().take(200).collect()
}

// ---------- file claims ----------

/// `git status` of each repo folder before a turn (folders that aren't git repos are left out).
/// Keyed by repo root, so a session opened on a repo's subfolder still claims its files.
pub async fn snapshot(dirs: &[String]) -> HashMap<String, HashSet<String>> {
    let dirs = gitstatus::repo_roots(dirs);
    tokio::task::spawn_blocking(move || {
        dirs.into_iter()
            .filter_map(|d| gitstatus::dirty(Path::new(&d)).map(|v| (d, v.into_iter().collect())))
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// After a turn: what it touched in each repo joins the session's claims; claims no longer dirty (committed) go.
pub async fn record_claims(s: &AppState, session: &str, before: HashMap<String, HashSet<String>>, started: SystemTime) {
    let found = tokio::task::spawn_blocking(move || changes_since(before, started)).await.unwrap_or_default();
    let now = chrono::Utc::now().to_rfc3339();
    save_claims(&s.db.lock().unwrap(), session, found, &now);
}

/// Per repo of the snapshot: (repo, dirty now, touched by this turn).
fn changes_since(before: HashMap<String, HashSet<String>>, started: SystemTime) -> Vec<(String, Vec<String>, Vec<String>)> {
    before
        .into_iter()
        .filter_map(|(repo, was)| {
            let now = gitstatus::dirty(Path::new(&repo))?;
            let touched = gitstatus::touched(Path::new(&repo), &was, &now, started);
            Some((repo, now, touched))
        })
        .collect()
}

fn save_claims(c: &rusqlite::Connection, session: &str, found: Vec<(String, Vec<String>, Vec<String>)>, now: &str) {
    let session_project: Option<String> = c
        .query_row("SELECT project FROM sessions WHERE id = ?1", [session], |r| r.get(0))
        .ok()
        .flatten();
    let proj_allowed_links: Option<HashSet<String>> = session_project.as_ref().map(|p| {
        let items = db::project_items_of(c, p).unwrap_or_default();
        let mut names: HashSet<String> = items.into_iter().filter(|(k, _)| k == "link").map(|(_, r)| r.to_lowercase()).collect();
        names.insert(p.to_lowercase());
        names
    });
    let links = db::list_links(c).unwrap_or_default();

    for (repo, dirty, touched) in found {
        // If this session is assigned to a specific project, ensure this repo actually belongs to it
        if let Some(ref allowed) = proj_allowed_links {
            let link_name = links.iter().find(|l| {
                l["path"].as_str().is_some_and(|p| {
                    crate::infra::gitstatus::repo_root(Path::new(p))
                        .is_some_and(|r| r.display().to_string().eq_ignore_ascii_case(&repo))
                })
            }).and_then(|l| l["name"].as_str());
            match link_name {
                Some(ln) if !allowed.contains(&ln.to_lowercase()) => continue,
                None => continue,
                _ => {}
            }
        }

        let dirty: HashSet<String> = dirty.into_iter().collect();
        let mut keep: Vec<String> = db::claimed_paths(c, session, &repo).unwrap_or_default().into_iter().filter(|p| dirty.contains(p)).collect();

        // Files currently claimed by other live sessions in this repo
        let since = (chrono::Utc::now() - chrono::Duration::hours(CLAIM_TTL_HOURS)).to_rfc3339();
        let other_claims: HashSet<String> = db::claims_by_others(c, session, &repo, &since)
            .unwrap_or_default()
            .into_iter()
            .flat_map(|(_, _, _, paths)| paths)
            .collect();

        for t in touched {
            // Don't claim a path a running session holds; an idle session's claim moves to this one
            if !keep.contains(&t) && !other_claims.contains(&t) {
                keep.push(t);
            }
        }
        keep.truncate(200);
        let saved = db::drop_clean_claims(c, &repo, &dirty)
            .and_then(|_| db::set_claims(c, session, &repo, &keep, now))
            .and_then(|_| db::take_over_claims(c, session, &repo, &keep));
        if let Err(e) = saved {
            eprintln!("[relie] claims for {session}: {e}");
        }
    }
}

/// What other live sessions are editing in this session's repos, for its prompt.
pub fn claims_note(c: &rusqlite::Connection, session: &str, dirs: &[String]) -> String {
    let since = (chrono::Utc::now() - chrono::Duration::hours(CLAIM_TTL_HOURS)).to_rfc3339();
    let mut lines = Vec::new();
    for repo in &gitstatus::repo_roots(dirs) {
        for (_, title, goal, paths) in db::claims_by_others(c, session, repo, &since).unwrap_or_default() {
            let goal = goal.map(|g| format!(", goal \"{g}\"")).unwrap_or_default();
            let more = if paths.len() > 15 { format!(" (+{} more)", paths.len() - 15) } else { String::new() };
            let title: String = title.chars().take(80).collect();
            lines.push(format!("- {repo}: session \"{title}\"{goal} has uncommitted edits in {}{more}", paths[..paths.len().min(15)].join(", ")));
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "\n\nOther agents are working in the same repo right now:\n{}\nDon't edit, revert, stage or commit those files (commit only \
         your own paths, never `git add -A`). If your task needs one of them, say which and why and stop before touching it.",
        lines.join("\n")
    )
}

#[cfg(test)]
mod claim_tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap().status.success();
        assert!(ok, "git {args:?}");
    }

    /// The status rules: Rust sets working/waiting, the agent declares blocked/reopen/done, every change is an event,
    /// and steps without a goal land in the Loose group.
    #[test]
    fn turn_ends_move_the_goal_and_log_events() {
        let ws = std::env::temp_dir().join(format!("relie-lifecycle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let c = db::open(&ws).unwrap();
        let g = db::add_goal(&c, Some("relie"), "Login", "refresh keeps you in", "", "t0").unwrap();
        db::create_session(&c, "s", "t", "claude", Some("relie"), "t0").unwrap();
        db::set_lineage(&c, "s", Some(g), None, 0).unwrap();
        let status = |c: &rusqlite::Connection| db::get_goal(c, g).unwrap().unwrap().status;

        assert!(db::auto_status(&c, g, "working", Some("s"), "t1").unwrap());
        let end = TurnEnd { steps: vec!["[Next] Add the refresh test".into()], ..Default::default() };
        assert_eq!(save_steps(&c, "s", &end, &[], "t2").unwrap(), 1);
        db::settle_status(&c, g, Some("s"), "t2").unwrap();
        assert_eq!(status(&c), "waiting", "an open Decision");

        let end = TurnEnd { status: Some(GoalStatus::Blocked("needs the staging password".into())), ..Default::default() };
        save_steps(&c, "s", &end, &[], "t3").unwrap();
        assert_eq!(status(&c), "blocked");
        db::settle_status(&c, g, Some("s"), "t3").unwrap();
        assert_eq!(status(&c), "blocked", "only a session picking it up moves a blocked goal");

        let end = TurnEnd { status: Some(GoalStatus::Done("tests pass".into())), ..Default::default() };
        save_steps(&c, "s", &end, &[], "t4").unwrap();
        let kind: String = c.query_row("SELECT kind FROM proposals WHERE session_id = 's'", [], |r| r.get(0)).unwrap();
        assert_eq!(kind, "done", "done is only proposed");
        db::close_goal(&c, g, "done", "t5").unwrap();

        // a bug after done reopens the same goal, with its lesson
        let end = TurnEnd {
            status: Some(GoalStatus::Reopen("refresh logs you out".into())),
            lesson: Some("test refresh, not just login".into()),
            ..Default::default()
        };
        save_steps(&c, "s", &end, &[], "t6").unwrap();
        let goal = db::get_goal(&c, g).unwrap().unwrap();
        assert_eq!((goal.status.as_str(), goal.reopen_count), ("reopened", 1));
        let rule = turn_rule(&c, "s");
        assert!(rule.contains("postmortems/") && rule.contains("refresh logs you out"), "{rule}");
        let batch_rule = turn_rule_for_prompt(&c, "s", "do /batch-plan please");
        assert!(batch_rule.contains("at most 8 step(s)"), "{batch_rule}");
        assert_eq!(db::lessons(&c, Some("relie"), 5).unwrap(), vec!["lesson: test refresh, not just login".to_string()]);
        let kinds: Vec<String> = db::goal_events(&c, g, None, 50).unwrap().into_iter().rev().map(|e| e.kind).collect();
        assert_eq!(kinds, ["created", "status", "decision", "status", "status", "decision", "status", "reopen", "status", "lesson"]);

        // no goal: steps and parked ideas go to the project's Loose group, and approving one doesn't adopt the group
        db::create_session(&c, "free", "t", "claude", Some("relie"), "t7").unwrap();
        let end = TurnEnd { steps: vec!["[Next] Do x".into()], parked: vec!["Idea".into()], ..Default::default() };
        save_steps(&c, "free", &end, &[], "t7").unwrap();
        let loose = db::loose_group(&c, Some("relie"), "t7").unwrap();
        let (pid, pg): (i64, i64) = c.query_row("SELECT id, goal_id FROM proposals WHERE session_id = 'free'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(pg, loose);
        assert_eq!(db::list_parked(&c).unwrap()[0]["goal"], loose);
        assert_eq!(db::take_proposal(&c, pid).unwrap().unwrap().goal, None);
        assert!(!turn_rule(&c, "free").contains("GOAL"));

        // wave plan without a goal auto-promotes to a new Goal and attaches lineage + proposals
        db::create_session(&c, "wave", "Auth Refactor", "claude", Some("relie"), "t8").unwrap();
        db::set_lineage(&c, "wave", Some(loose), None, MAX_DEPTH_NO_GOAL - 1).unwrap();
        let end = TurnEnd {
            steps: vec![
                "[Wave 1] Split token store".into(),
                "[Wave 1] Add refresh endpoint".into(),
                "[Wave 2] Wire UI auth client".into(),
            ],
            parked: vec!["Consider SSO later".into()],
            ..Default::default()
        };
        assert_eq!(save_steps(&c, "wave", &end, &[], "t8").unwrap(), 3);
        let (promoted_id, _, promoted_depth) = db::session_lineage(&c, "wave").unwrap();
        let promoted_id = promoted_id.expect("wave session should be promoted to a goal");
        assert_ne!(promoted_id, loose);
        assert_eq!(promoted_depth, 0);
        let promoted = db::get_goal(&c, promoted_id).unwrap().unwrap();
        assert_eq!(promoted.kind, "goal");
        assert_eq!(promoted.title, "Auth Refactor");
        let wave_goals: Vec<i64> = c
            .prepare("SELECT goal_id FROM proposals WHERE session_id = 'wave'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(wave_goals, vec![promoted_id, promoted_id, promoted_id]);
        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }

    /// One turn editing a file in a repo leaves a claims row, also when the session was opened on a subfolder
    /// (the old snapshot keyed by the folder itself saw no repo there and recorded nothing).
    #[tokio::test]
    async fn a_turn_that_edits_a_file_leaves_a_claim() {
        let ws = std::env::temp_dir().join(format!("relie-claims-{}", std::process::id()));
        let repo = ws.join("repo");
        std::fs::create_dir_all(repo.join("ui")).unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("ui/old.ts"), "x").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
        let c = db::open(&ws).unwrap();
        db::create_session(&c, "s1", "Edit UI", "claude", None, "now").unwrap();

        let before = snapshot(&[repo.join("ui").display().to_string()]).await;
        let started = SystemTime::now() - std::time::Duration::from_secs(1);
        std::fs::write(repo.join("ui/old.ts"), "y").unwrap();
        std::fs::write(repo.join("ui/new.ts"), "z").unwrap();
        save_claims(&c, "s1", changes_since(before, started), "now");

        let root = repo.display().to_string();
        assert_eq!(db::claimed_paths(&c, "s1", &root).unwrap(), vec!["ui/new.ts", "ui/old.ts"]);

        // committed files stop being claimed
        git(&repo, &["add", "."]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "edit"]);
        let before = snapshot(&[root.clone()]).await;
        save_claims(&c, "s1", changes_since(before, SystemTime::now()), "later");
        assert!(db::claimed_paths(&c, "s1", &root).unwrap().is_empty());
        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn foreign_and_concurrent_claims_are_not_stolen() {
        let ws = std::env::temp_dir().join(format!("relie-claims-iso-{}", std::process::id()));
        let repo = ws.join("relie_repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("file.rs"), "initial").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

        let c = db::open(&ws).unwrap();
        let root = repo.display().to_string();
        db::add_link(&c, "relie", &root, "now").unwrap();

        // 1. Session s1 in project relie claims file.rs
        db::create_session(&c, "s1", "Relie session", "claude", Some("relie"), "now").unwrap();
        db::set_claims(&c, "s1", &root, &["file.rs".into()], "now").unwrap();

        // 2. Session s2 in project Notes also runs and sees file.rs dirty
        db::create_session(&c, "s2", "Notes session", "claude", Some("Notes"), "now").unwrap();
        std::fs::write(repo.join("file.rs"), "modified").unwrap();

        let found = vec![(root.clone(), vec!["file.rs".to_string()], vec!["file.rs".to_string()])];
        save_claims(&c, "s2", found, "now");

        // s2 must NOT have claimed file.rs (both because relie is not in Notes and s1 holds the active claim)
        assert!(db::claimed_paths(&c, "s2", &root).unwrap().is_empty(), "s2 must not steal claim on foreign/active file");

        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }
}
