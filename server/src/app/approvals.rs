//! Questions a headless claude agent can't ask in a terminal: permission prompts (a write, a command outside the
//! allowlist) and AskUserQuestion. The CLI hands each one to Relie's MCP tool (--permission-prompt-tool); it waits
//! here until the user answers in the UI. A turn that ends (timeout, stop) drops the wait and its card goes away.
use super::{emit, AppState, Error, Result};
use serde_json::{json, Value};
use tokio::sync::oneshot;

pub struct Pending {
    session: String,
    tool: String,
    input: Value,
    reply: oneshot::Sender<Value>,
}

/// Every open question, oldest first, for the UI.
pub fn list(s: &AppState) -> Value {
    let map = s.approvals.lock();
    let mut v: Vec<(&String, &Pending)> = map.iter().collect();
    v.sort_by_key(|(id, _)| id.split('-').nth(1).and_then(|n| n.parse::<u64>().ok()));

    let (sess_projects, archived_projects) = {
        let c = s.db.lock();
        let mut sp = std::collections::HashMap::new();
        for (_, p) in &v {
            if !sp.contains_key(&p.session) {
                if let Some(proj) = crate::infra::db::resolve_session_project(&c, &p.session) {
                    sp.insert(p.session.clone(), proj);
                }
            }
        }
        let mut ap = std::collections::HashSet::new();
        if let Ok(mut st) = c.prepare("SELECT name FROM projects WHERE archived != 0") {
            if let Ok(rows) = st.query_map([], |r| r.get::<_, String>(0)) {
                for r in rows.flatten() {
                    ap.insert(r.to_lowercase());
                }
            }
        }
        (sp, ap)
    };

    json!(v.into_iter().map(|(id, p)| {
        let project = sess_projects.get(&p.session).cloned();
        let is_archived = project.as_ref().map(|proj| archived_projects.contains(&proj.to_lowercase())).unwrap_or(false);
        json!({
            "id": id,
            "session": p.session,
            "tool": p.tool,
            "input": p.input,
            // set when domain::command_policy held the command; the card shows it as its summary line
            "summary": p.input.get("relie_policy").and_then(Value::as_str),
            "project": project,
            "archived": is_archived
        })
    }).collect::<Vec<_>>())
}

/// Whether this session's agent is waiting on the user (its idle clock pauses meanwhile).
pub fn waiting(s: &AppState, session: &str) -> bool {
    s.approvals.lock().values().any(|p| p.session == session)
}

fn changed(s: &AppState) {
    emit(s, json!({ "type": "approvals", "approvals": list(s) }));
}

/// Removes the question when the waiting call goes away, answered or not.
struct Open<'a>(&'a AppState, String);
impl Drop for Open<'_> {
    fn drop(&mut self) {
        if self.0.approvals.lock().remove(&self.1).is_some() {
            changed(self.0);
        }
    }
}

/// Waits for the user's answer to one prompt. Returns the CLI's decision:
/// {"behavior":"allow","updatedInput":{..}} or {"behavior":"deny","message":".."}.
pub async fn ask(s: &AppState, session: &str, tool: &str, input: Value) -> Value {
    // Random, not a counter: an id is a capability to answer the prompt, so it must not be guessable.
    let id = format!("ap-{}", &crate::infra::secrets::random_token()[..16]);
    let (tx, rx) = oneshot::channel();
    s.approvals.lock().insert(id.clone(), Pending { session: session.into(), tool: tool.into(), input, reply: tx });
    let _open = Open(s, id);
    changed(s);
    rx.await.unwrap_or_else(|_| deny("No answer"))
}

fn deny(msg: &str) -> Value {
    json!({ "behavior": "deny", "message": msg })
}

/// The user's answer. `answers` (question text → chosen label or typed text) is for AskUserQuestion.
pub fn answer(s: &AppState, id: &str, allow: bool, answers: Option<Value>, message: Option<String>) -> Result<Value> {
    let p = s.approvals.lock().remove(id).ok_or_else(|| Error::NotFound("That question was already answered or expired".into()))?;
    let decision = if !allow {
        deny(message.as_deref().filter(|m| !m.trim().is_empty()).unwrap_or("The user said no. Don't retry it; ask or do something else."))
    } else {
        let mut input = p.input;
        if let (Some(a), Some(obj)) = (answers, input.as_object_mut()) {
            obj.insert("answers".into(), a);
        }
        json!({ "behavior": "allow", "updatedInput": input })
    };
    let _ = p.reply.send(decision);
    changed(s);
    Ok(json!({ "ok": true }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AppState {
        let ws = std::env::temp_dir();
        AppState {
            ws: ws.clone(), db: std::sync::Arc::new(parking_lot::Mutex::new(rusqlite::Connection::open_in_memory().unwrap())),
            procs: Default::default(), events: tokio::sync::broadcast::channel(8).0, sse: Default::default(), mcp: Default::default(), port: 0,
            token: "t".into(), agent_token: "agent-t".into(), talk_token: "talk-t".into(), session_tokens: Default::default(), settings: Default::default(), approvals: Default::default(), queues: Default::default(), activity: Default::default(),
        }
    }

    #[tokio::test]
    async fn waits_for_the_answer() {
        let s = state();
        let s2 = s.clone();
        let pending = tokio::spawn(async move { ask(&s2, "sess-1", "Write", json!({ "file_path": "a.md" })).await });
        while s.approvals.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        let id = list(&s)[0]["id"].as_str().unwrap().to_string();
        assert_eq!(list(&s)[0]["tool"], "Write");
        assert!(waiting(&s, "sess-1") && !waiting(&s, "sess-2"));
        answer(&s, &id, true, None, None).unwrap();
        assert_eq!(pending.await.unwrap(), json!({ "behavior": "allow", "updatedInput": { "file_path": "a.md" } }));
        assert!(answer(&s, &id, true, None, None).is_err(), "answered once");

        // AskUserQuestion: the answers ride along in updatedInput; a denial carries the reason.
        let s3 = s.clone();
        let q = tokio::spawn(async move { ask(&s3, "sess-1", "AskUserQuestion", json!({ "questions": [] })).await });
        while s.approvals.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        let id = list(&s)[0]["id"].as_str().unwrap().to_string();
        answer(&s, &id, true, Some(json!({ "Which db?": "Postgres" })), None).unwrap();
        assert_eq!(q.await.unwrap()["updatedInput"]["answers"]["Which db?"], "Postgres");

        // a call that goes away (turn timed out / stopped) takes its card with it
        let s4 = s.clone();
        let gone = tokio::spawn(async move { ask(&s4, "sess-1", "Bash", json!({})).await });
        while s.approvals.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        gone.abort();
        let _ = gone.await;
        assert!(s.approvals.lock().is_empty());
    }

    #[tokio::test]
    async fn approvals_reflect_archived_projects() {
        let ws = std::env::temp_dir().join(format!("relie-appr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let db = crate::infra::db::open(&ws).unwrap();
        let s = AppState {
            ws: ws.clone(), db: std::sync::Arc::new(parking_lot::Mutex::new(db)),
            procs: Default::default(), events: tokio::sync::broadcast::channel(8).0, sse: Default::default(), mcp: Default::default(), port: 0,
            token: "t".into(), agent_token: "agent-t".into(), talk_token: "talk-t".into(), session_tokens: Default::default(), settings: Default::default(), approvals: Default::default(), queues: Default::default(), activity: Default::default(),
        };

        {
            let c = s.db.lock();
            crate::infra::db::create_session(&c, "sess-arch", "Arch Sess", "claude", Some("OldProject"), "now").unwrap();
            crate::infra::db::set_project_meta(&c, "OldProject", None, Some(true), "now").unwrap();
        }

        let s2 = s.clone();
        let _p = tokio::spawn(async move { ask(&s2, "sess-arch", "Bash", json!({})).await });
        while s.approvals.lock().is_empty() {
            tokio::task::yield_now().await;
        }

        let list_val = list(&s);
        assert_eq!(list_val[0]["session"], "sess-arch");
        assert_eq!(list_val[0]["project"], "OldProject");
        assert_eq!(list_val[0]["archived"], true);

        // Unarchiving the project flips approval archived flag back to false
        {
            let c = s.db.lock();
            crate::infra::db::set_project_meta(&c, "OldProject", None, Some(false), "now").unwrap();
        }
        let list_val2 = list(&s);
        assert_eq!(list_val2[0]["archived"], false);

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn approvals_resolve_null_and_empty_session_projects() {
        let ws = std::env::temp_dir().join(format!("relie-appr-res-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let db = crate::infra::db::open(&ws).unwrap();
        let s = AppState {
            ws: ws.clone(), db: std::sync::Arc::new(parking_lot::Mutex::new(db)),
            procs: Default::default(), events: tokio::sync::broadcast::channel(8).0, sse: Default::default(), mcp: Default::default(), port: 0,
            token: "t".into(), agent_token: "agent-t".into(), talk_token: "talk-t".into(), session_tokens: Default::default(), settings: Default::default(), approvals: Default::default(), queues: Default::default(), activity: Default::default(),
        };

        {
            let c = s.db.lock();
            let g_alpha = crate::infra::db::add_goal(&c, Some("Alpha"), "Goal Alpha", "", "", "now").unwrap();
            crate::infra::db::create_session(&c, "sess-goal", "Goal Sess", "claude", None, "now").unwrap();
            crate::infra::db::set_lineage(&c, "sess-goal", Some(g_alpha), None, 0).unwrap();

            crate::infra::db::add_link(&c, "beta-repo", r"C:\repos\beta", "now").unwrap();
            crate::infra::db::tag_project_item(&c, "link", "beta-repo", Some("Beta")).unwrap();
            crate::infra::db::create_session(&c, "sess-dirs", "Dirs Sess", "claude", Some(""), "now").unwrap();
            crate::infra::db::set_dirs(&c, "sess-dirs", &[r"C:\repos\beta\sub".to_string()]).unwrap();

            crate::infra::db::create_session(&c, "sess-none", "None Sess", "claude", None, "now").unwrap();
        }

        let s1 = s.clone();
        let p1 = tokio::spawn(async move { ask(&s1, "sess-goal", "Bash", json!({})).await });
        let s2 = s.clone();
        let p2 = tokio::spawn(async move { ask(&s2, "sess-dirs", "Write", json!({})).await });
        let s3 = s.clone();
        let p3 = tokio::spawn(async move { ask(&s3, "sess-none", "Read", json!({})).await });
        while s.approvals.lock().len() < 3 {
            tokio::task::yield_now().await;
        }

        let arr = list(&s);
        let items = arr.as_array().unwrap();
        let by_sess = |sid: &str| items.iter().find(|x| x["session"] == sid).unwrap().clone();
        assert_eq!(by_sess("sess-goal")["project"], "Alpha");
        assert_eq!(by_sess("sess-dirs")["project"], "Beta");
        assert_eq!(by_sess("sess-none")["project"], Value::Null);

        p1.abort();
        p2.abort();
        p3.abort();
        let _ = std::fs::remove_dir_all(&ws);
    }
}
