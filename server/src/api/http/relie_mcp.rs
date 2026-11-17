//! Relie Backend MCP endpoint: exposes Relie's session, work-clock, and audio-ducking
//! capabilities to ACP agents over minimal streamable HTTP (JSON-RPC 2.0 over POST).
//! It also exposes every open plugin tool (music, jira-api...) as `plugin_<name>`, read fresh from the plugin
//! folders on each tools/list, so a new plugin shows up without changes here.
use crate::app::{clock, emit, sessions, AppState};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

pub async fn mcp(State(s): State<AppState>, Json(req): Json<Value>) -> Response {
    let id = req["id"].clone();
    let result = match req["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion": req["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "relie-backend", "version": env!("CARGO_PKG_VERSION") },
        }),
        Some("ping") => json!({}),
        Some("tools/list") => {
            let mut tools = match tools_schema() {
                Value::Array(t) => t,
                _ => Vec::new(),
            };
            tools.extend(crate::app::plugins::mcp_tools(&s.ws));
            json!({ "tools": tools })
        }
        Some("tools/call") => {
            let name = req["params"]["name"].as_str().unwrap_or("");
            let args = &req["params"]["arguments"];
            call_tool(&s, name, args).await
        }
        _ if id.is_null() => return StatusCode::ACCEPTED.into_response(),
        _ => {
            return Json(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "Method not found" }
            }))
            .into_response();
        }
    };
    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

fn tools_schema() -> Value {
    json!([
        {
            "name": "list_sessions",
            "description": "List active/open Relie agent sessions (id, status, project, goal, prompt).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_closed": { "type": "boolean", "description": "Include closed sessions (default false)." },
                    "query": { "type": "string", "description": "Optional search filter." }
                }
            }
        },
        {
            "name": "focus_session",
            "description": "Switch the Relie Desktop UI to focus a specific session by ID.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Session ID to focus in the UI." }
                },
                "required": ["id"]
            }
        },
        {
            "name": "send_to_session",
            "description": "Send or queue a prompt message to an existing Relie session (resuming it if idle).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Target session ID." },
                    "message": { "type": "string", "description": "Prompt text to send." }
                },
                "required": ["id", "message"]
            }
        },
        {
            "name": "clock_action",
            "description": "Control or inspect the Relie Work Clock (start, pause, resume, stop, or status).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["status", "start", "pause", "resume", "stop"],
                        "description": "Work clock action."
                    },
                    "note": { "type": "string", "description": "Optional note." }
                },
                "required": ["action"]
            }
        },
        {
            "name": "duck_audio",
            "description": "Duck or restore other Windows audio sessions so Relie's voice is clearly heard.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "active": { "type": "boolean", "description": "true to duck other apps, false to restore." },
                    "factor": { "type": "number", "description": "Volume multiplier when ducking (default 0.25)." }
                },
                "required": ["active"]
            }
        }
    ])
}

async fn call_tool(s: &AppState, name: &str, args: &Value) -> Value {
    let res: Result<Value, String> = match name {
        "list_sessions" => {
            let closed = args["include_closed"].as_bool().unwrap_or(false);
            let q = args["query"].as_str();
            sessions::list(s, closed, q).map_err(|e| format!("{e:?}"))
        }
        "focus_session" => {
            let id = args["id"].as_str().unwrap_or("");
            if id.is_empty() {
                Err("id is required".into())
            } else {
                emit(s, json!({ "type": "focus_session", "session": id }));
                Ok(json!({ "ok": true, "focused": id }))
            }
        }
        "send_to_session" => {
            let id = args["id"].as_str().unwrap_or("");
            let msg = args["message"].as_str().unwrap_or("");
            if id.is_empty() || msg.is_empty() {
                Err("id and message are required".into())
            } else {
                sessions::send(s, id, msg.to_string(), None, Some(true))
                    .await
                    .map_err(|e| format!("{e:?}"))
            }
        }
        "clock_action" => {
            let action = args["action"].as_str().unwrap_or("status");
            if action == "status" {
                Ok(clock::get(s))
            } else {
                let note = args["note"].as_str().unwrap_or("");
                clock::apply(s, action, note, None).map_err(|e| format!("{e:?}"))
            }
        }
        "duck_audio" => {
            let active = args["active"].as_bool().unwrap_or(false);
            let factor = args["factor"].as_f64().map(|f| f as f32);
            crate::infra::audio_duck::set_ducked(active, factor)
                .await
                .map(|_| json!({ "ok": true, "active": active, "factor": factor.unwrap_or(0.25) }))
        }
        _ => match crate::app::plugins::run_mcp_tool(&s.ws, name, args).await {
            Some(res) => res,
            None => Err(format!("Unknown tool: {name}")),
        },
    };

    match res {
        Ok(val) => json!({ "content": [{ "type": "text", "text": val.to_string() }] }),
        Err(err) => json!({ "isError": true, "content": [{ "type": "text", "text": err }] }),
    }
}
