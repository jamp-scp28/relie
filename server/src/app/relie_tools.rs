//! Relie's tools, defined once: what an agent (over the `relie-backend` MCP) or the Talking Agent (over MCP on
//! the claude/agy CLIs, or native function calling on the Gemini/Groq/OpenAI/Anthropic APIs) can do in Relie.
//! Callers never define tools themselves: the MCP endpoint and the talking tool loop are thin adapters over
//! `list` and `call`.
//!
//! Audiences:
//! Built-ins are one tool per domain with an `action` enum (`session`, `memory`, `skill`, `guide`, ...); the old flat
//! names (`memory_save`, `list_sessions`, ...) still resolve through `LEGACY`.
//!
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
    schema: fn(Audience) -> Value,
}

/// Actions of the action-enum domain tools: `(tool, action, talk_only)`. One tool per domain, with an `action`
/// enum (the pattern `clock_action` started), keeps the eager schema cost per turn low: agents see 7 tools, not 13.
const ACTIONS: &[(&str, &str, bool)] = &[
    ("session", "list", false),
    ("session", "focus", false),
    ("session", "send", false),
    ("session", "create", true),
    ("session", "stop", true),
    ("session", "close", true),
    ("session", "answer", true),
    ("project", "focus", true),
    ("project", "create_goal", true),
    ("memory", "save", false),
    ("memory", "list", false),
    ("memory", "delete", false),
    ("skill", "save", false),
    ("skill", "delete", false),
    ("guide", "show", false),
    ("guide", "clear", false),
];

/// Pre-consolidation flat tool names, still callable (reflex, saved voice routines, older prompts and skills):
/// `(old name, tool, action)`.
const LEGACY: &[(&str, &str, &str)] = &[
    ("list_sessions", "session", "list"),
    ("focus_session", "session", "focus"),
    ("send_to_session", "session", "send"),
    ("create_session", "session", "create"),
    ("stop_session", "session", "stop"),
    ("close_session", "session", "close"),
    ("answer_approval", "session", "answer"),
    ("focus_project", "project", "focus"),
    ("create_goal", "project", "create_goal"),
    ("memory_save", "memory", "save"),
    ("memory_list", "memory", "list"),
    ("memory_delete", "memory", "delete"),
    ("skill_save", "skill", "save"),
    ("skill_delete", "skill", "delete"),
    ("guide_show", "guide", "show"),
    ("guide_clear", "guide", "clear"),
];

fn actions(tool: &str, audience: Audience) -> Vec<&'static str> {
    ACTIONS
        .iter()
        .filter(|(t, _, talk_only)| *t == tool && (audience == Audience::Talk || !talk_only))
        .map(|(_, a, _)| *a)
        .collect()
}

fn action_allowed(tool: &str, action: &str, audience: Audience) -> bool {
    actions(tool, audience).contains(&action)
}

/// `{type: object, properties, required}` with an `action` enum of what `audience` may do on `tool`.
fn action_schema(tool: &str, audience: Audience, mut props: serde_json::Map<String, Value>) -> Value {
    props.insert("action".into(), json!({ "type": "string", "enum": actions(tool, audience) }));
    json!({ "type": "object", "properties": props, "required": ["action"] })
}

fn props(v: Value) -> serde_json::Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => serde_json::Map::new(),
    }
}

const NEW_PROJECT_HINT: &str = "Only true when the user explicitly asked to create a NEW project (\"create new project X\"). \
Otherwise the name must match an existing project; close misspellings are matched automatically.";

const BUILTINS: &[Builtin] = &[
    Builtin {
        name: "session",
        talk_only: false,
        description: "Relie agent sessions. list: sessions (id, status, project, goal, prompt), open ones unless include_closed. \
focus: show session `id` in the Relie UI. send: send `message` to session `id` (resumes it if idle, queued if busy).",
        schema: |a| {
            let mut p = props(json!({
                "id": { "type": "string", "description": "Session ID (sess-...)." },
                "message": { "type": "string" },
                "include_closed": { "type": "boolean" },
                "query": { "type": "string", "description": "list: search filter." }
            }));
            if a == Audience::Talk {
                p.extend(props(json!({
                    "id": { "type": "string", "description": "Session ID (sess-...), or the approval ID (ap-...) for answer." },
                    "prompt": { "type": "string", "description": "create: what the new agent should do." },
                    "project": { "type": "string", "description": "create: optional existing project to file it under." },
                    "new_project": { "type": "boolean", "description": NEW_PROJECT_HINT },
                    "allow": { "type": "boolean", "description": "answer: allow or deny the pending approval." },
                    "answers": { "type": "array", "description": "answer, AskUserQuestion only (allow it): one entry per question.",
                        "items": { "type": "object", "properties": {
                            "question": { "type": "string", "description": "The exact question text." },
                            "answer": { "type": "string", "description": "The chosen option's label, or the user's own words." }
                        }, "required": ["question", "answer"] } }
                })));
                p.insert("message".into(), json!({ "type": "string", "description": "send: prompt text. answer: optional note for the agent." }));
            }
            action_schema("session", a, p)
        },
    },
    Builtin {
        name: "project",
        talk_only: true,
        description: "Relie projects. focus: show `project` in the Relie UI. create_goal: create a goal titled `title` \
(optionally in `project`, with `done_when`).",
        schema: |a| {
            action_schema("project", a, props(json!({
                "project": { "type": "string", "description": "Existing project name (create_goal: optional)." },
                "new_project": { "type": "boolean", "description": NEW_PROJECT_HINT },
                "title": { "type": "string", "description": "create_goal: goal title." },
                "done_when": { "type": "string", "description": "create_goal: optional definition of done." }
            })))
        },
    },
    Builtin {
        name: "clock_action",
        talk_only: false,
        description: "Inspect or drive the Relie Work Clock: status, in (clock in), out (clock out), pause, back (end the pause), \
snooze (push the next pause), skip (skip this pause).",
        schema: |_| {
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
        schema: |_| {
            json!({ "type": "object", "properties": {
                "active": { "type": "boolean", "description": "true to duck other apps, false to restore." },
                "factor": { "type": "number", "description": "Volume multiplier when ducking (default 0.10)." }
            }, "required": ["active"] })
        },
    },
    Builtin {
        name: "screen_context",
        talk_only: false,
        description: "Inspect the current Windows foreground window, process name, cursor position, and visible control rects (privacy denylist enforced).",
        schema: |_| json!({ "type": "object", "properties": {
            "include_controls": { "type": "boolean", "description": "Include visible child controls (default true)." }
        } }),
    },
    Builtin {
        name: "guide",
        talk_only: false,
        description: "On-screen walkthrough overlay. show: click-through highlight of rect x/y/width/height with `caption`, \
fading guidance per `step_key` (full lasso -> ring hint -> solo). clear: remove the active highlight.",
        schema: |a| {
            action_schema("guide", a, props(json!({
                "step_key": { "type": "string", "description": "e.g. 'excel:export'." },
                "caption": { "type": "string" },
                "detail": { "type": "string" },
                "x": { "type": "integer" },
                "y": { "type": "integer" },
                "width": { "type": "integer" },
                "height": { "type": "integer" },
                "step": { "type": "integer" },
                "total": { "type": "integer" },
                "force": { "type": "boolean" },
                "reason": { "type": "string" }
            })))
        },
    },
    Builtin {
        name: "voice_routine",
        talk_only: true,
        description: "Save, run, list, or delete deterministic voice routines (macros).",
        schema: |_| {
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
        schema: |_| {
            json!({ "type": "object", "properties": {
                "expression": { "type": "string", "description": "Arithmetic expression, e.g. '2423 * 2342' or '(150 + 45) / 3'." }
            }, "required": ["expression"] })
        },
    },
    Builtin {
        name: "memory",
        talk_only: false,
        description: "Durable memories across sessions. save: `content` under `key` (same key + project updates it). \
list: a project's memories plus global ones, or all. delete: by `id`, or by `key` + its project.",
        schema: |a| {
            action_schema("memory", a, props(json!({
                "key": { "type": "string", "description": "Short stable name, e.g. 'deploy-target'." },
                "content": { "type": "string", "description": "The fact, one or two sentences." },
                "kind": { "type": "string", "description": "memory (default), preference, decision or fact." },
                "project": { "type": "string", "description": "Project scope; omit for global." },
                "session": { "type": "string", "description": "Source session ID (sess-...)." },
                "id": { "type": "integer" }
            })))
        },
    },
    Builtin {
        name: "skill",
        talk_only: false,
        description: "Learned skills: reusable how-tos later agents see in their briefing (learned-skills/<slug>/SKILL.md). \
save: create or update `name` with `description` and `body`. delete: remove `name`.",
        schema: |a| {
            action_schema("skill", a, props(json!({
                "name": { "type": "string", "description": "Skill name (or its slug); slugified for the folder." },
                "description": { "type": "string", "description": "save: one line, when to use this skill." },
                "body": { "type": "string", "description": "save: Markdown instructions (the steps)." }
            })))
        },
    },
];

/// Talk-audience quick-access tools kept flat on `tools/list` for zero extra round-trip latency.
/// Add or remove built-in names here to tune which tools Talk can invoke in one hop vs. via `search` + `execute`.
pub const TALK_QUICK_DRAW: &[&str] = &[
    "session",
    "clock_action",
    "duck_audio",
    "calculate",
    "project",
];

/// Built-in catalog entries visible to `audience`: `(name, description, inputSchema)`.
pub(crate) fn builtin_entries(audience: Audience) -> Vec<(&'static str, &'static str, Value)> {
    BUILTINS
        .iter()
        .filter(|b| audience == Audience::Talk || !b.talk_only)
        .map(|b| (b.name, b.description, (b.schema)(audience)))
        .collect()
}

/// True if `name` matches any built-in tool or legacy alias.
pub(crate) fn is_known_builtin(name: &str) -> bool {
    BUILTINS.iter().any(|b| b.name.eq_ignore_ascii_case(name))
        || LEGACY.iter().any(|(old, _, _)| old.eq_ignore_ascii_case(name))
}

/// Tool definitions in MCP `tools/list` form: `{name, description, inputSchema}`.
/// - `Agent`: pure 2-tool catalog surface (`search`, `execute`) — O(1) and KV-cache safe.
/// - `Talk`: hybrid `TALK_QUICK_DRAW` flat tools + `search` / `execute`.
pub fn list(_s: &AppState, audience: Audience) -> Vec<Value> {
    let mut out: Vec<Value> = match audience {
        Audience::Agent => Vec::new(),
        Audience::Talk => BUILTINS
            .iter()
            .filter(|b| TALK_QUICK_DRAW.contains(&b.name))
            .map(|b| json!({ "name": b.name, "description": b.description, "inputSchema": (b.schema)(audience) }))
            .collect(),
    };
    out.extend(super::tool_catalog::tools());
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

/// A call as `(tool, args)` in the current form: a legacy flat name becomes its domain tool with `action` set.
pub fn canonical(name: &str, args: &Value) -> (String, Value) {
    match LEGACY.iter().find(|(old, _, _)| *old == name) {
        Some((_, tool, action)) => {
            let mut a = match args {
                Value::Object(m) => m.clone(),
                _ => serde_json::Map::new(),
            };
            a.insert("action".into(), json!(action));
            (tool.to_string(), Value::Object(a))
        }
        None => (name.to_string(), args.clone()),
    }
}

/// Runs one tool and records it for voice routine capture. `Err` is a message for the model, not a crash.
pub async fn call(s: &AppState, audience: Audience, name: &str, args: &Value) -> Result<Value, String> {
    call_with_session(s, audience, None, name, args).await
}

/// Session-aware variant of `call`: passes `session_id` to tool catalog `[locked]` approval gates.
pub async fn call_with_session(
    s: &AppState,
    audience: Audience,
    session_id: Option<&str>,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let res = call_raw_with_session(s, audience, session_id, name, args).await;
    if res.is_ok() {
        let (tool, args) = canonical(name, args);
        routines::record_step(&tool, &args);
    }
    res
}

/// Runs one tool without recording it into the recent-steps macro buffer (used by routine replay and reflex).
pub async fn call_raw(s: &AppState, audience: Audience, name: &str, args: &Value) -> Result<Value, String> {
    call_raw_with_session(s, audience, None, name, args).await
}

/// Session-aware variant of `call_raw`. Handles `search` / `execute` (tool catalog), built-ins, legacy aliases,
/// and (for `Talk`) backward-compatible `plugin_*` calls.
pub async fn call_raw_with_session(
    s: &AppState,
    audience: Audience,
    session_id: Option<&str>,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    if name == "search" {
        return super::tool_catalog::search(s, audience, session_id, args).await;
    }
    if name == "execute" {
        return super::tool_catalog::execute(s, audience, session_id, args).await;
    }
    call_builtin_or_legacy(s, audience, name, args).await
}

/// Direct built-in dispatch (called by `tool_catalog::execute` and direct/legacy tool calls).
pub(crate) async fn call_builtin_raw(s: &AppState, audience: Audience, name: &str, args: &Value) -> Result<Value, String> {
    call_builtin_or_legacy(s, audience, name, args).await
}

async fn call_builtin_or_legacy(s: &AppState, audience: Audience, name: &str, args: &Value) -> Result<Value, String> {
    let (tool, canon) = canonical(name, args);
    let args = &canon;
    let Some(b) = BUILTINS.iter().find(|b| b.name == tool) else {
        if audience == Audience::Talk {
            if let Some(res) = plugins::run_mcp_tool(&s.ws, name, args).await {
                return res;
            }
        }
        return Err(format!("Unknown tool: {name}"));
    };
    if b.talk_only && audience != Audience::Talk {
        return Err(format!("Unknown tool: {name}"));
    }
    let action = text(args, "action");
    if ACTIONS.iter().any(|(t, _, _)| *t == tool) && !action_allowed(&tool, &action, audience) {
        return Err(if tool != name {
            format!("Unknown tool: {name}")
        } else {
            format!("Unsupported {tool} action: {action:?} (use one of {})", actions(&tool, audience).join(", "))
        });
    }
    let e = |e: super::Error| e.to_string();
    match (tool.as_str(), action.as_str()) {
        ("session", "list") => {
            sessions::list(s, args["include_closed"].as_bool().unwrap_or(false), args["query"].as_str()).map_err(e)
        }
        ("session", "focus") => {
            let id = need(args, "id")?;
            emit(s, json!({ "type": "focus_session", "session": id }));
            Ok(json!({ "ok": true, "focused": id }))
        }
        ("session", "send") => {
            let (id, msg) = (need(args, "id")?, need(args, "message")?);
            sessions::send(s, &id, msg, None, Some(true)).await.map_err(e)
        }
        ("session", "create") => {
            let (project, note) = talk_project(s, args)?;
            let res = sessions::create(s, need(args, "prompt")?, None, project.clone()).await.map_err(e)?;
            Ok(json!({ "ok": true, "session": res["session"]["id"], "project": project, "note": note }))
        }
        ("session", "stop") => {
            let id = need(args, "id")?;
            sessions::stop(s, &id);
            Ok(json!({ "ok": true, "stopped": id }))
        }
        ("session", "close") => {
            let id = need(args, "id")?;
            sessions::close(s, &id);
            Ok(json!({ "ok": true, "closed": id }))
        }
        ("session", "answer") => {
            let id = need(args, "id")?;
            let allow = args["allow"].as_bool().ok_or("allow is required")?;
            let answers = approval_answers(&args["answers"]);
            approvals::answer(s, &id, allow, answers, opt_text(args, "message")).map_err(e)?;
            Ok(json!({ "ok": true, "id": id, "allow": allow }))
        }
        ("project", "create_goal") => {
            let (project, note) = talk_project(s, args)?;
            let res = goals::create(s, project.as_deref(), &need(args, "title")?, &text(args, "done_when"), "", None).map_err(e)?;
            Ok(json!({ "ok": true, "goal": res["goal"]["id"], "project": project, "note": note }))
        }
        ("project", "focus") => {
            let p = match sessions::resolve_project(s, &need(args, "project")?, false)? {
                sessions::ProjectPick::Existing(p) | sessions::ProjectPick::New(p) => p,
            };
            super::talking::set_focused_project(Some(&p));
            emit(s, json!({ "type": "focus_project", "project": p }));
            Ok(json!({ "ok": true, "focused": p }))
        }
        ("clock_action", _) => match action.as_str() {
            "" | "status" => Ok(clock::get(s)),
            action => clock::apply(s, action, &text(args, "note"), args["minutes"].as_i64()).map_err(e),
        },
        ("duck_audio", _) => {
            let active = args["active"].as_bool().unwrap_or(false);
            let factor = args["factor"].as_f64().map(|f| f as f32);
            crate::infra::audio_duck::set_ducked(active, factor)
                .await
                .map(|_| json!({ "ok": true, "active": active, "factor": factor.unwrap_or(crate::infra::audio_duck::DEFAULT_DUCK_FACTOR) }))
        }
        ("screen_context", _) => {
            let ctx = tokio::task::spawn_blocking(screen::capture_context).await.map_err(|e| e.to_string())?;
            Ok(serde_json::to_value(ctx).unwrap_or_else(|_| json!({})))
        }
        ("guide", "show") => {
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
        ("guide", "clear") => {
            guide::clear(s);
            Ok(json!({ "ok": true }))
        }
        ("voice_routine", _) => match action.as_str() {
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
        ("calculate", _) => {
            let expr = need(args, "expression")?;
            let val = calc::eval_expr(&expr)?;
            let formatted = calc::format_number(val);
            Ok(json!({ "expression": expr, "result": formatted, "numeric": val }))
        }
        ("memory", "save") => {
            let (key, content) = (need(args, "key")?, need(args, "content")?);
            let (project, session) = (opt_text(args, "project"), opt_text(args, "session"));
            let now = chrono::Utc::now().to_rfc3339();
            let mem = {
                let c = s.db.lock();
                db::upsert_memory(&c, &key, &content, &text(args, "kind"), project.as_deref(), session.as_deref(), &now)
                    .map_err(|e| e.to_string())?
            };
            emit(s, json!({ "type": "memories_changed", "what": "memory", "action": "save", "key": mem.key, "project": mem.project }));
            Ok(json!({ "ok": true, "memory": mem }))
        }
        ("memory", "delete") => {
            let project = opt_text(args, "project");
            let deleted = {
                let c = s.db.lock();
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
        ("memory", "list") => {
            let c = s.db.lock();
            let list = db::list_memories(&c, opt_text(args, "project").as_deref()).map_err(|e| e.to_string())?;
            Ok(json!({ "memories": list }))
        }
        ("skill", "save") => {
            let skill = learned_skills::save_learned_skill(&s.ws, &need(args, "name")?, &need(args, "description")?, &need(args, "body")?)
                .map_err(e)?;
            emit(s, json!({ "type": "memories_changed", "what": "skill", "action": "save", "name": skill.name }));
            Ok(json!({ "ok": true, "skill": skill }))
        }
        ("skill", "delete") => {
            let name = need(args, "name")?;
            let deleted = learned_skills::delete_learned_skill(&s.ws, &name).map_err(e)?;
            if deleted {
                emit(s, json!({ "type": "memories_changed", "what": "skill", "action": "delete", "name": name }));
            }
            Ok(json!({ "ok": true, "deleted": deleted }))
        }
        _ => Err(format!("Unknown tool: {name}")),
    }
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
        assert_eq!(agent, ["session", "clock_action", "duck_audio", "screen_context", "guide", "memory", "skill"]);
        assert_eq!(BUILTINS.len(), 10);
        for b in BUILTINS {
            for a in [Audience::Agent, Audience::Talk] {
                let sch = (b.schema)(a);
                assert_eq!(sch["type"], "object", "{}", b.name);
                assert!(sch["properties"].as_object().is_some_and(|p| !p.is_empty()), "{} needs properties (Gemini)", b.name);
            }
        }
        let session = |a| (BUILTINS[0].schema)(a)["properties"]["action"]["enum"].clone();
        assert_eq!(session(Audience::Agent), json!(["list", "focus", "send"]));
        assert_eq!(session(Audience::Talk), json!(["list", "focus", "send", "create", "stop", "close", "answer"]));
        assert!((BUILTINS[0].schema)(Audience::Agent)["properties"].get("prompt").is_none(), "talk-only params stay out");
        for (old, tool, action) in LEGACY {
            assert!(ACTIONS.contains(&(tool, action, ACTIONS.iter().find(|x| x.0 == *tool && x.1 == *action).unwrap().2)), "{old}");
            assert_eq!(canonical(old, &json!({ "id": "x" })), (tool.to_string(), json!({ "id": "x", "action": action })));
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
            ws, db: std::sync::Arc::new(parking_lot::Mutex::new(rusqlite::Connection::open_in_memory().unwrap())),
            procs: Default::default(), events: tokio::sync::broadcast::channel(8).0, sse: Default::default(), mcp: Default::default(), port: 0,
            token: "t".into(), agent_token: "agent-t".into(), talk_token: "talk-t".into(), session_tokens: Default::default(), settings: Default::default(), approvals: Default::default(), queues: Default::default(), activity: Default::default(),
        }
    }

    #[tokio::test]
    async fn memory_and_skill_tools_persist_and_announce_changes() {
        let mut s = state();
        s.ws = s.ws.join("mem-skill");
        std::fs::create_dir_all(&s.ws).unwrap();
        db::ensure_memories_table(&s.db.lock()).unwrap();
        let mut rx = s.events.subscribe();
        let names: Vec<_> = list(&s, Audience::Agent).into_iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        assert_eq!(names, ["search", "execute"], "Agent exposes pure 2-tool catalog surface");
        let mat_mem = call(&s, Audience::Agent, "search", &json!({ "name": "builtin:memory" })).await.unwrap();
        assert_eq!(mat_mem["target"], "builtin:memory");
        let mat_skill = call(&s, Audience::Agent, "search", &json!({ "name": "builtin:skill" })).await.unwrap();
        assert_eq!(mat_skill["target"], "builtin:skill");
        assert!(call(&s, Audience::Agent, "memory", &json!({ "action": "nope" })).await.unwrap_err().starts_with("Unsupported memory action"));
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
        let listed = call(&s, Audience::Agent, "memory", &json!({ "action": "list", "project": "Relie" })).await.unwrap();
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

        let sk = call(&s, Audience::Agent, "skill", &json!({ "action": "save", "name": "Fix Lock", "description": "Resolve lockfiles", "body": "Run it." }))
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
        assert_eq!(agent, ["search", "execute"]);
        assert_eq!(talk, ["session", "project", "clock_action", "duck_audio", "calculate", "search", "execute"]);
        for n in ["plugin_discover", "plugin_run", "plugin_music", "create_session", "focus_project", "project", "calculate"] {
            assert!(call(&s, Audience::Agent, n, &json!({})).await.unwrap_err().starts_with("Unknown tool"), "{n}");
        }
        let denied = call(&s, Audience::Agent, "session", &json!({ "action": "create", "prompt": "x" })).await.unwrap_err();
        assert!(denied.starts_with("Unsupported session action"), "{denied}");
        assert_eq!(call(&s, Audience::Talk, "create_session", &json!({})).await.unwrap_err(), "prompt is required");
        assert_eq!(call(&s, Audience::Talk, "session", &json!({ "action": "create" })).await.unwrap_err(), "prompt is required");
        // `music status` exits 1 on headless CI runners without Apple Music installed, which returns
        // `Err(json_with_exitCode)`; either way, the plugin was dispatched rather than rejected as unknown.
        let call_text = |res: Result<Value, String>| match res {
            Ok(v) => v.to_string(),
            Err(e) => e,
        };
        let out = call_text(call(&s, Audience::Talk, "execute", &json!({ "target": "plugin:music", "cli_args": ["status"] })).await);
        assert!(out.contains("exit"), "{out}");
        let legacy_run = call_text(call(&s, Audience::Talk, "plugin_run", &json!({ "name": "music", "args": ["status"] })).await);
        assert!(legacy_run.contains("exit"), "{legacy_run}");
        let legacy = call_text(call(&s, Audience::Talk, "plugin_music", &json!({ "args": ["status"] })).await);
        assert!(legacy.contains("exit"), "{legacy}");
    }
}
