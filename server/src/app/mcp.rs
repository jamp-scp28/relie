//! App use-cases for MCP servers: catalog listing, adding Relie-managed servers with
//! duplicate conflict detection, removing servers, and generating ACP turn payloads.
use super::{bad, emit, AppState, Error, Result};
use crate::domain::agents::service_alias;
use crate::domain::mcp::{check_duplicate, McpServerConfig};
use crate::infra::mcp::{self, scan_all};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::RwLock};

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

/// Servers `claude mcp list` reported as not connected → their status ("Needs authentication", "Failed to
/// connect — …"). Replaced on every listing, so a server you authenticate becomes usable on the next one.
static UNREADY: RwLock<Option<HashMap<String, String>>> = RwLock::new(None);

/// Records the latest `claude mcp list` health (from `cli::discover_mcp`); returns the server names.
pub fn record_health(found: Vec<(String, Option<String>)>) -> Vec<String> {
    let unready = found.iter().filter_map(|(n, st)| st.clone().map(|st| (n.to_ascii_lowercase(), st))).collect();
    *UNREADY.write().unwrap() = Some(unready);
    found.into_iter().map(|(n, _)| n).collect()
}

/// Why a server can't be used right now, if claude said so.
pub fn unready_reason(name: &str) -> Option<String> {
    UNREADY.read().unwrap().as_ref()?.get(&name.to_ascii_lowercase()).cloned()
}

/// What a turn's granted MCP servers turn into.
#[derive(Debug, Default)]
pub struct TurnServers {
    /// ACP `session/new` `mcpServers` entries (connected servers with a URL or command).
    pub acp: Vec<Value>,
    /// The same servers in claude's own config format (name → original `~/.claude.json` entry), for Claude turns:
    /// passed straight to claude's `--mcp-config`, so nothing is lost converting to ACP's stricter shape.
    pub native: serde_json::Map<String, Value>,
    /// Granted claude.ai connectors: claude loads these itself (they have no URL), so the turn must allow them.
    pub cloud: Vec<String>,
    /// Granted servers left out, with why (not authenticated, failed to connect).
    pub skipped: Vec<(String, String)>,
}

/// Resolves the MCP servers granted for a turn. Only servers Relie knows (`s.mcp`, or the catalog) and that are
/// connected are sent; a server that needs authentication would only add an empty, failing entry.
pub fn get_acp_servers(s: &AppState, granted_names: &[String]) -> TurnServers {
    let mut out = TurnServers::default();
    let raw = mcp::raw_entries(&s.ws);
    for srv in scan_all(&s.ws) {
        let alias = service_alias(&srv.name);
        let granted = granted_names.iter().any(|g| {
            g.eq_ignore_ascii_case(&srv.name)
                || g.eq_ignore_ascii_case(&alias)
                || g.strip_prefix("mcp__").is_some_and(|p| p.eq_ignore_ascii_case(&srv.name))
        });
        if !granted {
            continue;
        }
        if let Some(why) = unready_reason(&srv.name) {
            out.skipped.push((srv.name, why));
            continue;
        }
        match srv.to_acp_value() {
            Some(v) => {
                let native = raw.get(&srv.name.to_ascii_lowercase()).cloned().or_else(|| srv.to_claude_value());
                if let Some(n) = native {
                    out.native.insert(srv.name.clone(), n);
                }
                out.acp.push(v)
            }
            None if srv.source == "claude.ai" => out.cloud.push(srv.name),
            None => out.skipped.push((srv.name, "incomplete config (no URL or command)".into())),
        }
    }
    // claude.ai connectors `claude mcp list` showed but ~/.claude.json doesn't record (never "ever connected").
    for g in granted_names.iter().filter(|g| g.starts_with("claude_ai_")) {
        if out.cloud.contains(g) || out.skipped.iter().any(|(n, _)| n == g) {
            continue;
        }
        match unready_reason(g) {
            Some(why) => out.skipped.push((g.clone(), why)),
            None => out.cloud.push(g.clone()),
        }
    }
    out
}
