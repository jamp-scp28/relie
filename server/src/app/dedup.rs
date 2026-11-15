//! Dedup: is a new prompt a goal we already have? An FTS5 trigram match of the prompt against goal titles and
//! done_when in the same project (open, plus done in the last 30 days) keeps the top 3. Only when one scores above
//! the threshold does the cheap model (claude -p, haiku) pick `continue #N`, `reopen #N` or `new`; no match means
//! `new` without a model call.
use crate::infra::{cli, db};
use rusqlite::{params, Connection};
use std::time::Duration;

/// A candidate scores the share of its title's words found in the prompt.
pub const THRESHOLD: f64 = 0.5;

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub id: i64,
    pub title: String,
    pub done_when: String,
    pub status: String,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pick {
    Continue(i64),
    Reopen(i64),
    New,
}

/// Words of 3+ characters (trigrams need 3), lowercased, minus filler.
fn words(s: &str) -> Vec<String> {
    const STOP: [&str; 24] = [
        "the", "and", "for", "with", "that", "this", "from", "into", "you", "are", "our", "lets", "let's", "can", "should",
        "los", "las", "del", "con", "por", "para", "una", "que", "est",
    ];
    let mut out: Vec<String> = Vec::new();
    for w in s.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase) {
        if w.chars().count() >= 3 && !STOP.contains(&w.as_str()) && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// Share of the goal title's words that appear in the prompt (substring, so plurals and stems still count).
fn score(title: &str, prompt: &str) -> f64 {
    let t = words(title);
    if t.is_empty() {
        return 0.0;
    }
    let p = prompt.to_lowercase();
    t.iter().filter(|w| p.contains(w.as_str())).count() as f64 / t.len() as f64
}

/// The top 3 goals of `project` the prompt resembles, best first.
pub fn candidates(c: &Connection, project: Option<&str>, prompt: &str) -> rusqlite::Result<Vec<Candidate>> {
    let since = (chrono::Utc::now() - chrono::Duration::days(30)).to_rfc3339();
    c.execute("DELETE FROM goals_fts", [])?;
    c.execute(
        "INSERT INTO goals_fts (rowid, title, done_when) SELECT id, title, done_when FROM goals
         WHERE kind = 'goal' AND (project IS ?1 OR project = ?1 COLLATE NOCASE)
           AND (status NOT IN ('done', 'dropped') OR (status = 'done' AND closed_at >= ?2))",
        params![project, since],
    )?;
    let terms: Vec<String> = words(prompt).into_iter().take(16).map(|w| format!("\"{}\"", w.replace('"', ""))).collect();
    if terms.is_empty() {
        return Ok(Vec::new());
    }
    let mut st = c.prepare(
        "SELECT g.id, g.title, g.done_when, g.status FROM goals_fts f JOIN goals g ON g.id = f.rowid
         WHERE goals_fts MATCH ?1 ORDER BY bm25(goals_fts) LIMIT 10",
    )?;
    let rows = st.query_map([terms.join(" OR ")], |r| {
        Ok(Candidate { id: r.get(0)?, title: r.get(1)?, done_when: r.get(2)?, status: r.get(3)?, score: 0.0 })
    })?;
    let mut out: Vec<Candidate> = rows
        .flatten()
        .map(|mut k| {
            k.score = score(&k.title, prompt).max(score(&k.done_when, prompt) * 0.8);
            k
        })
        .collect();
    out.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    out.truncate(3);
    Ok(out)
}

/// The cheap model's answer, read leniently: "continue 12", "reopen #12", "new".
pub fn parse_pick(answer: &str, cands: &[Candidate]) -> Option<Pick> {
    let a = answer.to_lowercase();
    let line = a.lines().map(str::trim).find(|l| l.starts_with("continue") || l.starts_with("reopen") || l.starts_with("new"))?;
    if line.starts_with("new") {
        return Some(Pick::New);
    }
    let n: i64 = line.split(|c: char| !c.is_ascii_digit()).find(|t| !t.is_empty())?.parse().ok()?;
    let k = cands.iter().find(|k| k.id == n)?;
    // The goal's state decides: a done goal can only come back, an open one only goes on.
    Some(if db::is_closed(&k.status) { Pick::Reopen(n) } else { Pick::Continue(n) })
}

/// Without the model: only a near-certain match on an open goal continues it; reopening needs the model's (or the
/// user's) judgment.
pub fn fallback(cands: &[Candidate]) -> Pick {
    match cands.first() {
        Some(k) if k.score >= 0.8 && !db::is_closed(&k.status) => Pick::Continue(k.id),
        _ => Pick::New,
    }
}

fn question(prompt: &str, cands: &[Candidate]) -> String {
    let list: Vec<String> = cands
        .iter()
        .map(|k| {
            let dw = if k.done_when.is_empty() { String::new() } else { format!(" (done when: {})", k.done_when) };
            format!("#{} [{}] {}{dw}", k.id, k.status, k.title)
        })
        .collect();
    let p: String = prompt.chars().take(1500).collect();
    format!(
        "A user gave an AI agent this task:\n---\n{p}\n---\nExisting goals in the same project:\n{}\n\nIs the task the same \
         work as one of them? Answer with exactly one line: `continue <id>` (same work, goal still open), `reopen <id>` (a \
         bug or redo of a goal marked done) or `new` (different work). No other text.",
        list.join("\n")
    )
}

/// What to do with a new prompt in `project`: candidates first, the model only when one passes the threshold.
pub async fn pick(db_lock: &std::sync::Mutex<Connection>, project: Option<&str>, prompt: &str) -> (Pick, Vec<Candidate>) {
    let cands: Vec<Candidate> = {
        let c = db_lock.lock().unwrap();
        candidates(&c, project, prompt).unwrap_or_default().into_iter().filter(|k| k.score >= THRESHOLD).collect()
    };
    if cands.is_empty() {
        return (Pick::New, cands);
    }
    let run = tokio::process::Command::new(cli::claude_bin())
        .args(["-p", "--model", "haiku", &question(prompt, &cands)])
        .envs(cli::NO_SELF_UPDATE)
        .creation_flags(crate::infra::os::NO_WINDOW)
        .kill_on_drop(true)
        .output();
    let answer = match tokio::time::timeout(Duration::from_secs(30), run).await {
        Ok(Ok(out)) if out.status.success() => String::from_utf8_lossy(&out.stdout).to_string(),
        _ => String::new(),
    };
    let p = parse_pick(&answer, &cands).unwrap_or_else(|| fallback(&cands));
    (p, cands)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similar_goals_rank_above_the_threshold_and_others_dont() {
        let ws = std::env::temp_dir().join(format!("relie-dedup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let c = db::open(&ws).unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        let a = db::add_goal(&c, Some("relie"), "Goal lifecycle events", "goal_events live", "", &now).unwrap();
        db::add_goal(&c, Some("relie"), "Telegram voice notes", "", "", &now).unwrap();
        db::add_goal(&c, Some("other"), "Goal lifecycle events", "", "", &now).unwrap();
        let old = db::add_goal(&c, Some("relie"), "PDF extractor", "", "", &now).unwrap();
        db::close_goal(&c, old, "done", &now).unwrap();
        db::loose_group(&c, Some("relie"), &now).unwrap();

        let k = candidates(&c, Some("relie"), "keep working on the goal lifecycle: write the events table").unwrap();
        assert_eq!(k[0].id, a, "{k:?}");
        assert!(k[0].score >= THRESHOLD);
        assert!(k.iter().all(|x| x.title != "Telegram voice notes" || x.score < THRESHOLD));
        // a closed goal from the last 30 days is still a candidate (for reopen); groups never are
        let k = candidates(&c, Some("relie"), "the pdf extractor is broken again").unwrap();
        assert_eq!((k[0].id, k[0].status.as_str()), (old, "done"));
        assert_eq!(parse_pick("reopen #9999", &k), None, "only listed ids");
        assert_eq!(parse_pick(&format!("reopen {old}"), &k), Some(Pick::Reopen(old)));
        assert_eq!(parse_pick(&format!("continue {old}"), &k), Some(Pick::Reopen(old)), "a done goal can't be continued");
        assert_eq!(parse_pick("New", &k), Some(Pick::New));
        assert_eq!(fallback(&k), Pick::New, "no reopen without the model");
        assert!(candidates(&c, Some("relie"), "Loose").unwrap().is_empty());
        assert!(candidates(&c, Some("relie"), "hi").unwrap().is_empty());
        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }
}
