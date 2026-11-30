//! Gates: the git moments that always need the user's tap, detected in code at the end of a goal's turn (never left
//! to the agent, never run on autopilot). They join the goal's steps as kind 'gate' proposals, so the goal still
//! shows as one Decision:
//! - commit: files this goal's sessions edited are still uncommitted in a repo;
//! - push: the branch is ahead of its upstream after this goal committed;
//! - promote: `maps/<link>/repo.toml` says `prod = true` and files pushed since the last promote match `api_paths`.
//!
//! The same pass logs `commit` / `push` events (HEAD and the ahead count before vs after the turn) and settles the
//! goal's status (waiting while a Decision is open).
use super::{emit, AppState};
use crate::infra::{db, gitstatus};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A repo's state before a turn: (HEAD, the upstream's commit).
pub type Heads = HashMap<String, (Option<String>, Option<String>)>;

/// `maps/<link>/repo.toml`. No file means not prod, so no promote gate.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct RepoConfig {
    pub prod: bool,
    pub api_paths: Vec<String>,
    /// Free text shown on the Decision; `tag <pattern>` also says how a release is marked (e.g. `tag v*`).
    pub promote: String,
    pub review: ReviewConfig,
}

/// Optional `[review]` section in `maps/<link>/repo.toml`.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ReviewConfig {
    pub critical_paths: Vec<String>,
    pub verify_cmd: Option<String>,
    pub impact_analysis: bool,
    pub security_scan: bool,
    pub opengrep: bool,
    pub auto_review: Option<String>,
    pub default_profile: Option<String>,
    pub reviewer_engine: Option<String>,
    pub reviewer_model: Option<String>,
    pub max_fix_rounds: Option<u32>,
}

/// Parses `maps/<link>/repo.toml`: top-level (`prod`, `api_paths`, `promote`) and optional `[review]` section.
pub fn parse_repo_toml(text: &str) -> RepoConfig {
    let mut cfg = RepoConfig::default();
    let mut section = String::new();
    let mut lines = text.lines();
    while let Some(raw) = lines.next() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim();
        let mut value = value.trim().to_string();
        if (key == "api_paths" || key == "critical_paths") && value.starts_with('[') {
            while !value.contains(']') {
                match lines.next() {
                    Some(more) => {
                        value.push(' ');
                        value.push_str(strip_comment(more).trim());
                    }
                    None => break,
                }
            }
        }
        match section.as_str() {
            "" => match key {
                "prod" => cfg.prod = value.trim() == "true",
                "api_paths" => cfg.api_paths = quoted(&value),
                "promote" => cfg.promote = first_quoted(&value).unwrap_or_default(),
                _ => {}
            },
            "review" => match key {
                "critical_paths" => cfg.review.critical_paths = quoted(&value),
                "verify_cmd" => cfg.review.verify_cmd = first_quoted(&value),
                "impact_analysis" => cfg.review.impact_analysis = value.trim() == "true",
                "security_scan" => cfg.review.security_scan = value.trim() == "true",
                "opengrep" => cfg.review.opengrep = value.trim() == "true",
                "auto_review" => cfg.review.auto_review = first_quoted(&value),
                "default_profile" => cfg.review.default_profile = first_quoted(&value),
                "reviewer_engine" => cfg.review.reviewer_engine = first_quoted(&value),
                "reviewer_model" => cfg.review.reviewer_model = first_quoted(&value),
                "max_fix_rounds" => cfg.review.max_fix_rounds = value.trim().parse::<u32>().ok(),
                _ => {}
            },
            _ => {}
        }
    }
    cfg
}

/// Strips a `#` comment outside double-quoted strings.
fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (i, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return &line[..i],
            _ => {}
        }
    }
    line
}

/// The "..." strings in a value.
fn quoted(v: &str) -> Vec<String> {
    v.split('"').skip(1).step_by(2).map(String::from).collect()
}

fn first_quoted(v: &str) -> Option<String> {
    quoted(v).into_iter().next().filter(|s| !s.is_empty())
}

fn repo_config(ws: &Path, link: Option<&str>) -> RepoConfig {
    link.and_then(|l| std::fs::read_to_string(ws.join("maps").join(l).join("repo.toml")).ok())
        .map(|t| parse_repo_toml(&t))
        .unwrap_or_default()
}

/// Loads `maps/<repo_name>/repo.toml` for `repo_root` under `ws`, returning defaults if missing.
pub fn load_repo_config(ws: &Path, repo_root: &str) -> RepoConfig {
    let name = Path::new(repo_root).file_name().and_then(|n| n.to_str());
    repo_config(ws, name)
}

/// HEAD and the upstream's commit of each repo among `dirs`, before a turn.
pub async fn heads(dirs: &[String]) -> Heads {
    let roots = gitstatus::repo_roots(dirs);
    tokio::task::spawn_blocking(move || {
        roots
            .into_iter()
            .map(|r| {
                let p = Path::new(&r);
                let v = (gitstatus::head(p), gitstatus::upstream(p));
                (r, v)
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// What the db knows about one repo of the goal, gathered before the git calls.
struct RepoAsk {
    root: String,
    name: String,
    claims: Vec<String>,
    config: RepoConfig,
    /// `tag <pattern>` → the pattern; else the time of the last promote (or the goal's start).
    tag: Option<String>,
    since: String,
}

/// What git says about it after the turn.
struct RepoNow {
    ask: RepoAsk,
    head: Option<String>,
    upstream: Option<String>,
    ahead: Option<(i64, String)>,
    dirty: Vec<String>,
    api_files: Vec<String>,
}

/// After a turn in a goal: commit/push events, gates, and the goal's settled status.
pub async fn after_turn(s: &AppState, session: &str, before: Heads) {
    let now = chrono::Utc::now().to_rfc3339();
    let asks = {
        let c = s.db.lock();
        if db::is_batch_worker(&c, session) || db::find_review_by_session(&c, session).ok().flatten().is_some() {
            return;
        }
        match gather(&c, &s.ws, session) {
            Some(a) => a,
            None => return,
        }
    };
    let (goal, asks) = asks;
    let found: Vec<RepoNow> = tokio::task::spawn_blocking(move || asks.into_iter().map(look).collect()).await.unwrap_or_default();
    let c = s.db.lock();
    if let Err(e) = record(&c, session, goal, &before, &found, &now) {
        eprintln!("[relie] gates for {session}: {e}");
    }
    drop(c);
    emit(s, json!({ "type": "goals" }));
    emit(s, json!({ "type": "proposals" }));
}

/// The session's open goal and, per repo among its folders, what the gate checks need from the db.
fn gather(c: &Connection, ws: &Path, session: &str) -> Option<(i64, Vec<RepoAsk>)> {
    let (goal_id, _, _) = db::session_lineage(c, session).ok()?;
    let goal = db::get_goal(c, goal_id?).ok().flatten().filter(|g| g.is_open())?;
    let dirs = db::session_meta(c, session).ok()?.dirs;
    let links: Vec<(String, PathBuf)> = db::list_links(c)
        .unwrap_or_default()
        .iter()
        .filter_map(|l| Some((l["name"].as_str()?.to_string(), PathBuf::from(l["path"].as_str()?))))
        .collect();
    let created: String = c.query_row("SELECT created_at FROM goals WHERE id = ?1", [goal.id], |r| r.get(0)).ok()?;
    let proj_links: Option<std::collections::HashSet<String>> = goal.project.as_ref().map(|p| {
        let items = db::project_items_of(c, p).unwrap_or_default();
        let mut names: std::collections::HashSet<String> = items.into_iter().filter(|(k, _)| k == "link").map(|(_, r)| r.to_lowercase()).collect();
        names.insert(p.to_lowercase());
        names
    });
    let mut asks = Vec::new();
    for root in gitstatus::repo_roots(&dirs) {
        let link = links.iter().find(|(_, p)| gitstatus::repo_root(p).is_some_and(|r| r.display().to_string() == root)).map(|(n, _)| n.clone());
        if let (Some(ref allowed), Some(ref link_name)) = (&proj_links, &link) {
            if !allowed.contains(&link_name.to_lowercase()) {
                // Known linked repo that does NOT belong to this goal's project
                continue;
            }
        }
        let name = link.clone().unwrap_or_else(|| Path::new(&root).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| root.clone()));
        let config = repo_config(ws, link.as_deref());
        let tag = config.promote.strip_prefix("tag ").map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
        let since = last_event_at(c, goal.id, "promote", &name).unwrap_or_else(|| created.clone());
        asks.push(RepoAsk { claims: goal_claims(c, goal.id, &root), root, name, config, tag, since });
    }
    Some((goal.id, asks))
}

fn look(ask: RepoAsk) -> RepoNow {
    let p = Path::new(&ask.root);
    let head = gitstatus::head(p);
    let upstream = gitstatus::upstream(p);
    let ahead = gitstatus::ahead(p);
    let dirty = gitstatus::dirty(p).unwrap_or_default();
    let api_files = if ask.config.prod && ahead.is_some() {
        let base = ask.tag.as_deref().and_then(|t| gitstatus::last_tag(p, t));
        gitstatus::pushed_files(p, base.as_deref(), &ask.since)
            .into_iter()
            .filter(|f| ask.config.api_paths.iter().any(|g| gitstatus::glob_match(g, f)))
            .collect()
    } else {
        Vec::new()
    };
    RepoNow { ask, head, upstream, ahead, dirty, api_files }
}

/// Files the goal's sessions claimed (edited, uncommitted) in a repo.
fn goal_claims(c: &Connection, goal: i64, repo: &str) -> Vec<String> {
    let mut st = match c.prepare(
        "SELECT DISTINCT cl.path FROM claims cl JOIN sessions s ON s.id = cl.session_id WHERE s.goal_id = ?1 AND cl.repo = ?2 ORDER BY cl.path",
    ) {
        Ok(st) => st,
        Err(_) => return Vec::new(),
    };
    st.query_map(params![goal, repo], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
}

/// When the goal last logged a `kind` event for repo `name`.
fn last_event_at(c: &Connection, goal: i64, kind: &str, name: &str) -> Option<String> {
    c.query_row(
        "SELECT at FROM goal_events WHERE goal_id = ?1 AND kind = ?2 AND data LIKE ?3 ORDER BY id DESC LIMIT 1",
        params![goal, kind, format!("repo: {name}%")],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn list_some(files: &[String]) -> String {
    let more = if files.len() > 5 { format!(" (+{} more)", files.len() - 5) } else { String::new() };
    format!("{}{more}", files[..files.len().min(5)].join(", "))
}

/// The gate Decisions for one repo, from git's answers. (kind word, proposal text)
fn gates_for(r: &RepoNow, committed_since_push: bool, pushed_since_promote: bool) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let name = &r.ask.name;
    let mine: Vec<String> = r.ask.claims.iter().filter(|p| r.dirty.contains(p)).cloned().collect();
    if !mine.is_empty() {
        out.push((
            "commit",
            format!(
                "[Gate] Commit the {} file(s) this goal changed in {name}: {}. Stage only those paths (never `git add -A`) and follow the repo's commit rules.",
                mine.len(),
                list_some(&mine)
            ),
        ));
    }
    if let Some((n, up)) = &r.ahead {
        if *n > 0 && committed_since_push {
            out.push(("push", format!("[Gate] Push {name}: {n} commit(s) ahead of {up}.")));
        }
    }
    if !r.api_files.is_empty() && pushed_since_promote {
        let how = if r.ask.config.promote.is_empty() { "release".to_string() } else { r.ask.config.promote.clone() };
        out.push(("promote", format!("[Gate] Promote {name} ({how}): API files pushed since the last release: {}.", list_some(&r.api_files))));
    }
    out
}

/// Logs commit/push events, replaces the goal's gate Decisions and settles its status.
fn record(c: &Connection, session: &str, goal: i64, before: &Heads, found: &[RepoNow], now: &str) -> rusqlite::Result<()> {
    for r in found {
        let (head0, up0) = before.get(&r.ask.root).cloned().unwrap_or((None, None));
        let name = &r.ask.name;
        if let (Some(h), true) = (&r.head, r.head != head0) {
            let n = head0.as_deref().map_or(1, |h0| gitstatus::count_between(Path::new(&r.ask.root), h0, h).max(1));
            db::add_event(c, goal, "commit", Some(session), &format!("repo: {name} sha: {} commits: {n}", &h[..h.len().min(7)]), now)?;
        }
        // The upstream moved during the turn: it pushed (pulls don't move @{u}; a fetch would, rarely mid-turn).
        if let (Some(u0), Some(u1)) = (&up0, &r.upstream) {
            if u0 != u1 {
                let n = gitstatus::count_between(Path::new(&r.ask.root), u0, u1).max(1);
                let to = r.ahead.as_ref().map(|a| a.1.as_str()).unwrap_or("upstream");
                db::add_event(c, goal, "push", Some(session), &format!("repo: {name} to: {to} commits: {n}"), now)?;
            }
        }
    }
    c.execute("DELETE FROM proposals WHERE goal_id = ?1 AND kind = 'gate'", [goal])?;
    let mut kinds = Vec::new();
    for r in found {
        let name = &r.ask.name;
        let last_push = last_event_at(c, goal, "push", name);
        let last_commit = last_event_at(c, goal, "commit", name);
        let last_promote = last_event_at(c, goal, "promote", name);
        let committed_since_push = last_commit.as_deref() > last_push.as_deref();
        let pushed_since_promote = last_push.is_some() && last_push.as_deref() > last_promote.as_deref();
        for (kind, text) in gates_for(r, committed_since_push, pushed_since_promote) {
            c.execute(
                "INSERT INTO proposals (session_id, text, created_at, goal_id, kind) VALUES (?1, ?2, ?3, ?4, 'gate')",
                params![session, text, now, goal],
            )?;
            kinds.push(format!("{kind} {name}"));
        }
    }
    if !kinds.is_empty() {
        db::add_event(c, goal, "decision", Some(session), &format!("gates: {}", kinds.join(", ")), now)?;
    }
    db::settle_status(c, goal, Some(session), now)
}

// ---------------------------------------------------------------------------------------------------------------
// Inline gate diff & commit: the Decision card shows what a commit gate would commit and commits it on the user's
// tap, without hiring an agent. Wired to `/api/gates/{id}/diff` and `/api/gates/{id}/commit`.

/// Diffs bigger than this are cut (the card shows a "truncated" note; the full diff is one `git diff` away).
const DIFF_CAP: usize = 256 * 1024;

/// The repo name a commit gate's text names: "[Gate] Commit the N file(s) this goal changed in {name}: a, b. …".
fn commit_gate_repo(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("[Gate] Commit ")?;
    let (_, after) = rest.split_once(" changed in ")?;
    after.split_once(": ").map(|(name, _)| name.trim()).filter(|n| !n.is_empty())
}

/// The gate proposal `id` → its goal, session and repo (db only; the git half is `target_files`).
fn commit_target_ask(c: &Connection, ws: &Path, id: i64) -> Result<(i64, String, RepoAsk), String> {
    let row: Option<(String, String, Option<i64>, Option<String>)> = c
        .query_row("SELECT session_id, text, goal_id, kind FROM proposals WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()
        .map_err(|e| e.to_string())?;
    let (session, text, goal, kind) = row.ok_or_else(|| format!("no proposal {id}"))?;
    if kind.as_deref() != Some("gate") {
        return Err(format!("proposal {id} is not a gate"));
    }
    let goal = goal.ok_or_else(|| format!("gate {id} has no goal"))?;
    let name = commit_gate_repo(&text).ok_or_else(|| format!("gate {id} is not a commit gate"))?;
    let (g, asks) = gather(c, ws, &session).ok_or_else(|| format!("gate {id}: its goal is closed or its session is gone"))?;
    if g != goal {
        return Err(format!("gate {id}: its session now works on goal {g}, not {goal}"));
    }
    let ask = asks.into_iter().find(|a| a.name == name).ok_or_else(|| format!("gate {id}: repo {name} is no longer among the session's folders"))?;
    Ok((goal, session, ask))
}

/// The goal's claimed files that git still reports dirty in that repo.
fn target_files(ask: &RepoAsk) -> Result<Vec<String>, String> {
    let dirty = gitstatus::dirty(Path::new(&ask.root)).ok_or_else(|| format!("git status failed in {}", ask.root))?;
    Ok(ask.claims.iter().filter(|p| dirty.contains(p)).cloned().collect())
}

/// `git -C repo args…` → (success, stdout, stderr). No console window on Windows.
fn git_raw(repo: &Path, args: &[&str]) -> Result<(bool, String, String), String> {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(repo).args(["-c", "core.quotepath=off"]).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::infra::os::NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| format!("git: {e}"))?;
    Ok((out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).trim().to_string()))
}

/// `git -C repo args…` → (success, stdout on success / the error text on failure).
fn run_git(repo: &Path, args: &[&str]) -> Result<(bool, String), String> {
    let (ok, out, err) = git_raw(repo, args)?;
    Ok(if ok || err.is_empty() { (ok, out) } else { (false, err) })
}

/// The unified diff of `files` against HEAD (staged + unstaged), new untracked files shown as added.
/// (text, truncated)
fn diff_of(root: &Path, files: &[String]) -> Result<(String, bool), String> {
    let mut text = String::new();
    if !files.is_empty() {
        let has_head = gitstatus::head(root).is_some();
        let mut args: Vec<&str> = vec!["diff", "--no-color", "--no-ext-diff"];
        // Before the first commit there's no HEAD: the index is all there is to compare with.
        args.push(if has_head { "HEAD" } else { "--cached" });
        args.push("--");
        args.extend(files.iter().map(String::as_str));
        let (ok, out) = run_git(root, &args)?;
        if !ok {
            return Err(format!("git diff: {out}"));
        }
        text.push_str(&out);
        let mut ls: Vec<&str> = vec!["ls-files", "--others", "--exclude-standard", "--"];
        ls.extend(files.iter().map(String::as_str));
        let (_, untracked) = run_git(root, &ls)?;
        for f in untracked.lines().map(str::trim).filter(|f| !f.is_empty()) {
            if text.len() > DIFF_CAP {
                break;
            }
            // --no-index exits 1 when the files differ, which they always do here: take stdout either way.
            let (_, out, _) = git_raw(root, &["diff", "--no-color", "--no-index", "--", "/dev/null", f])?;
            if out.starts_with("diff ") {
                text.push_str(&out);
            }
        }
    }
    if text.len() > DIFF_CAP {
        let mut cut = DIFF_CAP;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        return Ok((text, true));
    }
    Ok((text, false))
}

/// What a commit gate would commit, read fresh from git: `{ id, goal, repo, root, files, diff, truncated }`.
/// Err when the proposal isn't an open commit gate or its repo can't be found.
pub async fn diff_for_proposal(s: &AppState, id: i64) -> Result<serde_json::Value, String> {
    let (goal, _, ask) = {
        let c = s.db.lock();
        commit_target_ask(&c, &s.ws, id)?
    };
    tokio::task::spawn_blocking(move || {
        let files = target_files(&ask)?;
        let (diff, truncated) = diff_of(Path::new(&ask.root), &files)?;
        Ok(json!({ "id": id, "goal": goal, "repo": ask.name, "root": ask.root, "files": files, "diff": diff, "truncated": truncated }))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The default message when the user commits a gate without writing one.
fn default_message(title: &str, files: &[String]) -> String {
    crate::domain::commit_msg::for_commit(title, files, None)
}

/// Stages exactly `files` (never `-A` on the whole tree) and commits only them; other staged paths stay staged.
/// Returns the new HEAD.
fn commit_files(root: &Path, files: &[String], message: &str) -> Result<String, String> {
    let mut add: Vec<&str> = vec!["add", "--"];
    add.extend(files.iter().map(String::as_str));
    let (ok, out) = run_git(root, &add)?;
    if !ok {
        return Err(format!("git add: {out}"));
    }
    // `commit -- <paths>` is `--only`: just these paths go in, whatever else the index holds.
    let mut commit: Vec<&str> = vec!["commit", "-q", "-m", message, "--"];
    commit.extend(files.iter().map(String::as_str));
    let (ok, out) = run_git(root, &commit)?;
    if !ok {
        return Err(format!("git commit: {out}"));
    }
    gitstatus::head(root).ok_or_else(|| "commit made but HEAD unreadable".to_string())
}

/// Commits a commit gate's files on the user's tap, then re-runs the gate pass for the goal: the commit event is
/// logged, the gate goes away (or shrinks to what's still dirty), a push gate appears if the branch is now ahead,
/// and the goal's status settles. `message` empty → a default from the goal's title.
/// Returns `{ id, goal, repo, sha, files, message }`.
pub async fn commit_gate_proposal(s: &AppState, id: i64, message: Option<String>) -> Result<serde_json::Value, String> {
    let (goal, session, ask, title) = {
        let c = s.db.lock();
        let (goal, session, ask) = commit_target_ask(&c, &s.ws, id)?;
        let title = db::get_goal(&c, goal).ok().flatten().map(|g| g.title).unwrap_or_default();
        (goal, session, ask, title)
    };
    let root = ask.root.clone();
    let name = ask.name.clone();
    let message = message.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
    let (files, before, sha, message) = tokio::task::spawn_blocking(move || {
        let files = target_files(&ask)?;
        if files.is_empty() {
            return Err(format!("nothing left to commit in {}: the goal's files are clean", ask.name));
        }
        let p = Path::new(&ask.root);
        let before: Heads = [(ask.root.clone(), (gitstatus::head(p), gitstatus::upstream(p)))].into();
        let message = message.unwrap_or_else(|| default_message(&title, &files));
        let sha = commit_files(p, &files, &message)?;
        Ok::<_, String>((files, before, sha, message))
    })
    .await
    .map_err(|e| e.to_string())??;

    // The same pass a turn's end runs, so events, gates and status stay in one place.
    let asks = {
        let c = s.db.lock();
        gather(&c, &s.ws, &session).map(|(_, a)| a).unwrap_or_default()
    };
    let found: Vec<RepoNow> = tokio::task::spawn_blocking(move || asks.into_iter().map(look).collect()).await.unwrap_or_default();
    {
        let c = s.db.lock();
        let now = chrono::Utc::now().to_rfc3339();
        if let Err(e) = record(&c, &session, goal, &before, &found, &now) {
            eprintln!("[relie] gate {id} commit in {root}: {e}");
        }
    }
    emit(s, json!({ "type": "goals" }));
    emit(s, json!({ "type": "proposals" }));
    Ok(json!({ "id": id, "goal": goal, "repo": name, "root": root, "sha": sha, "files": files, "message": message }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_toml_parses_the_three_keys() {
        let cfg = parse_repo_toml("prod = true # live\napi_paths = [\n  \"server/src/app/**\",\n  \"server/src/main.rs\"\n]\npromote = \"tag v*\"\n");
        assert_eq!(
            cfg,
            RepoConfig {
                prod: true,
                api_paths: vec!["server/src/app/**".into(), "server/src/main.rs".into()],
                promote: "tag v*".into(),
                review: ReviewConfig::default(),
            }
        );
        assert_eq!(parse_repo_toml(""), RepoConfig::default());
        assert!(!parse_repo_toml("prod = false").prod);
    }

    #[test]
    fn repo_toml_parses_review_section_and_ignores_unknown_sections() {
        let toml = r#"
prod = true
promote = "tag v*"

[other]
verify_cmd = "should-ignore"
prod = false

[review]
critical_paths = [
  "server/src/infra/db/**", # "commented-out"
  "server/src/app/gates.rs",
  "**/auth/**",
]
verify_cmd = "cargo test -q -p relie-server" # run tests
impact_analysis = true # auto-run `codemap::impact`
security_scan = true # auto-run embedded security scanner
opengrep = true # also run `opengrep` if installed
auto_review = "critical" # "off" | "critical" | "always"
default_profile = "two-stage"
reviewer_engine = "claude"
reviewer_model = "opus"
max_fix_rounds = 2 # max rounds

[trailing]
max_fix_rounds = 99
"#;
        let cfg = parse_repo_toml(toml);
        assert!(cfg.prod);
        assert_eq!(cfg.promote, "tag v*");
        assert_eq!(
            cfg.review,
            ReviewConfig {
                critical_paths: vec![
                    "server/src/infra/db/**".into(),
                    "server/src/app/gates.rs".into(),
                    "**/auth/**".into(),
                ],
                verify_cmd: Some("cargo test -q -p relie-server".into()),
                impact_analysis: true,
                security_scan: true,
                opengrep: true,
                auto_review: Some("critical".into()),
                default_profile: Some("two-stage".into()),
                reviewer_engine: Some("claude".into()),
                reviewer_model: Some("opus".into()),
                max_fix_rounds: Some(2),
            }
        );
    }

    #[test]
    fn repo_toml_review_section_handles_partial_and_empty_values() {
        let toml = r#"
[review]
impact_analysis = false
security_scan = false
opengrep = false
verify_cmd = ""
max_fix_rounds = not_a_number
"#;
        let cfg = parse_repo_toml(toml);
        assert_eq!(cfg.review, ReviewConfig::default());
    }

    #[test]
    fn load_repo_config_reads_from_maps_by_repo_name_and_defaults_when_missing() {
        let ws = std::env::temp_dir().join(format!("relie-repo-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        let map_dir = ws.join("maps").join("demo");
        std::fs::create_dir_all(&map_dir).unwrap();
        std::fs::write(
            map_dir.join("repo.toml"),
            "prod = true\n[review]\nverify_cmd = \"cargo test -q\"\nmax_fix_rounds = 3\n",
        )
        .unwrap();

        let loaded = load_repo_config(&ws, "C:/repos/demo");
        assert!(loaded.prod);
        assert_eq!(loaded.review.verify_cmd.as_deref(), Some("cargo test -q"));
        assert_eq!(loaded.review.max_fix_rounds, Some(3));

        assert_eq!(load_repo_config(&ws, "C:/repos/missing"), RepoConfig::default());
        assert_eq!(load_repo_config(&ws, ""), RepoConfig::default());

        let _ = std::fs::remove_dir_all(&ws);
    }

    fn now_of(ask: RepoAsk) -> RepoNow {
        RepoNow { ask, head: None, upstream: None, ahead: None, dirty: Vec::new(), api_files: Vec::new() }
    }

    #[test]
    fn gates_need_the_goals_own_dirty_files_commits_and_api_pushes() {
        let ask = RepoAsk {
            root: "C:/r".into(),
            name: "relie".into(),
            claims: vec!["a.rs".into(), "b.rs".into()],
            config: RepoConfig { prod: true, api_paths: vec!["server/**".into()], promote: "tag v*".into(), ..Default::default() },
            tag: Some("v*".into()),
            since: String::new(),
        };
        let mut r = now_of(ask);
        assert!(gates_for(&r, false, false).is_empty(), "clean repo, nothing pushed: no gate");
        r.dirty = vec!["b.rs".into(), "other.rs".into()];
        r.ahead = Some((2, "origin/main".into()));
        r.api_files = vec!["server/src/main.rs".into()];
        let g = gates_for(&r, true, true);
        let kinds: Vec<&str> = g.iter().map(|x| x.0).collect();
        assert_eq!(kinds, vec!["commit", "push", "promote"]);
        assert!(g[0].1.contains("1 file(s)") && g[0].1.contains("b.rs") && !g[0].1.contains("other.rs"));
        assert!(g[2].1.contains("tag v*"));
        // ahead because of someone else's commits: no push gate for this goal
        assert_eq!(gates_for(&r, false, false).len(), 1);
    }

    /// A goal's turn that commits logs a commit event, raises a push gate (the branch is ahead) and leaves the goal
    /// waiting on that Decision.
    #[test]
    fn a_commit_in_a_goal_logs_an_event_and_raises_the_push_gate() {
        let ws = std::env::temp_dir().join(format!("relie-gates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        let (origin, repo) = (ws.join("origin.git"), ws.join("repo"));
        std::fs::create_dir_all(&ws).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let ok = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap().status.success();
            assert!(ok, "git {args:?}");
        };
        git(&ws, &["init", "-q", "--bare", "origin.git"]);
        git(&ws, &["clone", "-q", &origin.display().to_string(), "repo"]);
        std::fs::write(repo.join("a.rs"), "x").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
        git(&repo, &["push", "-q", "-u", "origin", "HEAD"]);

        let c = db::open(&ws).unwrap();
        let g = db::add_goal(&c, Some("relie"), "Ship it", "", "", "2026-01-01T00:00:00Z").unwrap();
        db::create_session(&c, "s", "t", "claude", Some("relie"), "now").unwrap();
        db::set_lineage(&c, "s", Some(g), None, 0).unwrap();
        let root = repo.display().to_string();
        db::set_dirs(&c, "s", &[root.clone()]).unwrap();
        let p = Path::new(&root);
        let before: Heads = [(root.clone(), (gitstatus::head(p), gitstatus::upstream(p)))].into();

        std::fs::write(repo.join("a.rs"), "y").unwrap();
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qam", "edit"]);
        let (goal, asks) = gather(&c, &ws, "s").unwrap();
        let found: Vec<RepoNow> = asks.into_iter().map(look).collect();
        record(&c, "s", goal, &before, &found, "2026-01-02T00:00:00Z").unwrap();

        let kinds: Vec<String> = db::goal_events(&c, g, None, 10).unwrap().into_iter().map(|e| e.kind).collect();
        assert!(kinds.contains(&"commit".to_string()), "{kinds:?}");
        let gate: String = c.query_row("SELECT text FROM proposals WHERE goal_id = ?1 AND kind = 'gate'", [g], |r| r.get(0)).unwrap();
        assert!(gate.starts_with("[Gate] Push") && gate.contains("1 commit"), "{gate}");
        assert_eq!(db::get_goal(&c, g).unwrap().unwrap().status, "waiting");

        // after the push: a push event, no gate, the goal settles back to open
        let before: Heads = [(root.clone(), (gitstatus::head(p), gitstatus::upstream(p)))].into();
        git(&repo, &["push", "-q"]);
        let (goal, asks) = gather(&c, &ws, "s").unwrap();
        let found: Vec<RepoNow> = asks.into_iter().map(look).collect();
        record(&c, "s", goal, &before, &found, "2026-01-03T00:00:00Z").unwrap();
        assert_eq!(db::goal_events(&c, g, None, 1).unwrap()[0].kind, "status");
        assert!(db::goal_events(&c, g, None, 10).unwrap().iter().any(|e| e.kind == "push"));
        let gates: i64 = c.query_row("SELECT COUNT(*) FROM proposals WHERE kind = 'gate'", [], |r| r.get(0)).unwrap();
        assert_eq!(gates, 0);
        assert_eq!(db::get_goal(&c, g).unwrap().unwrap().status, "open");
        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn commit_gate_text_names_its_repo() {
        let t = "[Gate] Commit the 2 file(s) this goal changed in relie: a.rs, b.rs. Stage only those paths (never `git add -A`) and follow the repo's commit rules.";
        assert_eq!(commit_gate_repo(t), Some("relie"));
        assert_eq!(commit_gate_repo("[Gate] Push relie: 1 commit(s) ahead of origin/main."), None);
        assert_eq!(commit_gate_repo("[Next] Commit the thing changed in x: y"), None);
    }

    /// The commit gate's diff shows only the goal's files (tracked edits and new files), and committing it commits
    /// just those, logs the commit and swaps the commit gate for a push gate.
    #[test]
    fn a_commit_gate_diffs_and_commits_only_the_goals_files() {
        let ws = std::env::temp_dir().join(format!("relie-gate-commit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        let (origin, repo) = (ws.join("origin.git"), ws.join("repo"));
        std::fs::create_dir_all(&ws).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let ok = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap().status.success();
            assert!(ok, "git {args:?}");
        };
        git(&ws, &["init", "-q", "--bare", "origin.git"]);
        git(&ws, &["clone", "-q", &origin.display().to_string(), "repo"]);
        git(&repo, &["config", "user.name", "t"]);
        git(&repo, &["config", "user.email", "t@t"]);
        std::fs::write(repo.join("a.rs"), "old\n").unwrap();
        std::fs::write(repo.join("other.rs"), "x\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "init"]);
        git(&repo, &["push", "-q", "-u", "origin", "HEAD"]);

        let c = db::open(&ws).unwrap();
        let g = db::add_goal(&c, Some("relie"), "Ship the gate card", "", "", "2026-01-01T00:00:00Z").unwrap();
        db::create_session(&c, "s", "t", "claude", Some("relie"), "now").unwrap();
        db::set_lineage(&c, "s", Some(g), None, 0).unwrap();
        let root = repo.display().to_string();
        db::set_dirs(&c, "s", &[root.clone()]).unwrap();
        // The goal edited a.rs and created new.rs; someone else left other.rs dirty.
        std::fs::write(repo.join("a.rs"), "new\n").unwrap();
        std::fs::write(repo.join("new.rs"), "fresh\n").unwrap();
        std::fs::write(repo.join("other.rs"), "theirs\n").unwrap();
        for f in ["a.rs", "new.rs"] {
            c.execute("INSERT INTO claims (repo, path, session_id, at) VALUES (?1, ?2, 's', 'now')", params![root, f]).unwrap();
        }
        let p = Path::new(&root);
        let before: Heads = [(root.clone(), (gitstatus::head(p), gitstatus::upstream(p)))].into();
        let (goal, asks) = gather(&c, &ws, "s").unwrap();
        let found: Vec<RepoNow> = asks.into_iter().map(look).collect();
        record(&c, "s", goal, &before, &found, "2026-01-02T00:00:00Z").unwrap();
        let id: i64 = c.query_row("SELECT id FROM proposals WHERE goal_id = ?1 AND kind = 'gate'", [g], |r| r.get(0)).unwrap();

        // diff
        let (_, _, ask) = commit_target_ask(&c, &ws, id).unwrap();
        let files = target_files(&ask).unwrap();
        assert_eq!(files, vec!["a.rs".to_string(), "new.rs".to_string()]);
        let (diff, truncated) = diff_of(p, &files).unwrap();
        assert!(!truncated);
        assert!(diff.contains("-old") && diff.contains("+new"), "{diff}");
        assert!(diff.contains("+fresh") && diff.contains("new.rs"), "untracked file shown as added: {diff}");
        assert!(!diff.contains("theirs"), "{diff}");

        // commit
        let before: Heads = [(root.clone(), (gitstatus::head(p), gitstatus::upstream(p)))].into();
        let sha = commit_files(p, &files, &default_message("Ship the gate card", &files)).unwrap();
        assert_eq!(gitstatus::head(p).as_deref(), Some(sha.as_str()));
        let dirty = gitstatus::dirty(p).unwrap();
        assert_eq!(dirty, vec!["other.rs".to_string()], "only the goal's files were committed");
        let (_, asks) = gather(&c, &ws, "s").unwrap();
        let found: Vec<RepoNow> = asks.into_iter().map(look).collect();
        record(&c, "s", g, &before, &found, "2026-01-03T00:00:00Z").unwrap();
        let gates: Vec<String> =
            c.prepare("SELECT text FROM proposals WHERE kind = 'gate'").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        assert_eq!(gates.len(), 1, "{gates:?}");
        assert!(gates[0].starts_with("[Gate] Push"), "{gates:?}");
        assert!(db::goal_events(&c, g, None, 10).unwrap().iter().any(|e| e.kind == "commit"));
        assert!(commit_target_ask(&c, &ws, id).is_err(), "the commit gate is gone");
        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn foreign_repos_not_belonging_to_goal_project_raise_no_gates() {
        let ws = std::env::temp_dir().join(format!("relie-foreign-gates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        let repo = ws.join("relie_repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let ok = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap().status.success();
            assert!(ok, "git {args:?}");
        };
        git(&repo, &["init", "-q"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "--allow-empty", "-qm", "init"]);

        let c = db::open(&ws).unwrap();
        let root = repo.display().to_string();
        db::add_link(&c, "relie", &root, "now").unwrap();

        // Goal and session belong to project Notes (not relie)
        let g = db::add_goal(&c, Some("Notes"), "Notes organization task", "", "", "2026-01-01T00:00:00Z").unwrap();
        db::create_session(&c, "s_notes", "notes session", "claude", Some("Notes"), "now").unwrap();
        db::set_lineage(&c, "s_notes", Some(g), None, 0).unwrap();
        // Even if s_notes somehow had relie_repo in dirs:
        db::set_dirs(&c, "s_notes", &[root.clone()]).unwrap();

        let (goal_id, asks) = gather(&c, &ws, "s_notes").unwrap();
        assert_eq!(goal_id, g);
        // relie does not belong to project Notes, so asks must be empty!
        assert!(asks.is_empty(), "foreign repo 'relie' must not be gate-checked for project 'Notes'");

        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }
}
