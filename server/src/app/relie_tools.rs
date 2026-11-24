//! Relie's tools, defined once: what an agent (over the `relie-backend` MCP) or the Talking Agent (over MCP on
//! the claude/agy CLIs, or native function calling on the Gemini/Groq/OpenAI/Anthropic APIs) can do in Relie.
//! Callers never define tools themselves: the MCP endpoint and the talking tool loop are thin adapters over
//! `list` and `call`.
//!
//! Audiences:
//! - `Agent`: agent sessions. Built-ins only. They run plugin scripts through their shell, scoped to their own
//!   links and @mention grants, so plugins aren't served here a second time.
//! - `Talk`: the Talking Agent. Every built-in, the session/goal/approval actions, and the O(1) plugin meta-tools
//!   (`plugin_discover` + `plugin_run`), read fresh from the plugin folders so a new plugin needs no change here.
use super::{approvals, calc, clock, emit, goals, guide, learned_skills, plugins, routines, screen, sessions, AppState};
use crate::infra::db;
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience {
    Agent,
    Talk,
}

impl Audience {
    /// `?audience=talk` on the MCP URL selects the Talking Agent's tool set; anything else is an agent session.
    pub fn from_query(q: Option<&str>) -> Self {
        if q == Some("talk") {
            Self::Talk
        } else {
            Self::Agent
        }
    }
}

struct Builtin {
    name: &'static str,
    talk_only: bool,
    description: &'static str,
    schema: fn() -> Value,
}

const BUILTINS: &[Builtin] = &[
    Builtin {
        name: "list_sessions",
        talk_only: false,
        description: "List Relie agent sessions (id, status, project, goal, prompt). Open ones by default.",
        schema: || {
            json!({ "type": "object", "properties": {
                "include_closed": { "type": "boolean", "description": "Include closed sessions (default false)." },
                "query": { "type": "string", "description": "Optional search filter." }
            }})
        },
    },
    Builtin {
        name: "focus_session",
        talk_only: false,
        description: "Show a session in the Relie Desktop UI.",
        schema: || {
            json!({ "type": "object", "properties": {
                "id": { "type": "string", "description": "Session ID (sess-...)." }
            }, "required": ["id"] })
        },
    },
    Builtin {
        name: "send_to_session",
        talk_only: false,
        description: "Send a message to an existing Relie session; it resumes if idle, or is queued if the session is busy.",
        schema: || {
            json!({ "type": "object", "properties": {
                "id": { "type": "string", "description": "Target session ID." },
                "message": { "type": "string", "description": "Prompt text to send." }
            }, "required": ["id", "message"] })
        },
    },
    Builtin {
        name: "clock_action",
        talk_only: false,
        description: "Inspect or drive the Relie Work Clock: status, in (clock in), out (clock out), pause, back (end the pause), \
snooze (push the next pause), skip (skip this pause).",
        schema: || {
            json!({ "type": "object", "properties": {
                "action": { "type": "string", "enum": ["status", "in", "out", "pause", "back", "snooze", "skip"] },
                "note": { "type": "string", "description": "Optional note for the work block (clock in)." },
                "minutes": { "type": "integer", "description": "Optional work block length for clock in (5-240)." }
            }, "required": ["action"] })
        },
    },
    Builtin {
        name: "duck_audio",
        talk_only: false,
        description: "Lower (duck) or restore other Windows apps' audio so Relie's voice is clearly heard.",
        schema: || {
            json!({ "type": "object", "properties": {
                "active": { "type": "boolean", "description": "true to duck other apps, false to restore." },
                "factor": { "type": "number", "description": "Volume multiplier when ducking (default 0.10)." }
            }, "required": ["active"] })
        },
    },
    Builtin {
        name: "create_session",
        talk_only: true,
        description: "Start a new Relie agent session that works on a task.",
        schema: || {
            json!({ "type": "object", "properties": {
                "prompt": { "type": "string", "description": "What the agent should do." },
                "project": { "type": "string", "description": "Optional existing project to file it under." },
                "new_project": { "type": "boolean", "description": "Only true when the user explicitly asked to create a NEW project (\"create new project X\"). Otherwise the name must match an existing project; close misspellings are matched automatically." }
            }, "required": ["prompt"] })
        },
    },
    Builtin {
        name: "stop_session",
        talk_only: true,
        description: "Stop a running Relie agent session (it stays open).",
        schema: || json!({ "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] }),
    },
    Builtin {
        name: "close_session",
        talk_only: true,
        description: "Close a Relie agent session.",
        schema: || json!({ "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] }),
    },
    Builtin {
        name: "create_goal",
        talk_only: true,
        description: "Create a goal in a Relie project.",
        schema: || {
            json!({ "type": "object", "properties": {
                "title": { "type": "string" },
                "project": { "type": "string", "description": "Optional existing project." },
                "new_project": { "type": "boolean", "description": "Only true when the user explicitly asked to create a NEW project (\"create new project X\"). Otherwise the name must match an existing project; close misspellings are matched automatically." },
                "done_when": { "type": "string", "description": "Optional definition of done." }
            }, "required": ["title"] })
        },
    },
    Builtin {
        name: "focus_project",
        talk_only: true,
        description: "Show a project in the Relie Desktop UI.",
        schema: || json!({ "type": "object", "properties": { "project": { "type": "string" } }, "required": ["project"] }),
    },
    Builtin {
        name: "answer_approval",
        talk_only: true,
        description: "Allow or deny a pending approval (ap-...) an agent is waiting on. For an AskUserQuestion approval, allow it and pass `answers` with the user's choice for each question.",
        schema: || {
            json!({ "type": "object", "properties": {
                "id": { "type": "string", "description": "Approval ID (ap-...)." },
                "allow": { "type": "boolean" },
                "message": { "type": "string", "description": "Optional note for the agent." },
                "answers": { "type": "array", "description": "AskUserQuestion only: one entry per question.",
                    "items": { "type": "object", "properties": {
                        "question": { "type": "string", "description": "The exact question text." },
                        "answer": { "type": "string", "description": "The chosen option's label, or the user's own words." }
                    }, "required": ["question", "answer"] } }
            }, "required": ["id", "allow"] })
        },
    },
    Builtin {
        name: "screen_context",
        talk_only: false,
        description: "Inspect the current Windows foreground window, process name, cursor position, and visible control rects (privacy denylist enforced).",
        schema: || json!({ "type": "object", "properties": {
            "include_controls": { "type": "boolean", "description": "Include visible child controls (default true)." }
        } }),
    },
    Builtin {
        name: "guide_show",
        talk_only: false,
        description: "Show a click-through guided walkthrough highlight on screen with fading guidance (full lasso -> ring hint -> solo).",
        schema: || {
            json!({ "type": "object", "properties": {
                "step_key": { "type": "string", "description": "Stable key for fading guidance, e.g. 'excel:export'." },
                "caption": { "type": "string", "description": "Short step instruction." },
                "detail": { "type": "string", "description": "Optional longer explanation." },
                "x": { "type": "integer" },
                "y": { "type": "integer" },
                "width": { "type": "integer" },
                "height": { "type": "integer" },
                "step": { "type": "integer" },
                "total": { "type": "integer" },
                "force": { "type": "boolean" }
            }, "required": ["step_key", "caption", "x", "y", "width", "height"] })
        },
    },
    Builtin {
        name: "guide_clear",
        talk_only: false,
        description: "Clear the active walkthrough highlight overlay.",
        schema: || json!({ "type": "object", "properties": {
            "reason": { "type": "string", "description": "Optional reason for clearing." }
        } }),
    },
    Builtin {
        name: "voice_routine",
        talk_only: true,
        description: "Save, run, list, or delete deterministic voice routines (macros).",
        schema: || {
            json!({ "type": "object", "properties": {
                "action": { "type": "string", "enum": ["save_recent", "run", "list", "delete"] },
                "name": { "type": "string", "description": "Routine name (required for save_recent, run, delete)." }
            }, "required": ["action"] })
        },
    },
    Builtin {
        name: "calculate",
        talk_only: true,
        description: "Evaluate an arithmetic expression accurately (+, -, *, /, %, ^, parentheses).",
        schema: || {
            json!({ "type": "object", "properties": {
                "expression": { "type": "string", "description": "Arithmetic expression, e.g. '2423 * 2342' or '(150 + 45) / 3'." }
            }, "required": ["expression"] })
        },
    },
    Builtin {
        name: "memory_save",
        talk_only: false,
        description: "Remember a durable fact, preference or decision across sessions. Saving the same key again (in the same \
scope) updates it. Omit project for a global memory.",
        schema: || {
            json!({ "type": "object", "properties": {
                "key": { "type": "string", "description": "Short stable name, e.g. 'editor' or 'deploy-target'." },
                "content": { "type": "string", "description": "The fact itself, one or two sentences." },
                "kind": { "type": "string", "description": "Optional category: memory (default), preference, decision, fact." },
                "project": { "type": "string", "description": "Optional project to scope it to; omit for global." },
                "session": { "type": "string", "description": "Optional session ID (sess-...) the memory came from." }
            }, "required": ["key", "content"] })
        },
    },
    Builtin {
        name: "memory_delete",
        talk_only: false,
        description: "Forget a saved memory, by id or by key (plus its project when it is project-scoped).",
        schema: || {
            json!({ "type": "object", "properties": {
                "id": { "type": "integer", "description": "Memory id (from memory_list)." },
                "key": { "type": "string", "description": "Memory key, used when id is not given." },
                "project": { "type": "string", "description": "Project scope of the key; omit for a global memory." }
            }})
        },
    },
    Builtin {
        name: "memory_list",
        talk_only: false,
        description: "List saved memories. With project: that project's memories plus the global ones; without: all.",
        schema: || {
            json!({ "type": "object", "properties": {
                "project": { "type": "string", "description": "Optional project filter." }
            }})
        },
    },
    Builtin {
        name: "skill_save",
        talk_only: false,
        description: "Save (or update) a learned skill: a reusable how-to that later agents see in their briefing. \
Stored as learned-skills/<slug>/SKILL.md.",
        schema: || {
            json!({ "type": "object", "properties": {
                "name": { "type": "string", "description": "Skill name; slugified for the folder." },
                "description": { "type": "string", "description": "One line: when to use this skill." },
                "body": { "type": "string", "description": "Markdown instructions (the steps)." }
            }, "required": ["name", "description", "body"] })
        },
    },
    Builtin {
        name: "skill_delete",
        talk_only: false,
        description: "Delete a learned skill by name.",
        schema: || {
            json!({ "type": "object", "properties": {
                "name": { "type": "string", "description": "Skill name (or its slug)." }
            }, "required": ["name"] })
        },
    },
];

/// Tool definitions in MCP `tools/list` form: `{name, description, inputSchema}`.
pub fn list(s: &AppState, audience: Audience) -> Vec<Value> {
    let mut out: Vec<Value> = BUILTINS
        .iter()
        .filter(|b| audience == Audience::Talk || !b.talk_only)
        .map(|b| json!({ "name": b.name, "description": b.description, "inputSchema": (b.schema)() }))
        .collect();
    if audience == Audience::Talk {
        out.extend(plugins::mcp_tools(&s.ws));
    }
    out
}

fn text(args: &Value, key: &str) -> String {
    args[key].as_str().unwrap_or("").trim().to_string()
}

fn opt_text(args: &Value, key: &str) -> Option<String> {
    Some(text(args, key)).filter(|t| !t.is_empty())
}

fn need(args: &Value, key: &str) -> Result<String, String> {
    opt_text(args, key).ok_or_else(|| format!("{key} is required"))
}

/// The `project` a voice tool call names, resolved against the existing projects (a misspelling snaps to the right
/// one; an unknown name is an error for the model unless `new_project: true`). Also returns a note for the model
/// to tell the user when the name was corrected or a project was created.
fn talk_project(s: &AppState, args: &Value) -> Result<(Option<String>, Option<String>), String> {
    let Some(raw) = opt_text(args, "project") else { return Ok((None, None)) };
    let allow_new = args["new_project"].as_bool().unwrap_or(false);
    Ok(match sessions::resolve_project(s, &raw, allow_new)? {
        sessions::ProjectPick::Existing(p) => {
            let note = (!p.eq_ignore_ascii_case(raw.trim_start_matches("p:"))).then(|| format!("\"{raw}\" matched the existing project {p}"));
            (Some(p), note)
        }
        sessions::ProjectPick::New(p) => {
            sessions::update_project(s, &p, None, Some(false), None).map_err(|e| e.to_string())?;
            let note = Some(format!("created new project {p}"));
            (Some(p), note)
        }
    })
}

/// Runs one tool and records it for voice routine capture. `Err` is a message for the model, not a crash.
pub async fn call(s: &AppState, audience: Audience, name: &str, args: &Value) -> Result<Value, String> {
    let res = call_raw(s, audience, name, args).await;
    if res.is_ok() {
        routines::record_step(name, args);
    }
    res
}

/// Runs one tool without recording it into the recent-steps macro buffer (used by routine replay and reflex).
pub async fn call_raw(s: &AppState, audience: Audience, name: &str, args: &Value) -> Result<Value, String> {
    if let Some(b) = BUILTINS.iter().find(|b| b.name == name) {
        if b.talk_only && audience != Audience::Talk {
            return Err(format!("Unknown tool: {name}"));
        }
        let e = |e: super::Error| e.to_string();
        return match name {
            "list_sessions" => {
                sessions::list(s, args["include_closed"].as_bool().unwrap_or(false), args["query"].as_str()).map_err(e)
            }
            "focus_session" => {
                let id = need(args, "id")?;
                emit(s, json!({ "type": "focus_session", "session": id }));
                Ok(json!({ "ok": true, "focused": id }))
            }
            "send_to_session" => {
                let (id, msg) = (need(args, "id")?, need(args, "message")?);
                sessions::send(s, &id, msg, None, Some(true)).await.map_err(e)
            }
            "clock_action" => match text(args, "action").as_str() {
                "" | "status" => Ok(clock::get(s)),
                action => clock::apply(s, action, &text(args, "note"), args["minutes"].as_i64()).map_err(e),
            },
            "duck_audio" => {
                let active = args["active"].as_bool().unwrap_or(false);
                let factor = args["factor"].as_f64().map(|f| f as f32);
                crate::infra::audio_duck::set_ducked(active, factor)
                    .await
                    .map(|_| json!({ "ok": true, "active": active, "factor": factor.unwrap_or(crate::infra::audio_duck::DEFAULT_DUCK_FACTOR) }))
            }
            "create_session" => {
                let (project, note) = talk_project(s, args)?;
                let res = sessions::create(s, need(args, "prompt")?, None, project.clone()).await.map_err(e)?;
                Ok(json!({ "ok": true, "session": res["session"]["id"], "project": project, "note": note }))
            }
            "stop_session" => {
                let id = need(args, "id")?;
                sessions::stop(s, &id);
                Ok(json!({ "ok": true, "stopped": id }))
            }
            "close_session" => {
                let id = need(args, "id")?;
                sessions::close(s, &id);
                Ok(json!({ "ok": true, "closed": id }))
            }
            "create_goal" => {
                let (project, note) = talk_project(s, args)?;
                let res = goals::create(s, project.as_deref(), &need(args, "title")?, &text(args, "done_when"), "", None)
                    .map_err(e)?;
                Ok(json!({ "ok": true, "goal": res["goal"]["id"], "project": project, "note": note }))
            }
            "focus_project" => {
                let p = match sessions::resolve_project(s, &need(args, "project")?, false)? {
                    sessions::ProjectPick::Existing(p) | sessions::ProjectPick::New(p) => p,
                };
                super::talking::set_focused_project(Some(&p));
                emit(s, json!({ "type": "focus_project", "project": p }));
                Ok(json!({ "ok": true, "focused": p }))
            }
            "answer_approval" => {
                let id = need(args, "id")?;
                let allow = args["allow"].as_bool().ok_or("allow is required")?;
                let answers = approval_answers(&args["answers"]);
                approvals::answer(s, &id, allow, answers, opt_text(args, "message")).map_err(e)?;
                Ok(json!({ "ok": true, "id": id, "allow": allow }))
            }
            "screen_context" => {
                let ctx = tokio::task::spawn_blocking(screen::capture_context)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(serde_json::to_value(ctx).unwrap_or_else(|_| json!({})))
            }
            "guide_show" => {
                let step_key = need(args, "step_key")?;
                let caption = need(args, "caption")?;
                let detail = text(args, "detail");
                let rect = screen::Rect {
                    x: args["x"].as_i64().ok_or("x is required")? as i32,
                    y: args["y"].as_i64().ok_or("y is required")? as i32,
                    width: args["width"].as_i64().unwrap_or(120).max(16) as i32,
                    height: args["height"].as_i64().unwrap_or(40).max(16) as i32,
                };
                let step = args["step"].as_u64().unwrap_or(1) as usize;
                let total = args["total"].as_u64().unwrap_or(1) as usize;
                let force = args["force"].as_bool().unwrap_or(false);
                let g = guide::show(s, &step_key, &caption, &detail, rect, step, total, force);
                Ok(serde_json::to_value(g).unwrap_or_else(|_| json!({ "ok": true })))
            }
            "guide_clear" => {
                guide::clear(s);
                Ok(json!({ "ok": true }))
            }
            "voice_routine" => match text(args, "action").as_str() {
                "save_recent" => {
                    let name = need(args, "name")?;
                    let r = routines::save_recent(s, &name)?;
                    Ok(serde_json::to_value(r).unwrap_or_else(|_| json!({ "ok": true })))
                }
                "run" => {
                    let name = need(args, "name")?;
                    Box::pin(routines::run(s, &name)).await
                }
                "list" => {
                    let list = routines::list(s)?;
                    Ok(serde_json::to_value(list).unwrap_or_else(|_| json!([])))
                }
                "delete" => {
                    let name = need(args, "name")?;
                    let deleted = routines::delete(s, &name)?;
                    Ok(json!({ "ok": true, "deleted": deleted }))
                }
                other => Err(format!("Unsupported voice_routine action: {other}")),
            },
            "calculate" => {
                let expr = need(args, "expression")?;
                let val = calc::eval_expr(&expr)?;
                let formatted = calc::format_number(val);
                Ok(json!({ "expression": expr, "result": formatted, "numeric": val }))
            }
            "memory_save" => {
                let (key, content) = (need(args, "key")?, need(args, "content")?);
                let (project, session) = (opt_text(args, "project"), opt_text(args, "session"));
                let now = chrono::Utc::now().to_rfc3339();
                let mem = {
                    let c = s.db.lock().unwrap();
                    db::upsert_memory(&c, &key, &content, &text(args, "kind"), project.as_deref(), session.as_deref(), &now)
                        .map_err(|e| e.to_string())?
                };
                emit(s, json!({ "type": "memories_changed", "what": "memory", "action": "save", "key": mem.key, "project": mem.project }));
                Ok(json!({ "ok": true, "memory": mem }))
            }
            "memory_delete" => {
                let project = opt_text(args, "project");
                let deleted = {
                    let c = s.db.lock().unwrap();
                    match (args["id"].as_i64(), opt_text(args, "key")) {
                        (Some(id), _) => db::delete_memory(&c, id),
                        (None, Some(key)) => db::delete_memory_by_key(&c, &key, project.as_deref()),
                        (None, None) => return Err("id or key is required".into()),
                    }
                    .map_err(|e| e.to_string())?
                };
                if deleted {
                    emit(s, json!({ "type": "memories_changed", "what": "memory", "action": "delete", "project": project }));
                }
                Ok(json!({ "ok": true, "deleted": deleted }))
            }
            "memory_list" => {
                let c = s.db.lock().unwrap();
                let list = db::list_memories(&c, opt_text(args, "project").as_deref()).map_err(|e| e.to_string())?;
                Ok(json!({ "memories": list }))
            }
            "skill_save" => {
                let skill =
                    learned_skills::save_learned_skill(&s.ws, &need(args, "name")?, &need(args, "description")?, &need(args, "body")?)
                        .map_err(e)?;
                emit(s, json!({ "type": "memories_changed", "what": "skill", "action": "save", "name": skill.name }));
                Ok(json!({ "ok": true, "skill": skill }))
            }
            "skill_delete" => {
                let name = need(args, "name")?;
                let deleted = learned_skills::delete_learned_skill(&s.ws, &name).map_err(e)?;
                if deleted {
                    emit(s, json!({ "type": "memories_changed", "what": "skill", "action": "delete", "name": name }));
                }
                Ok(json!({ "ok": true, "deleted": deleted }))
            }
            _ => Err(format!("Unknown tool: {name}")),
        };
    }
    if audience == Audience::Talk {
        if let Some(res) = plugins::run_mcp_tool(&s.ws, name, args).await {
            return res;
        }
    }
    Err(format!("Unknown tool: {name}"))
}

/// `answer_approval`'s `answers` list as the `{question: answer}` map AskUserQuestion takes (a map passes through).
fn approval_answers(v: &Value) -> Option<Value> {
    let map: serde_json::Map<String, Value> = match v {
        Value::Array(items) => items
            .iter()
            .filter_map(|it| Some((it["question"].as_str()?.to_string(), json!(it["answer"].as_str()?))))
            .collect(),
        Value::Object(m) => m.clone(),
        _ => return None,
    };
    (!map.is_empty()).then_some(Value::Object(map))
}

/// A tool result as model-facing text, capped so a chatty script can't flood the context.
pub fn result_text(res: &Result<Value, String>) -> String {
    let t = match res {
        Ok(Value::String(s)) => s.clone(),
        Ok(v) => v.to_string(),
        Err(e) => format!("Error: {e}"),
    };
    if t.chars().count() > 6000 {
        let mut cut: String = t.chars().take(6000).collect();
        cut.push_str("… (truncated)");
        cut
    } else {
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn talk_only_tools_stay_out_of_the_agent_list() {
        let agent: Vec<_> = BUILTINS.iter().filter(|b| !b.talk_only).map(|b| b.name).collect();
        assert!(agent.contains(&"clock_action") && !agent.contains(&"create_session"));
        for b in BUILTINS {
            let sch = (b.schema)();
            assert_eq!(sch["type"], "object", "{}", b.name);
            assert!(sch["properties"].as_object().is_some_and(|p| !p.is_empty()), "{} needs properties (Gemini)", b.name);
        }
        assert_eq!(Audience::from_query(Some("talk")), Audience::Talk);
        assert_eq!(Audience::from_query(None), Audience::Agent);
    }

    #[test]
    fn approval_answers_become_the_question_map() {
        let list = json!([{ "question": "Which db?", "answer": "Postgres" }, { "question": "x" }]);
        assert_eq!(approval_answers(&list), Some(json!({ "Which db?": "Postgres" })));
        assert_eq!(approval_answers(&json!({ "Which db?": "SQLite" })), Some(json!({ "Which db?": "SQLite" })));
        assert_eq!(approval_answers(&json!([])), None);
        assert_eq!(approval_answers(&Value::Null), None);
    }

    fn state() -> AppState {
        let ws = std::env::temp_dir().join(format!("relie-tools-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        AppState {
            ws, db: std::sync::Arc::new(std::sync::Mutex::new(rusqlite::Connection::open_in_memory().unwrap())),
            procs: Default::default(), events: tokio::sync::broadcast::channel(8).0, sse: Default::default(), mcp: Default::default(), port: 0,
            token: "t".into(), settings: Default::default(), approvals: Default::default(), queues: Default::default(), activity: Default::default(),
        }
    }

    #[tokio::test]
    async fn memory_and_skill_tools_persist_and_announce_changes() {
        let mut s = state();
        s.ws = s.ws.join("mem-skill");
        std::fs::create_dir_all(&s.ws).unwrap();
        db::ensure_memories_table(&s.db.lock().unwrap()).unwrap();
        let mut rx = s.events.subscribe();
        let names: Vec<_> = list(&s, Audience::Agent).into_iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        for n in ["memory_save", "memory_delete", "memory_list", "skill_save", "skill_delete"] {
            assert!(names.contains(&n.to_string()), "{n} must reach agents");
        }
        let changed = |rx: &mut tokio::sync::broadcast::Receiver<String>| {
            let v: Value = serde_json::from_str(&rx.try_recv().expect("an event")).unwrap();
            assert_eq!(v["type"], "memories_changed");
            v
        };

        assert_eq!(call(&s, Audience::Agent, "memory_save", &json!({ "key": "editor" })).await.unwrap_err(), "content is required");
        let saved = call(&s, Audience::Agent, "memory_save", &json!({ "key": "editor", "content": "neovim", "project": "Relie" }))
            .await
            .unwrap();
        assert_eq!(saved["memory"]["content"], "neovim");
        assert_eq!(changed(&mut rx)["what"], "memory");
        call(&s, Audience::Agent, "memory_save", &json!({ "key": "tz", "content": "UTC-5" })).await.unwrap();
        changed(&mut rx);
        let listed = call(&s, Audience::Agent, "memory_list", &json!({ "project": "Relie" })).await.unwrap();
        assert_eq!(listed["memories"].as_array().unwrap().len(), 2);

        let gone = call(&s, Audience::Agent, "memory_delete", &json!({ "key": "editor", "project": "Relie" })).await.unwrap();
        assert_eq!(gone["deleted"], true);
        changed(&mut rx);
        let id = call(&s, Audience::Agent, "memory_list", &json!({})).await.unwrap()["memories"][0]["id"].as_i64().unwrap();
        assert_eq!(call(&s, Audience::Agent, "memory_delete", &json!({ "id": id })).await.unwrap()["deleted"], true);
        changed(&mut rx);
        assert_eq!(call(&s, Audience::Agent, "memory_delete", &json!({ "id": id })).await.unwrap()["deleted"], false);
        assert!(rx.try_recv().is_err(), "no event when nothing was deleted");
        assert!(call(&s, Audience::Agent, "memory_delete", &json!({})).await.is_err());

        let sk = call(&s, Audience::Agent, "skill_save", &json!({ "name": "Fix Lock", "description": "Resolve lockfiles", "body": "Run it." }))
            .await
            .unwrap();
        assert_eq!(sk["skill"]["name"], "fix-lock");
        assert!(s.ws.join("learned-skills/fix-lock/SKILL.md").is_file());
        assert_eq!(changed(&mut rx)["what"], "skill");
        assert_eq!(call(&s, Audience::Agent, "skill_delete", &json!({ "name": "Fix Lock" })).await.unwrap()["deleted"], true);
        changed(&mut rx);
        assert!(!s.ws.join("learned-skills/fix-lock").exists());
        let _ = std::fs::remove_dir_all(&s.ws);
    }

    #[tokio::test]
    async fn plugins_and_voice_actions_reach_the_talking_agent_only() {
        let s = state();
        let names = |a| list(&s, a).into_iter().map(|t| t["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let (agent, talk) = (names(Audience::Agent), names(Audience::Talk));
        assert!(agent.iter().all(|n| !n.starts_with("plugin_")) && !agent.contains(&"create_session".to_string()));
        assert!(talk.contains(&"plugin_discover".to_string()) && talk.contains(&"plugin_run".to_string()) && talk.contains(&"create_session".to_string()));
        assert!(talk.iter().filter(|n| n.starts_with("plugin_")).count() == 2);
        for n in ["plugin_discover", "plugin_run", "plugin_music", "create_session", "focus_project"] {
            assert!(call(&s, Audience::Agent, n, &json!({})).await.unwrap_err().starts_with("Unknown tool"), "{n}");
        }
        assert_eq!(call(&s, Audience::Talk, "create_session", &json!({})).await.unwrap_err(), "prompt is required");
        let out = call(&s, Audience::Talk, "plugin_run", &json!({ "name": "music", "args": ["status"] })).await.unwrap();
        assert!(out.to_string().contains("exit"), "{out}");
        let legacy = call(&s, Audience::Talk, "plugin_music", &json!({ "args": ["status"] })).await.unwrap();
        assert!(legacy.to_string().contains("exit"), "{legacy}");
    }
}
