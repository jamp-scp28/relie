//! App use-cases for MCP servers: catalog listing, adding Relie-managed servers with
//! duplicate conflict detection, removing servers, and generating ACP turn payloads.
use super::{bad, emit, AppState, Error, Result};
use crate::domain::agents::service_alias;
use crate::domain::mcp::{check_duplicate, McpServerConfig};
use crate::infra::mcp::{self, scan_all};
use serde_json::{json, Value};

/// Returns all configured MCP servers with metadata and aliases.
pub fn list(s: &AppState) -> Value {
    let servers: Vec<Value> = scan_all(&s.ws)
        .into_iter()
        .map(|srv| {
            let alias = service_alias(&srv.name);
            json!({
                "name": srv.name,
                "alias": alias,
                "serverType": srv.server_type,
                "command": srv.command,
                "args": srv.args,
                "env": srv.env,
                "url": srv.url,
                "headers": srv.headers,
                "source": srv.source,
                "readOnly": srv.read_only,
                "description": srv.description,
            })
        })
        .collect();

    json!({ "servers": servers })
}

/// Adds a new Relie-managed MCP server, validating that it does not conflict with existing
/// servers across Relie, Claude Code, or Antigravity.
pub fn add(s: &AppState, mut server: McpServerConfig) -> Result<Value> {
    server.name = server.name.trim().to_string();
    if server.name.is_empty()
        || !server
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(bad("MCP server name must contain only letters, numbers, hyphens or underscores"));
    }

    if server.server_type != "stdio" && server.server_type != "http" && server.server_type != "sse" {
        return Err(bad("Transport type must be 'stdio', 'http', or 'sse'"));
    }

    if (server.server_type == "http" || server.server_type == "sse")
        && server.url.as_deref().unwrap_or("").trim().is_empty()
    {
        return Err(bad("URL is required for HTTP or SSE MCP servers"));
    }

    if server.server_type == "stdio" && server.command.as_deref().unwrap_or("").trim().is_empty() {
        return Err(bad("Command executable is required for Stdio MCP servers"));
    }

    let existing = scan_all(&s.ws);
    if let Err(conflict) = check_duplicate(&server, &existing) {
        return Err(bad(conflict.to_string()));
    }

    server.source = "relie".into();
    server.read_only = false;

    let mut current_relie = mcp::load_relie_servers(&s.ws);
    current_relie.retain(|existing_s| !existing_s.name.eq_ignore_ascii_case(&server.name));
    current_relie.push(server.clone());

    mcp::save_relie_servers(&s.ws, &current_relie).map_err(bad)?;

    // Update in-memory AppState MCP server names so agent turns can immediately use @alias
    {
        let mut mcp_lock = s.mcp.write().unwrap();
        if !mcp_lock.contains(&server.name) {
            mcp_lock.push(server.name.clone());
        }
    }

    emit(s, json!({ "type": "mcps" }));
    Ok(json!({ "server": server }))
}

/// Deletes a Relie-managed MCP server. Read-only servers from Claude/AGY cannot be deleted here.
pub fn delete(s: &AppState, name: &str) -> Result<Value> {
    let clean_name = name.trim();
    let mut current_relie = mcp::load_relie_servers(&s.ws);

    let had = current_relie.iter().any(|s| s.name.eq_ignore_ascii_case(clean_name));
    if !had {
        let all = scan_all(&s.ws);
        if let Some(other) = all.iter().find(|s| s.name.eq_ignore_ascii_case(clean_name)) {
            return Err(bad(format!(
                "Cannot delete server '{}' here: it is managed by {} (read-only in Relie).",
                other.name, other.source
            )));
        }
        return Err(Error::NotFound(format!("No MCP server named '{clean_name}'")));
    }

    current_relie.retain(|s| !s.name.eq_ignore_ascii_case(clean_name));
    mcp::save_relie_servers(&s.ws, &current_relie).map_err(bad)?;

    {
        let mut mcp_lock = s.mcp.write().unwrap();
        mcp_lock.retain(|n| !n.eq_ignore_ascii_case(clean_name));
    }

    emit(s, json!({ "type": "mcps" }));
    Ok(json!({ "deleted": clean_name }))
}

/// Extracts ACP-compatible `mcpServers` parameter objects for all MCP servers granted for a turn.
pub fn get_acp_servers(s: &AppState, granted_names: &[String]) -> Vec<Value> {
    let all = scan_all(&s.ws);
    let mut out = Vec::new();

    for srv in all {
        let alias = service_alias(&srv.name);
        let granted = granted_names.iter().any(|g| {
            g.eq_ignore_ascii_case(&srv.name)
                || g.eq_ignore_ascii_case(&alias)
                || g.strip_prefix("mcp__").is_some_and(|p| p.eq_ignore_ascii_case(&srv.name))
        });

        if granted {
            out.push(srv.to_acp_value());
        }
    }

    out
}
