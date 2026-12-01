//! Relie Backend MCP endpoint: minimal streamable HTTP (JSON-RPC 2.0 over POST) over `app::relie_tools`,
//! which defines every tool once. `?audience=talk` (the Talking Agent's CLI config) also serves the voice
//! actions and the `plugin_*` tools; agent sessions get the built-ins only. The talk set can answer pending
//! approvals and drive sessions, so only the talk and master tokens get it: with the agent token the query is
//! ignored (guard.rs), otherwise a coding agent could approve its own permission prompts. Likewise an agent acts
//! only for the session its token is bound to ([`session_for`]); `?session=` is ignored for it.
use super::guard::{BoundSession, CallerRole};
use crate::app::{relie_tools::{self, Audience}, AppState};
use axum::{
    extract::{Extension, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};
use std::collections::HashMap;

/// The tool set this caller may use: the agent token (or no role at all) always gets the agent set.
fn audience_for(role: Option<CallerRole>, query: Option<&str>) -> Audience {
    match role {
        Some(CallerRole::Master | CallerRole::Talk) => Audience::from_query(query),
        Some(CallerRole::Agent) | None => Audience::Agent,
    }
}

/// The session tool calls act for (approval cards, grants, `[locked]` unlocks). An agent gets only the session its
/// token is bound to: `?session=` is ignored, and the shared agent token (no session) may not call tools, or it
/// would fall back to the Talking Agent's unlocks. The master and talk tokens may name a session.
fn session_for(role: Option<CallerRole>, bound: Option<&str>, query: Option<&str>) -> Result<Option<String>, &'static str> {
    match role {
        Some(CallerRole::Master | CallerRole::Talk) => Ok(query.filter(|id| !id.trim().is_empty()).map(str::to_string)),
        Some(CallerRole::Agent) | None => match bound {
            Some(sid) => Ok(Some(sid.to_string())),
            None => Err("This token isn't bound to a session: use the relie-backend MCP server Relie configured for you"),
        },
    }
}

pub async fn mcp(
    State(s): State<AppState>,
    role: Option<Extension<CallerRole>>,
    bound: Option<Extension<BoundSession>>,
    Query(q): Query<HashMap<String, String>>,
    Json(req): Json<Value>,
) -> Response {
    let role = role.map(|Extension(r)| r);
    let audience = audience_for(role, q.get("audience").map(String::as_str));
    let session = session_for(role, bound.as_ref().map(|Extension(b)| b.0.as_str()), q.get("session").map(String::as_str));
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
            let res = match &session {
                Ok(sid) => relie_tools::call_with_session(&s, audience, sid.as_deref(), name, &req["params"]["arguments"]).await,
                Err(why) => Err(why.to_string()),
            };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_talk_and_master_tokens_get_the_talk_tool_set() {
        assert_eq!(audience_for(Some(CallerRole::Talk), Some("talk")), Audience::Talk);
        assert_eq!(audience_for(Some(CallerRole::Master), Some("talk")), Audience::Talk);
        assert_eq!(audience_for(Some(CallerRole::Agent), Some("talk")), Audience::Agent);
        assert_eq!(audience_for(None, Some("talk")), Audience::Agent);
        assert_eq!(audience_for(Some(CallerRole::Talk), None), Audience::Agent);
    }

    #[test]
    fn agents_act_only_for_the_session_their_token_is_bound_to() {
        let own = Some("sess-a".to_string());
        assert_eq!(session_for(Some(CallerRole::Agent), Some("sess-a"), Some("sess-b")), Ok(own.clone()));
        assert_eq!(session_for(Some(CallerRole::Agent), Some("sess-a"), None), Ok(own));
        assert!(session_for(Some(CallerRole::Agent), None, Some("sess-b")).is_err()); // shared agent token
        assert!(session_for(Some(CallerRole::Agent), None, None).is_err()); // would fall back to the talk unlocks
        assert!(session_for(None, None, Some("sess-b")).is_err());
        assert_eq!(session_for(Some(CallerRole::Master), None, Some("sess-b")), Ok(Some("sess-b".into())));
        assert_eq!(session_for(Some(CallerRole::Talk), None, Some(" ")), Ok(None));
    }
}
