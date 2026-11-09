//! MCP HTTP endpoints: listing all discovered and Relie-managed servers,
//! adding new Relie servers with duplicate checks, and removing Relie servers.
use super::Answer;
use crate::app::{mcp, AppState};
use crate::domain::mcp::McpServerConfig;
use axum::{
    extract::{Path, State},
    Json,
};

pub async fn list(State(s): State<AppState>) -> Answer {
    Ok(Json(mcp::list(&s)))
}

pub async fn add(State(s): State<AppState>, Json(server): Json<McpServerConfig>) -> Answer {
    mcp::add(&s, server).map(Json)
}

pub async fn delete_mcp(State(s): State<AppState>, Path(name): Path<String>) -> Answer {
    mcp::delete(&s, &name).map(Json)
}
