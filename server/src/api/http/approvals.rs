//! Agent questions: the MCP endpoint claude agents call for permission prompts (--permission-prompt-tool), and the
//! UI's list/answer calls. MCP here is the minimum of streamable HTTP: JSON-RPC over POST, one tool, no SSE stream.
use super::{guard::{BoundSession, CallerRole}, Answer};
use crate::app::{approvals, AppState};
use axum::{
    extract::{Extension, Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

pub const TOOL: &str = "approve";

/// Whether this caller may ask in `session`'s name. An agent only for the session its token is bound to, so it
/// can't put an approval card under another session; the shared agent and talk tokens not at all.
fn may_ask_for(role: Option<CallerRole>, bound: Option<&str>, session: &str) -> bool {
    match role {
        Some(CallerRole::Master) => true,
        _ => bound == Some(session),
    }
}

pub async fn mcp(
    State(s): State<AppState>,
    role: Option<Extension<CallerRole>>,
    bound: Option<Extension<BoundSession>>,
    Path(session): Path<String>,
    Json(req): Json<Value>,
) -> Response {
    if !may_ask_for(role.map(|Extension(r)| r), bound.as_ref().map(|Extension(b)| b.0.as_str()), &session) {
        return (StatusCode::FORBIDDEN, "This token can't ask in that session's name").into_response();
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_ask_only_in_their_own_session() {
        assert!(may_ask_for(Some(CallerRole::Agent), Some("sess-a"), "sess-a"));
        assert!(!may_ask_for(Some(CallerRole::Agent), Some("sess-a"), "sess-b"));
        assert!(!may_ask_for(Some(CallerRole::Agent), None, "sess-a")); // shared agent token
        assert!(!may_ask_for(Some(CallerRole::Talk), None, "sess-a"));
        assert!(!may_ask_for(None, None, "sess-a"));
        assert!(may_ask_for(Some(CallerRole::Master), None, "sess-a"));
    }
}
