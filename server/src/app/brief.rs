//! The brief: how agents read Relie's state. Built from SQLite (goals, groups, goal_events, proposals, claims,
//! lessons, declined), never from .md handoff files. `key: value` lines, no JSON, about 40 lines by default.
//! Injected at session start and served at GET /brief (the brief.ps1 tool) for mid-turn reads.
use super::{e500, AppState, Result};
use crate::infra::db;
use rusqlite::{params, Connection};

/// What to put in a brief (GET /brief query).
#[derive(Debug, Default, Clone)]
pub struct Opts {
    pub project: Option<String>,
    /// Only this goal (and nothing project-wide but its lines).
    pub goal: Option<i64>,
    /// Sections to keep: goals, gates, events, claims, lessons, declined, recent, loose. None = the default set.
    pub only: Option<Vec<String>>,
    /// Events from the last N days (default 7).
    pub since_days: i64,
    /// Also closed goals from the last 30 days (what dedup needs).
    pub all: bool,
    /// Only the goal lines.
    pub tldr: bool,
}

impl Opts {
    pub fn for_project(project: Option<&str>) -> Self {
        Opts { project: project.map(String::from), since_days: 7, ..Default::default() }
    }
    fn wants(&self, section: &str) -> bool {
        match &self.only {
            Some(list) => list.iter().any(|s| s.eq_ignore_ascii_case(section)),
            // declined is a count by default; its list only on request
            None => !self.tldr || section == "goals",
        }
    }
}

/// GET /brief
pub fn get(s: &AppState, o: &Opts) -> Result<String> {
    build(&s.db.lock().unwrap(), o).map_err(e500)
}

fn day(at: &str) -> &str {
    at.get(..10).unwrap_or(at)
}

fn clip(s: &str, n: usize) -> String {
    let t: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > n {
        format!("{}…", t.chars().take(n).collect::<String>())
    } else {
        t
    }
}

/// `status from: open to: working` → `status open→working`.
fn event_line(kind: &str, data: &str) -> String {
    if kind == "status" {
        let from = data.split("from: ").nth(1).and_then(|r| r.split_whitespace().next()).unwrap_or("?");
        let to = data.split("to: ").nth(1).and_then(|r| r.split_whitespace().next()).unwrap_or("?");
        let why = data.split_once("reason: ").map(|(_, r)| format!(" ({})", clip(r, 60))).unwrap_or_default();
        return format!("status {from}→{to}{why}");
    }
    format!("{kind} {}", clip(data, 80))
}

struct Row {
    id: i64,
    kind: String,
    title: String,
    status: String,
    done_when: String,
    autopilot: bool,
    reopen_count: i64,
}

fn goals_of(c: &Connection, o: &Opts) -> rusqlite::Result<Vec<Row>> {
    let since = (chrono::Utc::now() - chrono::Duration::days(30)).to_rfc3339();
    let mut st = c.prepare(
        "SELECT id, kind, title, status, done_when, autopilot, reopen_count FROM goals
         WHERE (?1 IS NULL OR id = ?1)
           AND (?1 IS NOT NULL OR project IS ?2 OR project = ?2 COLLATE NOCASE)
           AND (status NOT IN ('done', 'dropped') OR (?3 AND closed_at >= ?4) OR id = ?1)
         ORDER BY status IN ('done', 'dropped'), kind = 'group', id DESC LIMIT 40",
    )?;
    let rows = st.query_map(params![o.goal, o.project, o.all, since], |r| {
        Ok(Row {
            id: r.get(0)?,
            kind: r.get(1)?,
            title: r.get(2)?,
            status: r.get(3)?,
            done_when: r.get(4)?,
            autopilot: r.get::<_, i64>(5)? != 0,
            reopen_count: r.get(6)?,
        })
    })?;
    rows.collect()
}

fn count(c: &Connection, sql: &str, id: i64) -> i64 {
    c.query_row(sql, [id], |r| r.get(0)).unwrap_or(0)
}

/// The brief as text. Empty when the project has nothing to tell.
pub fn build(c: &Connection, o: &Opts) -> rusqlite::Result<String> {
    let mut out: Vec<String> = Vec::new();
    let since = (chrono::Utc::now() - chrono::Duration::days(o.since_days.max(1))).to_rfc3339();
    let rows = goals_of(c, o)?;
    for g in &rows {
        if g.kind == "group" {
            if !o.wants("loose") && !o.wants("goals") {
                continue;
            }
            let steps = count(c, "SELECT COUNT(*) FROM proposals WHERE goal_id = ?1", g.id);
            let tasks = count(c, "SELECT COUNT(*) FROM tasks WHERE goal_id = ?1 AND done_at IS NULL AND archived = 0", g.id);
            let parked = count(c, "SELECT COUNT(*) FROM parked WHERE goal_id = ?1", g.id);
            if steps + tasks + parked == 0 {
                continue;
            }
            out.push(format!("group #{} {}: {steps} step(s), {tasks} task(s), {parked} parked", g.id, g.title));
            if o.tldr || !o.wants("loose") {
                continue;
            }
            let mut st = c.prepare(
                "SELECT title, due, due_time FROM tasks WHERE goal_id = ?1 AND done_at IS NULL AND archived = 0
                 ORDER BY due IS NULL, due, id LIMIT 5",
            )?;
            let tasks = st.query_map([g.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)))?;
            for t in tasks.flatten() {
                let due = t.1.map(|d| format!(" (due {d}{})", t.2.map(|h| format!(" {h}")).unwrap_or_default())).unwrap_or_default();
                out.push(format!("  task: {}{due}", clip(&t.0, 90)));
            }
            let mut st = c.prepare("SELECT text FROM proposals WHERE goal_id = ?1 ORDER BY id DESC LIMIT 3")?;
            for p in st.query_map([g.id], |r| r.get::<_, String>(0))?.flatten() {
                out.push(format!("  step: {}", clip(&p, 100)));
            }
            continue;
        }
        if !o.wants("goals") && o.goal.is_none() {
            continue;
        }
        let mut line = format!("goal #{} [{}] autopilot:{}  \"{}\"", g.id, g.status, if g.autopilot { "on" } else { "off" }, clip(&g.title, 80));
        if !g.done_when.is_empty() {
            line += &format!("  done_when: {}", clip(&g.done_when, 100));
        }
        if g.reopen_count > 0 {
            line += &format!("  reopened:{}", g.reopen_count);
        }
        out.push(line);
        if o.tldr {
            continue;
        }
        if o.wants("events") {
            let evs = db::goal_events(c, g.id, Some(&since), 3)?;
            if !evs.is_empty() {
                let list: Vec<String> = evs.iter().map(|e| format!("{} {}", day(&e.at), event_line(&e.kind, &e.data))).collect();
                out.push(format!("  last: {}", list.join(" · ")));
            }
        }
        if o.wants("gates") {
            let mut st = c.prepare("SELECT text FROM proposals WHERE goal_id = ?1 AND kind = 'gate' ORDER BY id")?;
            let gates: Vec<String> = st
                .query_map([g.id], |r| r.get::<_, String>(0))?
                .flatten()
                .map(|t| clip(t.trim_start_matches("[Gate]").trim(), 70))
                .collect();
            if !gates.is_empty() {
                out.push(format!("  gates: {}", gates.join(" · ")));
            }
            let decisions = count(c, "SELECT COUNT(*) FROM proposals WHERE goal_id = ?1 AND kind != 'gate'", g.id);
            if decisions > 0 {
                out.push(format!("  decisions: {decisions} open"));
            }
        }
        if o.wants("claims") {
            let mut st = c.prepare(
                "SELECT cl.path, cl.session_id FROM claims cl JOIN sessions s ON s.id = cl.session_id
                 WHERE s.goal_id = ?1 AND s.status != 'closed' ORDER BY cl.at DESC LIMIT 6",
            )?;
            let claims: Vec<String> = st
                .query_map([g.id], |r| Ok(format!("{} ({})", r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .flatten()
                .collect();
            if !claims.is_empty() {
                out.push(format!("  claims: {}", claims.join(", ")));
            }
        }
    }
    if let (Some(g), None) = (o.goal, &o.project) {
        // one goal asked by id: the header names its project
        let project: Option<String> = c.query_row("SELECT project FROM goals WHERE id = ?1", [g], |r| r.get(0)).unwrap_or(None);
        return Ok(finish(&Opts { project, ..o.clone() }, out));
    }
    if o.goal.is_some() || o.tldr {
        return Ok(finish(o, out));
    }
    if o.wants("recent") {
        // What chats without a goal did lately: the continuity the old next/*.md handoff used to carry.
        let mut st = c.prepare(
            "SELECT s.title, s.updated_at, s.status FROM sessions s
             WHERE (s.project IS ?1 OR s.project = ?1 COLLATE NOCASE) AND s.goal_id IS NULL AND s.updated_at >= ?2
             ORDER BY s.updated_at DESC LIMIT 5",
        )?;
        let recent: Vec<String> = st
            .query_map(params![o.project, since], |r| {
                Ok(format!("  {} [{}] {}", day(&r.get::<_, String>(1)?), r.get::<_, String>(2)?, clip(&r.get::<_, String>(0)?, 90)))
            })?
            .flatten()
            .collect();
        if !recent.is_empty() {
            out.push("recent chats (no goal):".into());
            out.extend(recent);
        }
    }
    if o.wants("lessons") {
        let lessons: Vec<String> = db::lessons(c, o.project.as_deref(), 5)?
            .into_iter()
            .map(|l| clip(l.trim_start_matches("lesson:").trim(), 100))
            .collect();
        if !lessons.is_empty() {
            out.push(format!("lessons: {}", lessons.join(" · ")));
        }
    }
    if let Some(p) = &o.project {
        let since30 = (chrono::Utc::now() - chrono::Duration::days(30)).to_rfc3339();
        let declined = db::declined_since(c, p, &since30)?;
        let listed = o.only.as_ref().is_some_and(|l| l.iter().any(|s| s.eq_ignore_ascii_case("declined")));
        if listed {
            out.push(format!("declined (30d): {}", declined.len()));
            out.extend(declined.iter().map(|d| format!("  - {}", clip(d, 120))));
        } else if !declined.is_empty() && o.wants("declined") {
            out.push(format!("declined (30d): {} — brief.ps1 --only declined lists them; don't re-propose them", declined.len()));
        }
    }
    Ok(finish(o, out))
}

fn finish(o: &Opts, lines: Vec<String>) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let head = format!("project: {}", o.project.as_deref().unwrap_or("(none)"));
    let mut all = vec![head];
    all.extend(lines);
    all.join("\n")
}

/// Parses GET /brief / brief.ps1 flags: project, goal, only (comma list), since (`7d` or a number), all, tldr.
pub fn opts_from(q: &std::collections::HashMap<String, String>) -> Opts {
    let flag = |k: &str| q.get(k).is_some_and(|v| v.is_empty() || v == "1" || v.eq_ignore_ascii_case("true"));
    Opts {
        project: q.get("project").map(|p| p.trim().to_string()).filter(|p| !p.is_empty()),
        goal: q.get("goal").and_then(|g| g.trim_start_matches('#').parse().ok()),
        only: q.get("only").map(|v| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()),
        since_days: q.get("since").and_then(|v| v.trim_end_matches('d').parse().ok()).unwrap_or(7),
        all: flag("all"),
        tldr: flag("tldr"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brief_shows_goals_events_gates_groups_and_lessons_in_few_lines() {
        let ws = std::env::temp_dir().join(format!("relie-brief-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let c = db::open(&ws).unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        let g = db::add_goal(&c, Some("relie"), "Goal lifecycle", "goal_events live", "", &now).unwrap();
        db::create_session(&c, "s", "Build it", "claude", Some("relie"), &now).unwrap();
        db::set_lineage(&c, "s", Some(g), None, 0).unwrap();
        db::auto_status(&c, g, "working", Some("s"), &now).unwrap();
        c.execute("INSERT INTO proposals (session_id, text, created_at, goal_id, kind) VALUES ('s', '[Gate] Push relie: 2 commit(s) ahead of origin/main.', ?1, ?2, 'gate')", rusqlite::params![now, g]).unwrap();
        db::add_task(&c, "Big Data · Tarea 4", Some("2026-11-20"), Some("23:55"), 1, Some("relie"), &now).unwrap();
        db::add_event(&c, g, "lesson", None, "lesson: zd tickets need the customer", &now).unwrap();
        db::add_declined(&c, "relie", "Add telemetry", &now).unwrap();
        db::create_session(&c, "loose", "Fix the PDF extractor", "claude", Some("relie"), &now).unwrap();

        let text = build(&c, &Opts::for_project(Some("relie"))).unwrap();
        assert!(text.starts_with("project: relie\n"), "{text}");
        assert!(text.contains(&format!("goal #{g} [working] autopilot:off  \"Goal lifecycle\"  done_when: goal_events live")), "{text}");
        assert!(text.contains("status open→working"), "{text}");
        assert!(text.contains("gates: Push relie: 2 commit(s)"), "{text}");
        assert!(text.contains("group #") && text.contains("Loose: 0 step(s), 1 task(s)"), "{text}");
        assert!(text.contains("task: Big Data · Tarea 4 (due 2026-11-20 23:55)"), "{text}");
        assert!(text.contains("Fix the PDF extractor") && !text.contains("Build it"), "chats with a goal show under it: {text}");
        assert!(text.contains("lessons: zd tickets need the customer"), "{text}");
        assert!(text.contains("declined (30d): 1") && !text.contains("Add telemetry"), "{text}");
        assert!(text.lines().count() <= 40);

        let tldr = build(&c, &Opts { tldr: true, ..Opts::for_project(Some("relie")) }).unwrap();
        assert_eq!(tldr.lines().count(), 3, "{tldr}");
        let only = build(&c, &Opts { only: Some(vec!["declined".into()]), ..Opts::for_project(Some("relie")) }).unwrap();
        assert!(only.contains("- Add telemetry") && !only.contains("goal #"), "{only}");
        // closed goals only with --all
        db::close_goal(&c, g, "done", &now).unwrap();
        assert!(!build(&c, &Opts::for_project(Some("relie"))).unwrap().contains("goal #"));
        assert!(build(&c, &Opts { all: true, ..Opts::for_project(Some("relie")) }).unwrap().contains(&format!("goal #{g} [done]")));
        assert!(build(&c, &Opts::for_project(Some("nothing-here"))).unwrap().is_empty());
        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }
}
