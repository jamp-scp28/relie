//! Agent questions: the MCP endpoint claude agents call for permission prompts (--permission-prompt-tool), and the
//! UI's list/answer calls. MCP here is the minimum of streamable HTTP: JSON-RPC over POST, one tool, no SSE stream.
use super::Answer;
use crate::app::{approvals, AppState};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

pub const TOOL: &str = "approve";

pub async fn mcp(State(s): State<AppState>, Path(session): Path<String>, Json(req): Json<Value>) -> Response {
    let id = req["id"].clone();
    let result = match req["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion": req["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "relie", "version": env!("CARGO_PKG_VERSION") },
        }),
        Some("ping") => json!({}),
        Some("tools/list") => json!({ "tools": [{
            "name": TOOL,
            "description": "Relie's permission prompt: asks the user in the Relie app. Used by Claude Code itself; don't call it.",
            "inputSchema": {
                "type": "object",
                "properties": { "tool_name": { "type": "string" }, "input": { "type": "object" }, "tool_use_id": { "type": "string" } },
                "required": ["tool_name", "input"],
            },
        }]}),
        Some("tools/call") => {
            let a = &req["params"]["arguments"];
            let decision = approvals::ask(&s, &session, a["tool_name"].as_str().unwrap_or("?"), a["input"].clone()).await;
            json!({ "content": [{ "type": "text", "text": decision.to_string() }] })
        }
        // notifications (no id) get no reply
        _ if id.is_null() => return StatusCode::ACCEPTED.into_response(),
        _ => return Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Method not found" } })).into_response(),
    };
    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

pub async fn list(State(s): State<AppState>) -> Answer {
    Ok(Json(approvals::list(&s)))
}

#[derive(Deserialize)]
pub struct AnswerReq {
    allow: bool,
    answers: Option<Value>,
    message: Option<String>,
}

pub async fn answer(State(s): State<AppState>, Path(id): Path<String>, Json(r): Json<AnswerReq>) -> Answer {
    approvals::answer(&s, &id, r.allow, r.answers, r.message).map(Json)
}
