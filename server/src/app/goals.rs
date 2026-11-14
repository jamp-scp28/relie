//! Goals: the scope a chain of approved next steps must serve. Scope is enforced here, in code, not left to the agent:
//! open proposals per goal are capped, a chain stops after `max_depth` approved steps and asks the user to review the
//! goal, `[Done]` closes it once the user confirms, and off-goal ideas are parked instead of becoming Decisions.
//! Also file claims: which uncommitted files each live session edited in a shared repo.
use super::{e500, emit, AppState, Error, Result};
use crate::domain::agents::{done_step, goal_rule, NEXT_STEPS_RULE};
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

/// GET /goals: goals with progress, and the parked ideas.
pub fn list(s: &AppState) -> Result<Value> {
    let c = s.db.lock().unwrap();
    Ok(json!({ "goals": db::list_goals(&c).map_err(e500)?, "parked": db::list_parked(&c).map_err(e500)? }))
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
    }
    drop(c);
    changed(s);
    Ok(json!({ "id": id }))
}

/// PATCH /goals/{id}: edit the text or cap, or close it (status done | dropped), which clears its open proposals.
pub fn update(s: &AppState, id: i64, r: &Value) -> Result<Value> {
    let now = chrono::Utc::now().to_rfc3339();
    let c = s.db.lock().unwrap();
    db::get_goal(&c, id).map_err(e500)?.ok_or_else(|| Error::NotFound("No such goal".into()))?;
    let str_of = |k: &str| r[k].as_str();
    db::update_goal(&c, id, str_of("title"), str_of("doneWhen"), str_of("nonGoals"), r["maxOpen"].as_i64().map(|n| n.clamp(1, 10)))
        .map_err(e500)?;
    match str_of("status") {
        Some(st @ ("done" | "dropped")) => {
            db::close_goal(&c, id, st, &now).map_err(e500)?;
        }
        Some("open") => {
            c.execute("UPDATE goals SET status = 'open', closed_at = NULL WHERE id = ?1", [id]).map_err(e500)?;
        }
        Some(other) => return Err(Error::Bad(format!("Unknown goal status \"{other}\""))),
        None => {}
    }
    drop(c);
    changed(s);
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
    if current.and_then(|g| db::get_goal(&c, g).ok().flatten()).is_none_or(|g| g.status != "open") {
        db::join_goal(&c, &session, id, false).map_err(e500)?;
    }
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

/// The end-of-turn rule for this session: its goal's block, or the generic next-steps rule (with the chain cap).
pub fn turn_rule(c: &rusqlite::Connection, session: &str) -> String {
    let (goal, _, depth) = db::session_lineage(c, session).unwrap_or((None, None, 0));
    if let Some(g) = goal.and_then(|g| db::get_goal(c, g).ok().flatten()).filter(|g| g.status == "open") {
        let room = g.max_open - db::open_proposals_for_goal(c, g.id, session).unwrap_or(0);
        return goal_rule(&g.title, &g.done_when, &g.non_goals, depth, g.max_depth, room);
    }
    let mut rule = NEXT_STEPS_RULE.to_string();
    if depth + 1 >= MAX_DEPTH_NO_GOAL {
        rule += "\nThis session is the last of a chain of approved steps: don't propose next steps this time (Relie asks the \
                 user whether to continue); just report where things stand.";
    }
    rule
}

/// After a finished turn: the steps become Decisions within the session's caps. `[Done]` turns into a "goal met?"
/// Decision, a chain at its depth limit into a "review the goal" one, and `parked` ideas go to the Ideas list.
/// Returns how many steps were saved.
pub fn save_steps(c: &rusqlite::Connection, session: &str, steps: &[String], parked: &[String], handoff: &[String], now: &str) -> rusqlite::Result<usize> {
    let (goal_id, _, depth) = db::session_lineage(c, session)?;
    let goal = goal_id.and_then(|g| db::get_goal(c, g).ok().flatten()).filter(|g| g.status == "open");
    let project = db::session_meta(c, session).ok().and_then(|m| m.project);
    for idea in parked {
        db::add_parked(c, project.as_deref(), goal.as_ref().map(|g| g.id), session, idea, now)?;
    }
    if let Some(g) = &goal {
        if let Some(evidence) = done_step(steps) {
            let ev = if evidence.is_empty() { "the agent says it's met".to_string() } else { evidence };
            db::put_special_proposal(c, session, Some(g.id), "done", &format!("[Done] Goal \"{}\": {ev}", g.title), now)?;
            return Ok(1);
        }
    }
    let steps: Vec<String> = steps.iter().filter(|s| !s.trim_start().to_lowercase().starts_with("[done]")).cloned().collect();
    let max_depth = goal.as_ref().map_or(MAX_DEPTH_NO_GOAL, |g| g.max_depth);
    if depth + 1 >= max_depth && (goal.is_some() || !steps.is_empty()) {
        let what = match &goal {
            Some(g) => format!("Goal \"{}\"", g.title),
            None => "This chain of approved steps".to_string(),
        };
        let first = steps.first().map(|s| format!(" The agent would go on with: {s}")).unwrap_or_default();
        let text = format!("[Review] {what} ran {} steps. Approve to continue it, dismiss to stop here, or close the goal.{first}", depth + 1);
        db::put_special_proposal(c, session, goal.as_ref().map(|g| g.id), "review", &text, now)?;
        return Ok(1);
    }
    let cap = goal.as_ref().map_or(MAX_OPEN_NO_GOAL, |g| g.max_open);
    Ok(db::replace_proposals_in_goal(c, session, &steps, handoff, goal.as_ref().map(|g| g.id), cap, now)?.len())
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
    for (repo, dirty, touched) in found {
        let dirty: HashSet<String> = dirty.into_iter().collect();
        let mut keep: Vec<String> = db::claimed_paths(c, session, &repo).unwrap_or_default().into_iter().filter(|p| dirty.contains(p)).collect();
        for t in touched {
            if !keep.contains(&t) {
                keep.push(t);
            }
        }
        keep.truncate(200);
        if let Err(e) = db::set_claims(c, session, &repo, &keep, now) {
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
}
