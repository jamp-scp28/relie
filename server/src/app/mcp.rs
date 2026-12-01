//! App use-cases for MCP servers: catalog listing, adding Relie-managed servers with
//! duplicate conflict detection, removing servers, and generating ACP turn payloads.
use super::{bad, emit, AppState, Error, Result};
use crate::domain::agents::service_alias;
use crate::domain::mcp::{check_duplicate, McpServerConfig};
use crate::infra::mcp::{self, scan_all};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::RwLock};

fn has_control_chars(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '\0' | '\r' | '\n'))
}

fn is_allowed_mcp_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("https://") {
        return !rest.is_empty();
    }
    for prefix in ["http://127.0.0.1", "http://localhost"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let authority_rest = rest.split(['/', '?', '#']).next().unwrap_or("");
            return authority_rest.is_empty()
                || authority_rest
                    .strip_prefix(':')
                    .is_some_and(|port| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()));
        }
    }
    false
}

fn is_sensitive_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    ["KEY", "TOKEN", "SECRET", "AUTH", "PASS", "COOKIE"]
        .iter()
        .any(|needle| upper.contains(needle))
}

fn redact_map(map: &HashMap<String, String>) -> HashMap<String, String> {
    map.iter()
        .map(|(k, v)| {
            let val = if is_sensitive_key(k) {
                "***".to_string()
            } else {
                v.clone()
            };
            (k.clone(), val)
        })
        .collect()
}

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
                "env": redact_map(&srv.env),
                "url": srv.url,
                "headers": redact_map(&srv.headers),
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

    if server.url.as_deref().is_some_and(has_control_chars)
        || server.command.as_deref().is_some_and(has_control_chars)
        || server.args.iter().any(|a| has_control_chars(a))
    {
        return Err(bad("URL, command, and args must not contain control characters"));
    }

    if server.server_type == "http" || server.server_type == "sse" {
        let url = server.url.as_deref().unwrap_or("").trim();
        if url.is_empty() {
            return Err(bad("URL is required for HTTP or SSE MCP servers"));
        }
        if !is_allowed_mcp_url(url) {
            return Err(bad("MCP server URL must use https:// or local http://127.0.0.1 / http://localhost"));
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn test_state(tag: &str) -> (AppState, PathBuf) {
        let ws = std::env::temp_dir().join(format!("relie-mcp-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let state = AppState {
            ws: ws.clone(),
            db: std::sync::Arc::new(parking_lot::Mutex::new(
                rusqlite::Connection::open_in_memory().unwrap(),
            )),
            procs: Default::default(),
            events: tokio::sync::broadcast::channel(8).0,
            sse: Default::default(),
            mcp: Default::default(),
            port: 0,
            token: "t".into(),
            agent_token: "agent-t".into(), talk_token: "talk-t".into(), session_tokens: Default::default(),
            settings: Default::default(),
            approvals: Default::default(),
            queues: Default::default(),
            activity: Default::default(),
        };
        (state, ws)
    }

    fn http_server(name: &str, transport: &str, url: &str) -> McpServerConfig {
        McpServerConfig {
            name: name.into(),
            server_type: transport.into(),
            command: None,
            args: vec![],
            env: HashMap::new(),
            url: Some(url.into()),
            headers: HashMap::new(),
            source: "relie".into(),
            read_only: false,
            description: None,
        }
    }

    fn stdio_server(name: &str, command: &str, args: Vec<String>) -> McpServerConfig {
        McpServerConfig {
            name: name.into(),
            server_type: "stdio".into(),
            command: Some(command.into()),
            args,
            env: HashMap::new(),
            url: None,
            headers: HashMap::new(),
            source: "relie".into(),
            read_only: false,
            description: None,
        }
    }

    #[test]
    fn add_validates_http_and_sse_urls() {
        let (s, ws) = test_state("urls");

        for bad_url in [
            "http://example.com/mcp",
            "http://10.0.0.1:8080/sse",
            "http://localhost.evil.com/mcp",
            "http://127.0.0.1.evil.com/mcp",
            "http://localhost@evil.com/mcp",
            "http://localhost:8080@evil.com/mcp",
            "ftp://example.com/mcp",
            "https://",
        ] {
            let err = add(&s, http_server("bad_http_srv", "http", bad_url)).unwrap_err();
            assert!(matches!(err, Error::Bad(_)), "expected Bad for {bad_url}");
            let err = add(&s, http_server("bad_sse_srv", "sse", bad_url)).unwrap_err();
            assert!(matches!(err, Error::Bad(_)), "expected Bad for sse {bad_url}");
        }

        assert!(add(&s, http_server("good_https", "http", "https://mcp.example.com/v1")).is_ok());
        assert!(add(&s, http_server("good_local_host", "sse", "http://localhost:3000/sse")).is_ok());
        assert!(add(&s, http_server("good_local_ip", "http", "http://127.0.0.1:8080/mcp")).is_ok());
        assert!(add(&s, http_server("good_local_bare", "http", "http://localhost/mcp")).is_ok());

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn add_rejects_control_chars_in_url_command_and_args() {
        let (s, ws) = test_state("ctrl");

        for ch in ["\0", "\r", "\n"] {
            let bad_url = format!("https://example.com/mcp{ch}evil");
            assert!(matches!(
                add(&s, http_server("ctrl_url", "http", &bad_url)),
                Err(Error::Bad(_))
            ));

            let bad_cmd = format!("node{ch}evil");
            assert!(matches!(
                add(&s, stdio_server("ctrl_cmd", &bad_cmd, vec![])),
                Err(Error::Bad(_))
            ));

            let bad_arg = format!("--arg{ch}evil");
            assert!(matches!(
                add(&s, stdio_server("ctrl_arg", "node", vec![bad_arg])),
                Err(Error::Bad(_))
            ));
        }

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn list_redacts_sensitive_env_and_header_keys() {
        let (s, ws) = test_state("redact");

        let mut env = HashMap::new();
        env.insert("API_KEY".into(), "secret-key".into());
        env.insert("github_token".into(), "ghp_123".into());
        env.insert("CLIENT_SECRET".into(), "shhh".into());
        env.insert("AUTH_HEADER".into(), "bearer".into());
        env.insert("DB_PASSWORD".into(), "hunter2".into());
        env.insert("SESSION_COOKIE".into(), "abc".into());
        env.insert("NODE_ENV".into(), "production".into());

        let mut headers = HashMap::new();
        headers.insert("Authorization".into(), "Bearer xyz".into());
        headers.insert("X-Api-Key".into(), "k123".into());
        headers.insert("Cookie".into(), "sid=1".into());
        headers.insert("Content-Type".into(), "application/json".into());

        let mut srv = stdio_server("test_relie_redact_srv", "npx", vec!["-y".into(), "srv".into()]);
        srv.env = env;
        srv.headers = headers;
        add(&s, srv).unwrap();

        let listed = list(&s);
        let found = listed["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "test_relie_redact_srv")
            .expect("added server should appear in list");

        for k in ["API_KEY", "github_token", "CLIENT_SECRET", "AUTH_HEADER", "DB_PASSWORD", "SESSION_COOKIE"] {
            assert_eq!(found["env"][k], "***", "env {k} should be redacted");
        }
        assert_eq!(found["env"]["NODE_ENV"], "production");

        for k in ["Authorization", "X-Api-Key", "Cookie"] {
            assert_eq!(found["headers"][k], "***", "header {k} should be redacted");
        }
        assert_eq!(found["headers"]["Content-Type"], "application/json");

        let _ = std::fs::remove_dir_all(&ws);
    }
}
