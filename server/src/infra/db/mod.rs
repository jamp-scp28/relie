//! SQLite (workspace/relie.db): the schema and one file of queries per area. Everything is re-exported, so
//! callers write `db::add_task(..)`.
mod batches;
mod cards;
mod clock;
mod documents;
mod goals;
mod jobs;
mod limits;
mod links;
mod memories;
mod notes;
mod proposals;
mod recall;
mod reviews;
mod routines;
mod sessions;
mod shortcuts;
mod tasks;
mod titles;

pub use batches::*;
pub use cards::*;
pub use clock::*;
pub use documents::*;
pub use goals::*;
pub use jobs::*;
pub use limits::*;
pub use links::*;
pub use memories::*;
pub use notes::*;
pub use proposals::*;
pub use recall::*;
pub use reviews::*;
pub use routines::*;
pub use sessions::*;
pub use shortcuts::*;
pub use tasks::*;
pub use titles::*;

use rusqlite::Connection;
use std::path::Path;

pub fn open(ws: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open(ws.join("relie.db"))?;
    c.execute_batch(
        "PRAGMA journal_mode = WAL;
         -- documents is a derived index rebuilt from library/ on start, so dropping it is the schema migration.
         DROP TABLE IF EXISTS documents;
         CREATE TABLE documents (
           path TEXT PRIMARY KEY, name TEXT NOT NULL, category TEXT NOT NULL,
           size INTEGER NOT NULL, modified TEXT NOT NULL, pages INTEGER, summary TEXT);
         CREATE VIRTUAL TABLE IF NOT EXISTS documents_fts USING fts5(path UNINDEXED, name, category, body);
         -- A session is one agent conversation (cli_id = claude session / agy conversation id, for resuming).
         CREATE TABLE IF NOT EXISTS sessions (
           id TEXT PRIMARY KEY, title TEXT NOT NULL, engine TEXT NOT NULL, status TEXT NOT NULL,
           cli_id TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL, project TEXT);
         CREATE INDEX IF NOT EXISTS sessions_updated_at ON sessions(updated_at);
         CREATE TABLE IF NOT EXISTS turns (
           id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL REFERENCES sessions(id),
           role TEXT NOT NULL, text TEXT NOT NULL, created_at TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS turns_session ON turns(session_id, id);
         -- Priorities board. priority: 1 high, 2 medium, 3 low. due: YYYY-MM-DD. session_id: agent handling it.
         -- Next steps an agent proposed at the end of a turn, until the user approves (a new session) or dismisses them.
         CREATE TABLE IF NOT EXISTS proposals (
           id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL, text TEXT NOT NULL, created_at TEXT NOT NULL);
         -- Next steps the user dismissed, per project: agents are told not to propose them again (for 30 days).
         CREATE TABLE IF NOT EXISTS declined (
           id INTEGER PRIMARY KEY AUTOINCREMENT, project TEXT NOT NULL, text TEXT NOT NULL, created_at TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS tasks (
           id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, due TEXT,
           priority INTEGER NOT NULL DEFAULT 2, done_at TEXT, session_id TEXT, created_at TEXT NOT NULL);
         -- Launchpad: one-click shortcuts. kind 'url' (opened by the server) or 'prompt' (hires an agent).
         -- value may hold {blanks} the user fills in before running.
         CREATE TABLE IF NOT EXISTS shortcuts (
           id INTEGER PRIMARY KEY AUTOINCREMENT, label TEXT NOT NULL, kind TEXT NOT NULL, value TEXT NOT NULL,
           created_at TEXT NOT NULL);
         -- Notes: the floating notepad. Plain text; the first line reads as its title.
         CREATE TABLE IF NOT EXISTS notes (
           id INTEGER PRIMARY KEY AUTOINCREMENT, text TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
         -- Outside folders (repos...) agents can be given access to by mentioning @name.
         CREATE TABLE IF NOT EXISTS links (name TEXT PRIMARY KEY, path TEXT NOT NULL, created_at TEXT NOT NULL);
         -- What's filed under a project besides its agents: kind 'link' (ref = link name), 'library' (ref = a
         -- file or folder path inside library/), or 'project' (ref = linked/referenced project name).
         CREATE TABLE IF NOT EXISTS project_items (
           kind TEXT NOT NULL, ref TEXT NOT NULL, project TEXT NOT NULL, PRIMARY KEY (kind, ref, project));
         -- Work clock (clock.rs): alternating 'work' / 'pause' blocks while clocked in; the open one has ended_at NULL.
         -- Times are unix seconds. base_min = the shift's work length (carried to each new block; planned_min grows on +10).
         -- outcome: done | skipped | missed | out. prompted_at: when the pause prompt went out for a work block.
         CREATE TABLE IF NOT EXISTS work_blocks (
           id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, note TEXT NOT NULL DEFAULT '',
           planned_min INTEGER NOT NULL, base_min INTEGER NOT NULL, started_at INTEGER NOT NULL,
           prompted_at INTEGER, ended_at INTEGER, outcome TEXT);
         CREATE INDEX IF NOT EXISTS work_blocks_started ON work_blocks(started_at);
         -- Study cards (learn.rs). cards is rebuilt from library/Learn/<Subject>/cards/*.md; id = '<Subject>/<card id>'.
         -- card_state (a row = the card was introduced) and reviews persist across rebuilds. Times are unix seconds.
         CREATE TABLE IF NOT EXISTS cards (
           id TEXT PRIMARY KEY, subject TEXT NOT NULL, file TEXT NOT NULL, ord INTEGER NOT NULL,
           kind TEXT NOT NULL, q TEXT NOT NULL, a TEXT NOT NULL, note TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS card_state (
           id TEXT PRIMARY KEY, due INTEGER NOT NULL, interval_days REAL NOT NULL, ease REAL NOT NULL,
           reps INTEGER NOT NULL, lapses INTEGER NOT NULL, introduced INTEGER NOT NULL, last_review INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS reviews (
           id INTEGER PRIMARY KEY AUTOINCREMENT, card_id TEXT NOT NULL, at INTEGER NOT NULL, grade INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS reviews_card ON reviews(card_id, at);
         -- No process survives a restart, so nothing can still be running.
         CREATE TABLE IF NOT EXISTS projects (name TEXT PRIMARY KEY COLLATE NOCASE, category TEXT NOT NULL DEFAULT '', archived INTEGER NOT NULL DEFAULT 0, updated_at TEXT NOT NULL DEFAULT '');
         -- Background jobs (app/jobs.rs): kind 'tool' runs a plugin tool with args, kind 'agent' hires an agent with a
         -- prompt, every `every_min` minutes. out_dir: where a tool job writes (inside library/), filed under project.
         -- approved: jobs an agent created wait for the user's OK before they ever run. next_run_at: unix seconds.
         CREATE TABLE IF NOT EXISTS jobs (
           id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE COLLATE NOCASE, project TEXT,
           kind TEXT NOT NULL, tool TEXT, args TEXT NOT NULL DEFAULT '[]', prompt TEXT, every_min INTEGER NOT NULL,
           out_dir TEXT, enabled INTEGER NOT NULL DEFAULT 1, approved INTEGER NOT NULL DEFAULT 0,
           created_by TEXT NOT NULL DEFAULT 'user', last_run_at TEXT, next_run_at INTEGER, last_status TEXT,
           last_output TEXT, last_session TEXT, created_at TEXT NOT NULL);
         -- Goals: the scope approved next steps must serve. Rust caps open proposals (max_open) and chain depth (max_depth).
         CREATE TABLE IF NOT EXISTS goals (
           id INTEGER PRIMARY KEY AUTOINCREMENT, project TEXT, title TEXT NOT NULL, done_when TEXT NOT NULL DEFAULT '',
           non_goals TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT 'open', max_open INTEGER NOT NULL DEFAULT 3,
           max_depth INTEGER NOT NULL DEFAULT 4, created_at TEXT NOT NULL, closed_at TEXT);
         -- Ideas an agent had off its goal (<parked>): kept for the user to look at, never turned into Decisions.
         CREATE TABLE IF NOT EXISTS parked (
           id INTEGER PRIMARY KEY AUTOINCREMENT, project TEXT, goal_id INTEGER, session_id TEXT NOT NULL,
           text TEXT NOT NULL, created_at TEXT NOT NULL);
         -- Uncommitted files a session edited in a repo (git status after its turns), shown to other sessions on that repo.
         CREATE TABLE IF NOT EXISTS claims (
           session_id TEXT NOT NULL, repo TEXT NOT NULL, path TEXT NOT NULL, at TEXT NOT NULL,
           PRIMARY KEY (session_id, repo, path));
         -- The goal log: every status change, decision, commit, reopen, lesson... One short `key: value` line in data.
         -- kind: created|status|decision|commit|push|promote|reopen|note|lesson|moved.
         CREATE TABLE IF NOT EXISTS goal_events (
           id INTEGER PRIMARY KEY AUTOINCREMENT, goal_id INTEGER NOT NULL, at TEXT NOT NULL, kind TEXT NOT NULL,
           session_id TEXT, data TEXT NOT NULL DEFAULT '');
         CREATE INDEX IF NOT EXISTS goal_events_goal ON goal_events(goal_id, id);
         -- Plan quotas per engine (app::limits): claude from rate-limit events, agy from `/usage`. Times are unix seconds.
         CREATE TABLE IF NOT EXISTS usage_limits (
           engine TEXT NOT NULL, pool TEXT NOT NULL, win TEXT NOT NULL, remaining REAL, status TEXT NOT NULL,
           resets_at INTEGER, models TEXT NOT NULL DEFAULT '[]', updated_at INTEGER NOT NULL,
           PRIMARY KEY (engine, pool, win));
         -- Dedup index of goal titles + done_when (trigram, so partial words and accents still match). Rebuilt on use.
         CREATE VIRTUAL TABLE IF NOT EXISTS goals_fts USING fts5(title, done_when, tokenize = 'trigram');
         -- Voice routines (saved deterministic tool macros) and walkthrough fading-guidance levels.
         CREATE TABLE IF NOT EXISTS voice_routines (
           name TEXT PRIMARY KEY COLLATE NOCASE, steps_json TEXT NOT NULL, created_at TEXT NOT NULL,
           last_run_at TEXT, run_count INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS guide_progress (
           step_key TEXT PRIMARY KEY, level INTEGER NOT NULL DEFAULT 0, updated_at TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS batches (
           id INTEGER PRIMARY KEY AUTOINCREMENT, goal_id INTEGER, source_session_id TEXT NOT NULL,
           title TEXT NOT NULL, project TEXT, repo_root TEXT NOT NULL DEFAULT '',
           base_branch TEXT NOT NULL DEFAULT '', integration_branch TEXT NOT NULL DEFAULT '',
           integration_worktree TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT 'running',
           max_concurrency INTEGER NOT NULL DEFAULT 3, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS batch_tasks (
           id INTEGER PRIMARY KEY AUTOINCREMENT, batch_id INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
           ord INTEGER NOT NULL DEFAULT 0, wave INTEGER NOT NULL DEFAULT 1, title TEXT NOT NULL,
           prompt TEXT NOT NULL, extra_context TEXT NOT NULL DEFAULT '', engine TEXT, model TEXT,
           status TEXT NOT NULL DEFAULT 'queued', session_id TEXT, worktree_path TEXT NOT NULL DEFAULT '',
           branch_name TEXT NOT NULL DEFAULT '', error TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS batch_tasks_batch ON batch_tasks(batch_id, wave, ord);
         CREATE INDEX IF NOT EXISTS batch_tasks_session ON batch_tasks(session_id);
         CREATE TABLE IF NOT EXISTS batch_reviews (
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           batch_id INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
           round INTEGER NOT NULL DEFAULT 1,
           profile TEXT NOT NULL DEFAULT 'two-stage',
           session_id TEXT,
           status TEXT NOT NULL DEFAULT 'running',
           verdict TEXT,
           summary TEXT NOT NULL DEFAULT '',
           result_json TEXT,
           created_at TEXT NOT NULL,
           updated_at TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS batch_reviews_batch ON batch_reviews(batch_id, round, id);
         CREATE INDEX IF NOT EXISTS batch_reviews_session ON batch_reviews(session_id);
         UPDATE jobs SET last_status = 'interrupted' WHERE last_status = 'running';
         UPDATE sessions SET status = 'idle' WHERE status = 'running';
         UPDATE batch_tasks SET status = 'failed', error = 'Interrupted by server restart' WHERE status IN ('running', 'merging');
         UPDATE batches SET status = 'failed' WHERE status = 'running';
         UPDATE batch_reviews SET status = 'failed' WHERE status = 'running';",
    )?;
    // Columns that arrived after their table did.
    add_column(&c, "sessions", "dirs", "TEXT NOT NULL DEFAULT '[]'")?; // linked folder paths (JSON)
    add_column(&c, "sessions", "mcp", "TEXT NOT NULL DEFAULT '[]'")?; // MCP servers given via @mention (JSON)
    add_column(&c, "sessions", "project", "TEXT")?; // project tag (e.g. Frontend)
    add_column(&c, "sessions", "permission_mode", "TEXT")?; // permission mode: acceptEdits | bypassPermissions
    add_column(&c, "sessions", "goal_id", "INTEGER")?; // the goal it works toward (goals.id)
    add_column(&c, "sessions", "parent_id", "TEXT")?; // the session whose approved next step started it
    add_column(&c, "sessions", "depth", "INTEGER NOT NULL DEFAULT 0")?; // approved steps in its chain
    add_column(&c, "sessions", "model", "TEXT")?; // model override for this session (NULL = the engine's default in settings)
    add_column(&c, "proposals", "goal_id", "INTEGER")?;
    add_column(&c, "proposals", "kind", "TEXT NOT NULL DEFAULT 'step'")?; // step | done (goal met?) | review (depth cap)
    // Deduplicate identical gate proposals (e.g. repeated batch finalizations across fix waves), keeping the latest.
    c.execute(
        "DELETE FROM proposals
         WHERE kind = 'gate'
           AND id NOT IN (
             SELECT MAX(id) FROM proposals WHERE kind = 'gate' GROUP BY COALESCE(goal_id, -1), text
           )",
        [],
    )?;
    add_column(&c, "tasks", "due_time", "TEXT")?; // HH:MM; with `due` it's when the reminder fires

    add_column(&c, "tasks", "reminded_at", "TEXT")?; // set once the reminder went out
    add_column(&c, "tasks", "source", "TEXT")?;
    add_column(&c, "tasks", "project", "TEXT")?; // project cubicle (e.g. Frontend)
    add_column(&c, "tasks", "archived", "INTEGER NOT NULL DEFAULT 0")?; // whether task is archived alongside project
    add_column(&c, "projects", "tools", "TEXT NOT NULL DEFAULT '[]'")?; // services (MCP / plugin mentions) its tasks get without an @mention // where an imported task came from (e.g. a course activity URL); re-imports update it
    add_column(&c, "projects", "deleted", "INTEGER NOT NULL DEFAULT 0")?; // soft-delete: hides project while keeping files/history for relinking
    add_column(&c, "goals", "kind", "TEXT NOT NULL DEFAULT 'goal'")?; // goal | group (a bucket for loose things)
    add_column(&c, "goals", "autopilot", "INTEGER NOT NULL DEFAULT 0")?;
    add_column(&c, "goals", "reopen_count", "INTEGER NOT NULL DEFAULT 0")?; // times it came back after done
    add_column(&c, "tasks", "goal_id", "INTEGER")?; // its goal or group (Loose when it has none)
    add_column(&c, "batches", "expected_result", "TEXT")?;
    add_column(&c, "batches", "preflight_json", "TEXT")?;
    add_column(&c, "batches", "risk_tier", "TEXT")?;
    add_column(&c, "batch_tasks", "owned_files", "TEXT NOT NULL DEFAULT '[]'")?;
    add_column(&c, "batch_tasks", "expected_outcome", "TEXT NOT NULL DEFAULT ''")?;
    migrate(&c, ws)?;

    // Migrate project_items to 3-column primary key (kind, ref, project) if it was created with (kind, ref)
    let pk_count: i64 = c.query_row("SELECT count(*) FROM pragma_table_info('project_items') WHERE pk > 0", [], |r| r.get(0)).unwrap_or(0);
    if pk_count == 2 {
        c.execute_batch(
            "CREATE TABLE project_items_new (kind TEXT NOT NULL, ref TEXT NOT NULL, project TEXT NOT NULL, PRIMARY KEY (kind, ref, project));
             INSERT OR IGNORE INTO project_items_new SELECT kind, ref, project FROM project_items;
             DROP TABLE project_items;
             ALTER TABLE project_items_new RENAME TO project_items;"
        )?;
    }
    memories::ensure_memories_table(&c)?;
    recall::ensure_recall_schema(&c)?;
    titles::ensure_titles_table(&c)?;
    Ok(c)
}

/// One-time data migrations, numbered by `PRAGMA user_version`.
/// 1 (goal lifecycle): old agent state is cleaned up, not migrated. Done/archived tasks, every proposal and the
/// declined list go; open tasks move into their project's `Loose` group. A copy of the db is kept first.
fn migrate(c: &Connection, ws: &Path) -> rusqlite::Result<()> {
    let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < 1 {
        let backup = ws.join("relie.db.pre-goals.bak");
        if !backup.exists() && c.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get::<_, i64>(0))? > 0 {
            c.execute("VACUUM INTO ?1", [backup.display().to_string()])?;
        }
        let now = chrono::Utc::now().to_rfc3339();
        c.execute_batch(
            "DELETE FROM tasks WHERE done_at IS NOT NULL OR archived != 0;
             DELETE FROM proposals;
             DELETE FROM declined;",
        )?;
        let projects: Vec<Option<String>> = {
            let mut st = c.prepare("SELECT DISTINCT project FROM tasks WHERE goal_id IS NULL")?;
            let rows = st.query_map([], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for p in projects {
            let g = loose_group(c, p.as_deref(), &now)?;
            c.execute("UPDATE tasks SET goal_id = ?1 WHERE goal_id IS NULL AND project IS ?2", rusqlite::params![g, p])?;
        }
        c.execute_batch("PRAGMA user_version = 1")?;
    }
    Ok(())
}

pub fn add_column(c: &Connection, table: &str, col: &str, decl: &str) -> rusqlite::Result<()> {
    let exists = c.prepare(&format!("SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1"))?.exists([col])?;
    if !exists {
        c.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {decl}"), [])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The goal-lifecycle cleanup: only open tasks survive, inside their project's Loose group; proposals and the
    /// declined list start fresh; a backup is kept; and it runs once.
    #[test]
    fn cleanup_migration_keeps_only_open_tasks_in_loose_groups() {
        let ws = std::env::temp_dir().join(format!("relie-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let c = open(&ws).unwrap();
        c.execute_batch(
            "INSERT INTO tasks (title, created_at, source) VALUES ('Draft Q1 report', 'n', 'https://campus/1');
             INSERT INTO tasks (title, created_at, project) VALUES ('Fix bug', 'n', 'Frontend');
             INSERT INTO tasks (title, created_at, done_at) VALUES ('Old done', 'n', 'n');
             INSERT INTO tasks (title, created_at, archived) VALUES ('Archived', 'n', 1);
             INSERT INTO proposals (session_id, text, created_at) VALUES ('s', 'step', 'n');
             INSERT INTO declined (project, text, created_at) VALUES ('relie', 'no', 'n');
             UPDATE tasks SET goal_id = NULL;
             DELETE FROM goals;
             PRAGMA user_version = 0;",
        )
        .unwrap();
        drop(c);
        let c = open(&ws).unwrap();
        let titles: Vec<(String, Option<String>, String)> = c
            .prepare("SELECT t.title, g.project, g.title FROM tasks t JOIN goals g ON g.id = t.goal_id AND g.kind = 'group' ORDER BY t.id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            titles,
            vec![("Draft Q1 report".into(), None, "Loose".into()), ("Fix bug".into(), Some("Frontend".into()), "Loose".into())]
        );
        let left: (i64, i64, i64) = c
            .query_row("SELECT (SELECT COUNT(*) FROM tasks), (SELECT COUNT(*) FROM proposals), (SELECT COUNT(*) FROM declined)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(left, (2, 0, 0));
        assert!(ws.join("relie.db.pre-goals.bak").exists());
        // runs once: later rows survive a restart
        add_declined(&c, "relie", "again", "n").unwrap();
        drop(c);
        let c = open(&ws).unwrap();
        assert_eq!(declined_since(&c, "relie", "").unwrap(), vec!["again".to_string()]);
        // new tasks land in their Loose group too
        let t = add_task(&c, "New", None, None, 2, Some("Frontend"), "n").unwrap();
        let g: String = c.query_row("SELECT g.title FROM tasks t JOIN goals g ON g.id = t.goal_id WHERE t.id = ?1", [t], |r| r.get(0)).unwrap();
        assert_eq!(g, "Loose");
        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn index_and_search_roundtrip() {
        let ws = std::env::temp_dir().join(format!("relie-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("library/guides/rust")).unwrap();
        // extracted while the PDF sat in downloads/: the text is adopted next to the filed PDF
        std::fs::create_dir_all(ws.join("downloads/.text")).unwrap();
        std::fs::write(ws.join("library/guides/rust/guide.pdf"), b"%PDF").unwrap();
        std::fs::write(ws.join("downloads/.text/guide.txt"), "--- PAGE 1 of 17 ---\nApache Kafka streaming").unwrap();
        std::fs::write(ws.join("library/guides/rust/guide.md"), "# Guide\nDeadline friday").unwrap();
        // a standalone note is a document of its own, searchable by its content; hidden files are skipped
        std::fs::create_dir_all(ws.join("library/taxes")).unwrap();
        std::fs::write(ws.join("library/taxes/bank.md"), "Bank withholding certificate").unwrap();
        std::fs::write(ws.join("library/taxes/.DS_Store"), "x").unwrap();

        let mut c = open(&ws).unwrap();
        assert_eq!(rescan_library(&mut c, &ws).unwrap(), 2);
        let docs = list_documents(&c).unwrap();
        let guide = docs.iter().find(|d| d["name"] == "guide.pdf").unwrap();
        assert_eq!(guide["category"], "guides/rust");
        assert_eq!(guide["pages"], 17);
        assert!(ws.join("library/guides/rust/.text/guide.txt").exists() && !ws.join("downloads/.text/guide.txt").exists());
        assert_eq!(guide["summary"], "# Guide\nDeadline friday");
        assert!(docs.iter().any(|d| d["path"] == "taxes/bank.md") && !docs.iter().any(|d| d["name"] == "guide.md"));
        assert_eq!(search(&c, "kafka").unwrap().len(), 1);
        assert_eq!(search(&c, "deadline").unwrap().len(), 1);
        assert_eq!(search(&c, "withholding").unwrap().len(), 1);
        assert_eq!(search(&c, "\"broken (syntax").unwrap().len(), 0);

        // a finishing turn can't reopen a closed session, but a new order can
        create_session(&c, "s1", "t", "agy", Some("Frontend"), "2026-01-02").unwrap();
        set_status(&c, "s1", "closed", "n").unwrap();
        set_status(&c, "s1", "idle", "n").unwrap();
        assert_eq!(get_session(&c, "s1").unwrap().unwrap()["status"], "closed");
        set_status(&c, "s1", "running", "n").unwrap();
        add_turn(&c, "s1", "agent", "hi", "n").unwrap();
        let s1 = get_session(&c, "s1").unwrap().unwrap();
        assert_eq!((s1["status"].as_str(), s1["last"].as_str(), s1["project"].as_str()), (Some("running"), Some("hi"), Some("Frontend")));
        assert_eq!(list_projects(&c).unwrap(), vec!["Frontend"]);
        assert_eq!(counts(&c).unwrap(), (1, 0, 2));

        // links and library items filed under projects; a moved file keeps its tag
        tag_project_item(&c, "link", "web", Some("Frontend")).unwrap();
        tag_project_item(&c, "library", "taxes/bank.md", Some("Taxes")).unwrap();
        tag_project_item(&c, "library", "taxes/bank.md", Some("Frontend")).unwrap();
        move_project_item(&c, "library", "taxes/bank.md", "taxes/bank-2025.md").unwrap();
        assert_eq!(list_projects(&c).unwrap(), vec!["Frontend"]);
        assert_eq!(
            project_items_of(&c, "frontend").unwrap(),
            vec![("library".into(), "taxes/bank-2025.md".into()), ("link".into(), "web".into())]
        );
        tag_project_item(&c, "link", "web", None).unwrap();
        assert_eq!(list_project_items(&c).unwrap().len(), 1);
        set_project_meta(&c, "Frontend", Some("Software Development"), Some(true), "now").unwrap();
        let pmeta = list_project_meta(&c).unwrap();
        assert_eq!(pmeta[0]["category"], "Software Development");
        assert_eq!(pmeta[0]["archived"], true);
        set_project_meta(&c, "frontend", None, Some(false), "later").unwrap();
        let pmeta2 = list_project_meta(&c).unwrap();
        assert_eq!((pmeta2[0]["category"].as_str(), pmeta2[0]["archived"].as_bool()), (Some("Software Development"), Some(false)));
        // tools: many projects may carry the same one; meta updates leave them alone
        set_project_tools(&c, "Frontend", &["jira".into()], "now").unwrap();
        set_project_tools(&c, "Taxes", &["jira".into(), "drive".into()], "now").unwrap();
        set_project_meta(&c, "frontend", Some("Software Development"), None, "later").unwrap();
        assert_eq!(project_tools(&c, "frontend").unwrap(), vec!["jira".to_string()]);
        assert_eq!(project_tools(&c, "Taxes").unwrap(), vec!["jira".to_string(), "drive".into()]);
        assert_eq!(list_project_meta(&c).unwrap()[0]["tools"], json!(["jira"]));
        assert!(project_tools(&c, "nope").unwrap().is_empty());

        // session permissions and mode
        set_dirs(&c, "s1", &["C:/outside".into()]).unwrap();
        set_mcp(&c, "s1", &["jira".into()]).unwrap();
        set_permission_mode(&c, "s1", Some("bypassPermissions")).unwrap();
        let meta = session_meta(&c, "s1").unwrap();
        assert_eq!(meta.dirs, vec!["C:/outside".to_string()]);
        assert_eq!(meta.mcp, vec!["jira".to_string()]);
        assert_eq!(meta.permission_mode.as_deref(), Some("bypassPermissions"));
        let s1 = get_session(&c, "s1").unwrap().unwrap();
        assert_eq!(s1["permissionMode"].as_str(), Some("bypassPermissions"));


        // priorities: add, patch (done / clear due / link agent), delete
        // reminders fire once, when date+time arrives, and re-arm when the time moves
        let r = add_task(&c, "Call the bank", Some("2026-10-14"), Some("09:00"), 2, None, "now").unwrap();
        assert!(take_due_reminders(&c, "2026-10-14 08:59").unwrap().is_empty());
        assert_eq!(take_due_reminders(&c, "2026-10-14 09:00").unwrap()[0]["id"], r);
        assert!(take_due_reminders(&c, "2026-10-14 09:05").unwrap().is_empty());
        update_task(&c, r, &json!({ "dueTime": "10:30" }), "x").unwrap();
        assert!(take_due_reminders(&c, "2026-10-14 10:00").unwrap().is_empty());
        assert_eq!(take_due_reminders(&c, "2026-10-14 10:31").unwrap().len(), 1);
        assert!(delete_task(&c, r).unwrap());

        // launchpad
        let sc = add_shortcut(&c, "Airbnb", "url", "https://www.airbnb.com/s/{city}/homes", "now").unwrap();
        assert_eq!(get_shortcut(&c, sc).unwrap().unwrap().0, "url");
        assert_eq!(list_shortcuts(&c).unwrap().len(), 1);

        // notes: newest edit first
        let n1 = add_note(&c, "wifi: hunter2", "2026-01-01").unwrap();
        let n2 = add_note(&c, "call the bank", "2026-01-02").unwrap();
        assert!(update_note(&c, n1, "wifi: hunter3", "2026-01-03").unwrap());
        let notes = list_notes(&c).unwrap();
        assert_eq!((notes[0]["id"].as_i64(), notes[0]["text"].as_str()), (Some(n1), Some("wifi: hunter3")));
        assert!(delete_note(&c, n2).unwrap() && !delete_note(&c, n2).unwrap() && !update_note(&c, n2, "x", "now").unwrap());
        assert!(delete_shortcut(&c, sc).unwrap() && get_shortcut(&c, sc).unwrap().is_none());

        let t = add_task(&c, "Entregar Fase 3", Some("2026-10-18"), None, 1, None, "now").unwrap();
        assert!(update_task(&c, t, &json!({ "done": true, "due": null, "sessionId": "s1" }), "later").unwrap());
        let task = &list_tasks(&c, false).unwrap()[0];
        assert_eq!((task["doneAt"].as_str(), task["due"].is_null(), task["sessionId"].as_str()), (Some("later"), true, Some("s1")));
        assert!(update_task(&c, t, &json!({ "done": false }), "x").unwrap());
        assert!(list_tasks(&c, false).unwrap()[0]["doneAt"].is_null());
        assert!(!update_task(&c, 999, &json!({ "title": "x" }), "x").unwrap());
        assert!(delete_task(&c, t).unwrap());
        assert!(list_tasks(&c, false).unwrap().is_empty());

        // links + per-session dirs
        assert!(add_link(&c, "repo", "C:/code/repo", "now").unwrap());
        assert!(!add_link(&c, "repo", "C:/other", "now").unwrap());
        assert_eq!(links_named(&c, &["repo".into(), "ghost".into()]).unwrap(), vec![("repo".to_string(), "C:/code/repo".to_string())]);
        assert_eq!(links_named(&c, &["REPO".into()]).unwrap(), vec![("repo".to_string(), "C:/code/repo".to_string())]);
        set_dirs(&c, "s1", &["C:/code/repo".into()]).unwrap();
        set_mcp(&c, "s1", &["jira".into()]).unwrap();
        let meta = session_meta(&c, "s1").unwrap();
        assert_eq!((meta.dirs, meta.mcp), (vec!["C:/code/repo".to_string()], vec!["jira".to_string()]));
        assert_eq!(all_links_json(&c).unwrap(), r#"{"repo":"C:/code/repo"}"#);
        assert!(delete_link(&c, "repo").unwrap());

        // project tasks archiving and reopening
        let t_proj = add_task(&c, "Fix bug in Frontend", None, None, 1, Some("Frontend"), "now").unwrap();
        assert_eq!(list_tasks(&c, false).unwrap().len(), 1);
        set_project_tasks_archived(&c, "Frontend", true).unwrap();
        assert_eq!(list_tasks(&c, false).unwrap().len(), 0);
        assert_eq!(list_tasks(&c, true).unwrap().len(), 1);
        assert_eq!(list_tasks(&c, true).unwrap()[0]["archived"], true);
        set_project_tasks_archived(&c, "Frontend", false).unwrap();
        assert_eq!(list_tasks(&c, false).unwrap().len(), 1);
        assert_eq!(list_tasks(&c, false).unwrap()[0]["archived"], false);
        assert!(delete_task(&c, t_proj).unwrap());

        // linking a project to another project
        set_project_meta(&c, "BetaProj", None, Some(true), "now").unwrap();
        tag_project_item(&c, "project", "BetaProj", Some("Frontend")).unwrap();
        let items = project_items_of(&c, "Frontend").unwrap();
        assert!(items.iter().any(|(k, r)| k == "project" && r == "BetaProj"));

        // renaming a project updates all referencing tables
        let t_ren = add_task(&c, "Task under BetaProj", None, None, 2, Some("BetaProj"), "now").unwrap();
        let g_ren = add_goal(&c, Some("BetaProj"), "Goal", "", "", "now").unwrap();
        add_parked(&c, Some("BetaProj"), Some(g_ren), "s1", "Parked idea", "now").unwrap();
        c.execute("INSERT INTO declined (project, text, created_at) VALUES ('BetaProj', 'Nope', 'now')", []).unwrap();
        rename_project(&c, "BetaProj", "GammaProj", "later").unwrap();
        assert!(list_projects(&c).unwrap().iter().any(|p| p == "GammaProj"));
        assert!(!list_projects(&c).unwrap().iter().any(|p| p == "BetaProj"));
        let items_after = project_items_of(&c, "Frontend").unwrap();
        assert!(items_after.iter().any(|(k, r)| k == "project" && r == "GammaProj"));
        let task_proj: String = c.query_row("SELECT project FROM tasks WHERE id = ?1", [t_ren], |r| r.get(0)).unwrap();
        assert_eq!(task_proj, "GammaProj");
        let goal_proj: String = c.query_row("SELECT project FROM goals WHERE id = ?1", [g_ren], |r| r.get(0)).unwrap();
        assert_eq!(goal_proj, "GammaProj");
        let parked_proj: String = c.query_row("SELECT project FROM parked WHERE goal_id = ?1", [g_ren], |r| r.get(0)).unwrap();
        assert_eq!(parked_proj, "GammaProj");
        let dec_proj: String = c.query_row("SELECT project FROM declined WHERE text = 'Nope'", [], |r| r.get(0)).unwrap();
        assert_eq!(dec_proj, "GammaProj");

        // soft-deleting a project hides it while keeping items/tasks/goals for relinking on re-add
        tag_project_item(&c, "library", "gamma/doc.md", Some("GammaProj")).unwrap();
        delete_project(&c, "GammaProj", "del-now").unwrap();
        assert!(!list_projects(&c).unwrap().iter().any(|p| p == "GammaProj"));
        assert!(!list_project_meta(&c).unwrap().iter().any(|m| m["name"] == "GammaProj"));
        assert_eq!(project_items_of(&c, "GammaProj").unwrap().len(), 1);
        set_project_meta(&c, "GammaProj", Some("Research"), Some(false), "readd-now").unwrap();
        assert!(list_projects(&c).unwrap().iter().any(|p| p == "GammaProj"));
        assert_eq!(project_items_of(&c, "GammaProj").unwrap().len(), 1);

        // renaming a project that only existed in sessions/items creates its projects row, and can target a previously deleted name
        delete_project(&c, "GammaProj", "del-again").unwrap();
        create_session(&c, "s-only", "Session only", "claude", Some("SessionOnly"), "now").unwrap();
        rename_project(&c, "SessionOnly", "GammaProj", "ren-now").unwrap();
        assert!(list_projects(&c).unwrap().iter().any(|p| p == "GammaProj"));
        assert!(!list_projects(&c).unwrap().iter().any(|p| p == "SessionOnly"));

        // merging a deleted typo project into a live one: its sessions follow and the target keeps its metadata
        set_project_meta(&c, "TargetProj", Some("Me"), Some(false), "t").unwrap();
        create_session(&c, "s-typo", "Typo", "claude", Some("TargtProj"), "now").unwrap();
        delete_project(&c, "TargtProj", "del").unwrap();
        rename_project(&c, "TargtProj", "TargetProj", "merge-now").unwrap();
        assert!(!list_deleted_projects(&c).unwrap().iter().any(|p| p == "TargtProj"));
        assert_eq!(get_session(&c, "s-typo").unwrap().unwrap()["project"], "TargetProj");
        let meta = list_project_meta(&c).unwrap();
        assert_eq!(meta.iter().find(|m| m["name"] == "TargetProj").unwrap()["category"], "Me");

        // memories + recall FTS5 wiring
        let mem = upsert_memory(&c, "editor", "neovim", "preference", Some("TargetProj"), Some("s-typo"), "now").unwrap();
        assert_eq!(mem.key, "editor");
        assert_eq!(list_memories(&c, Some("TargetProj")).unwrap().len(), 1);
        add_turn(&c, "s-typo", "user", "Configure OAuth2 callback handler", "now").unwrap();
        let hits = search_recall(&c, "OAuth2", Some("TargetProj"), 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].session_id, "s-typo");

        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn open_deduplicates_duplicate_gate_proposals() {
        let ws = std::env::temp_dir().join(format!("relie-dedupe-gates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        {
            let c = open(&ws).unwrap();
            create_session(&c, "s1", "Goal sess", "claude", None, "t1").unwrap();
            c.execute(
                "INSERT INTO goals (title, created_at) VALUES ('Test goal', 't1')",
                [],
            )
            .unwrap();
            let g = c.last_insert_rowid();
            c.execute(
                "INSERT INTO proposals (session_id, text, created_at, goal_id, kind) VALUES ('s1', '[Gate] Merge b into main (batch #29)', 't1', ?1, 'gate')",
                [g],
            ).unwrap();
            c.execute(
                "INSERT INTO proposals (session_id, text, created_at, goal_id, kind) VALUES ('s1', '[Gate] Merge b into main (batch #29)', 't2', ?1, 'gate')",
                [g],
            ).unwrap();
            c.execute(
                "INSERT INTO proposals (session_id, text, created_at, goal_id, kind) VALUES ('s1', '[Gate] Push relie', 't3', ?1, 'gate')",
                [g],
            ).unwrap();
        }
        let c = open(&ws).unwrap();
        let gates: Vec<(String, String)> = c
            .prepare("SELECT text, created_at FROM proposals WHERE kind = 'gate' ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(
            gates,
            vec![
                ("[Gate] Merge b into main (batch #29)".to_string(), "t2".to_string()),
                ("[Gate] Push relie".to_string(), "t3".to_string()),
            ]
        );
        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }
}

