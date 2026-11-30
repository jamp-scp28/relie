//! Relie Backend MCP endpoint: minimal streamable HTTP (JSON-RPC 2.0 over POST) over `app::relie_tools`,
//! which defines every tool once. `?audience=talk` (the Talking Agent's CLI config) also serves the voice
//! actions and the `plugin_*` tools; agent sessions get the built-ins only.
use crate::app::{relie_tools::{self, Audience}, AppState};
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};
use std::collections::HashMap;

pub async fn mcp(State(s): State<AppState>, Query(q): Query<HashMap<String, String>>, Json(req): Json<Value>) -> Response {
    let audience = Audience::from_query(q.get("audience").map(String::as_str));
    let session = q.get("session").map(String::as_str).filter(|id| !id.trim().is_empty());
    let id = req["id"].clone();
    let result = match req["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion": req["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "relie-backend", "version": env!("CARGO_PKG_VERSION") },
        }),
        Some("ping") => json!({}),
        Some("tools/list") => json!({ "tools": relie_tools::list(&s, audience) }),
        Some("tools/call") => {
            let name = req["params"]["name"].as_str().unwrap_or("");
            let res = relie_tools::call_with_session(&s, audience, session, name, &req["params"]["arguments"]).await;
            json!({ "isError": res.is_err(), "content": [{ "type": "text", "text": relie_tools::result_text(&res) }] })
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
