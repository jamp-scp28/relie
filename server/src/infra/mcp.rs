//! Discovers and loads MCP server configurations from:
//! 1. Relie's managed MCP registry (`workspace/secrets/mcp.json`)
//! 2. Claude Code user configuration (`~/.claude.json`)
//! 3. Antigravity configuration (`~/.gemini/config/mcp_config.json`)
use crate::domain::mcp::McpServerConfig;
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// Path to Relie's managed MCP servers: `workspace/secrets/mcp.json`.
pub fn relie_mcp_file(ws: &Path) -> PathBuf {
    ws.join("secrets").join("mcp.json")
}

/// Loads Relie-managed MCP servers from `workspace/secrets/mcp.json`.
pub fn load_relie_servers(ws: &Path) -> Vec<McpServerConfig> {
    let p = relie_mcp_file(ws);
    let Ok(content) = std::fs::read_to_string(p) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&content) else {
        return Vec::new();
    };

    let Some(obj) = val.get("mcpServers").and_then(Value::as_object) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for (name, srv) in obj {
        let server_type = srv["type"]
            .as_str()
            .unwrap_or_else(|| if srv.get("url").is_some() { "http" } else { "stdio" })
            .to_string();
        let command = srv["command"].as_str().map(String::from);
        let args = srv["args"]
            .as_array()
            .map(|arr| arr.iter().filter_map(Value::as_str).map(String::from).collect())
            .unwrap_or_default();
        let mut env = HashMap::new();
        if let Some(env_obj) = srv["env"].as_object() {
            for (k, v) in env_obj {
                if let Some(s) = v.as_str() {
                    env.insert(k.clone(), s.to_string());
                }
            }
        }
        let url = srv["url"].as_str().or_else(|| srv["serverUrl"].as_str()).map(String::from);
        let mut headers = HashMap::new();
        if let Some(h_obj) = srv["headers"].as_object() {
            for (k, v) in h_obj {
                if let Some(s) = v.as_str() {
                    headers.insert(k.clone(), s.to_string());
                }
            }
        }
        let description = srv["description"].as_str().map(String::from);

        out.push(McpServerConfig {
            name: name.clone(),
            server_type,
            command,
            args,
            env,
            url,
            headers,
            source: "relie".into(),
            read_only: false,
            description,
        });
    }
    out
}

/// Saves Relie-managed MCP servers to `workspace/secrets/mcp.json`.
pub fn save_relie_servers(ws: &Path, servers: &[McpServerConfig]) -> Result<(), String> {
    let p = relie_mcp_file(ws);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let mut mcp_servers_map = serde_json::Map::new();
    for s in servers {
        if s.read_only {
            continue; // never persist imported external servers into Relie's secret file
        }
        let mut obj = serde_json::Map::new();
        obj.insert("type".into(), Value::String(s.server_type.clone()));
        if let Some(ref cmd) = s.command {
            obj.insert("command".into(), Value::String(cmd.clone()));
        }
        if !s.args.is_empty() {
            obj.insert(
                "args".into(),
                Value::Array(s.args.iter().map(|a| Value::String(a.clone())).collect()),
            );
        }
        if !s.env.is_empty() {
            let mut env_map = serde_json::Map::new();
            for (k, v) in &s.env {
                env_map.insert(k.clone(), Value::String(v.clone()));
            }
            obj.insert("env".into(), Value::Object(env_map));
        }
        if let Some(ref u) = s.url {
            obj.insert("url".into(), Value::String(u.clone()));
        }
        if !s.headers.is_empty() {
            let mut h_map = serde_json::Map::new();
            for (k, v) in &s.headers {
                h_map.insert(k.clone(), Value::String(v.clone()));
            }
            obj.insert("headers".into(), Value::Object(h_map));
        }
        if let Some(ref d) = s.description {
            obj.insert("description".into(), Value::String(d.clone()));
        }
        mcp_servers_map.insert(s.name.clone(), Value::Object(obj));
    }

    let full_json = serde_json::json!({ "mcpServers": mcp_servers_map });
    let formatted = serde_json::to_string_pretty(&full_json).map_err(|e| e.to_string())?;
    std::fs::write(p, formatted).map_err(|e| e.to_string())?;
    Ok(())
}

/// Loads MCP servers configured in Claude Code (`~/.claude.json`).
pub fn load_claude_servers(home: &Path) -> Vec<McpServerConfig> {
    let p = home.join(".claude.json");
    let Ok(content) = std::fs::read_to_string(p) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&content) else {
        return Vec::new();
    };

    let mut out = Vec::new();

    // 1. Regular configured mcpServers (local stdio, remote http/sse)
    if let Some(obj) = val.get("mcpServers").and_then(Value::as_object) {
        for (name, srv) in obj {
            let server_type = srv["type"]
                .as_str()
                .unwrap_or_else(|| if srv.get("url").is_some() { "http" } else { "stdio" })
                .to_string();
            let command = srv["command"].as_str().map(String::from);
            let args = srv["args"]
                .as_array()
                .map(|arr| arr.iter().filter_map(Value::as_str).map(String::from).collect())
                .unwrap_or_default();
            let mut env = HashMap::new();
            if let Some(env_obj) = srv["env"].as_object() {
                for (k, v) in env_obj {
                    if let Some(s) = v.as_str() {
                        env.insert(k.clone(), s.to_string());
                    }
                }
            }
            let url = srv["url"].as_str().or_else(|| srv["serverUrl"].as_str()).map(String::from);
            let mut headers = HashMap::new();
            if let Some(h_obj) = srv["headers"].as_object() {
                for (k, v) in h_obj {
                    if let Some(s) = v.as_str() {
                        headers.insert(k.clone(), s.to_string());
                    }
                }
            }

            out.push(McpServerConfig {
                name: name.clone(),
                server_type,
                command,
                args,
                env,
                url,
                headers,
                source: "claude".into(),
                read_only: true,
                description: None,
            });
        }
    }

    // 2. claude.ai connected connectors
    if let Some(arr) = val.get("claudeAiMcpEverConnected").and_then(Value::as_array) {
        for item in arr.iter().filter_map(Value::as_str) {
            // E.g. "claude.ai Google Calendar" -> alias "google-calendar"
            let safe_name: String = item
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                .collect();
            if !out.iter().any(|s| s.name.eq_ignore_ascii_case(&safe_name)) {
                out.push(McpServerConfig {
                    name: safe_name,
                    server_type: "http".into(),
                    command: None,
                    args: vec![],
                    env: HashMap::new(),
                    url: None,
                    headers: HashMap::new(),
                    source: "claude.ai".into(),
                    read_only: true,
                    description: Some(format!("Anthropic cloud connector ({item})")),
                });
            }
        }
    }

    out
}

/// Loads MCP servers configured in Antigravity (`~/.gemini/config/mcp_config.json`).
pub fn load_agy_servers(home: &Path) -> Vec<McpServerConfig> {
    let p = home.join(".gemini").join("config").join("mcp_config.json");
    let Ok(content) = std::fs::read_to_string(p) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&content) else {
        return Vec::new();
    };

    let Some(obj) = val.get("mcpServers").and_then(Value::as_object) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for (name, srv) in obj {
        let command = srv["command"].as_str().map(String::from);
        let server_type = srv["type"].as_str().unwrap_or_else(|| {
            if srv.get("url").is_some() || srv.get("serverUrl").is_some() {
                "http"
            } else {
                "stdio"
            }
        });
        let args = srv["args"]
            .as_array()
            .map(|arr| arr.iter().filter_map(Value::as_str).map(String::from).collect())
            .unwrap_or_default();
        let mut env = HashMap::new();
        if let Some(env_obj) = srv["env"].as_object() {
            for (k, v) in env_obj {
                if let Some(s) = v.as_str() {
                    env.insert(k.clone(), s.to_string());
                }
            }
        }
        let url = srv["url"].as_str().or_else(|| srv["serverUrl"].as_str()).map(String::from);

        out.push(McpServerConfig {
            name: name.clone(),
            server_type: server_type.into(),
            command,
            args,
            env,
            url,
            headers: HashMap::new(),
            source: "agy".into(),
            read_only: true,
            description: None,
        });
    }
    out
}

/// The original `mcpServers` entries of Relie's registry and `~/.claude.json` (Relie's win), keyed by lowercase
/// name. Claude turns hand these to claude untouched, so fields Relie doesn't model (`oauth`, `headersHelper`,
/// `timeout`…) survive and the OAuth token claude saved for the server still matches it.
pub fn raw_entries(ws: &Path) -> HashMap<String, Value> {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default();
    let mut out = HashMap::new();
    for p in [relie_mcp_file(ws), home.join(".claude.json")] {
        let Some(val) = std::fs::read_to_string(p).ok().and_then(|c| serde_json::from_str::<Value>(&c).ok()) else {
            continue;
        };
        if let Some(obj) = val.get("mcpServers").and_then(Value::as_object) {
            for (name, srv) in obj {
                let mut srv = srv.clone();
                if let Some(o) = srv.as_object_mut() {
                    o.remove("description"); // Relie's own note, not part of claude's schema
                }
                out.entry(name.to_ascii_lowercase()).or_insert(srv);
            }
        }
    }
    out
}

/// Scans and returns the complete unified MCP catalog from Relie, Claude Code, and Antigravity.
/// Relie-managed servers take precedence in case of name collision.
pub fn scan_all(ws: &Path) -> Vec<McpServerConfig> {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default();

    let mut merged: Vec<McpServerConfig> = Vec::new();

    // 1. Relie servers first (priority)
    for srv in load_relie_servers(ws) {
        merged.push(srv);
    }

    // 2. Claude servers
    for srv in load_claude_servers(&home) {
        if !merged.iter().any(|m| m.name.eq_ignore_ascii_case(&srv.name)) {
            merged.push(srv);
        }
    }

    // 3. Antigravity servers
    for srv in load_agy_servers(&home) {
        if !merged.iter().any(|m| m.name.eq_ignore_ascii_case(&srv.name)) {
            merged.push(srv);
        }
    }

    merged.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    merged
}

/// Lists tools from an external MCP server (`tools/list`) via stdio or streamable HTTP.
pub async fn list_tools(srv: &McpServerConfig, ws: &Path) -> Result<Value, String> {
    let res = mcp_rpc(srv, ws, "tools/list", serde_json::json!({}), std::time::Duration::from_secs(15)).await?;
    Ok(res.get("tools").cloned().unwrap_or_else(|| Value::Array(Vec::new())))
}

/// Calls a tool on an external MCP server (`tools/call`) via stdio or streamable HTTP.
pub async fn call_tool(srv: &McpServerConfig, tool: &str, arguments: &Value, ws: &Path) -> Result<Value, String> {
    let params = serde_json::json!({
        "name": tool,
        "arguments": if arguments.is_object() { arguments.clone() } else { serde_json::json!({}) },
    });
    mcp_rpc(srv, ws, "tools/call", params, std::time::Duration::from_secs(60)).await
}

fn extract_rpc_result(val: &Value, expected_id: u64) -> Option<Result<Value, String>> {
    if val.get("id").and_then(Value::as_u64) != Some(expected_id) {
        return None;
    }
    if let Some(err) = val.get("error") {
        let msg = err["message"].as_str().unwrap_or("MCP error");
        let code = err["code"].as_i64().unwrap_or(-32000);
        return Some(Err(format!("MCP error ({code}): {msg}")));
    }
    Some(Ok(val.get("result").cloned().unwrap_or(Value::Null)))
}

fn init_request() -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "relie", "version": env!("CARGO_PKG_VERSION") }
        }
    })
}

async fn mcp_rpc(
    srv: &McpServerConfig,
    ws: &Path,
    method: &str,
    params: Value,
    timeout: std::time::Duration,
) -> Result<Value, String> {
    if srv.source == "claude.ai" {
        return Err(format!(
            "External MCP '{}' is a claude.ai connector with no local command or URL; use @mention pass-through.",
            srv.name
        ));
    }
    match srv.server_type.as_str() {
        "stdio" => mcp_rpc_stdio(srv, ws, method, params, timeout).await,
        "http" => mcp_rpc_http(srv, method, params, timeout).await,
        other => Err(format!(
            "External MCP '{}' uses '{other}' transport; direct proxying supports 'stdio' and 'http' (use @mention pass-through).",
            srv.name
        )),
    }
}

async fn write_stdio_msg(stdin: &mut tokio::process::ChildStdin, msg: &Value) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    let mut s = msg.to_string();
    s.push('\n');
    stdin.write_all(s.as_bytes()).await.map_err(|e| format!("MCP write failed: {e}"))?;
    stdin.flush().await.map_err(|e| format!("MCP flush failed: {e}"))
}

async fn mcp_rpc_stdio(
    srv: &McpServerConfig,
    ws: &Path,
    method: &str,
    params: Value,
    timeout: std::time::Duration,
) -> Result<Value, String> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let bin = srv
        .command
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .ok_or_else(|| format!("External MCP '{}' has no command configured.", srv.name))?;

    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(&srv.args)
        .envs(&srv.env)
        .current_dir(ws)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .creation_flags(crate::infra::os::NO_WINDOW)
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start MCP server '{}' ({bin}): {e}", srv.name))?;
    let mut stdin = child.stdin.take().ok_or("MCP stdin unavailable")?;
    let stdout = child.stdout.take().ok_or("MCP stdout unavailable")?;
    let mut lines = BufReader::new(stdout).lines();

    let fut = async {
        write_stdio_msg(&mut stdin, &init_request()).await?;
        loop {
            let line = lines
                .next_line()
                .await
                .map_err(|e| format!("MCP read failed: {e}"))?
                .ok_or_else(|| format!("MCP server '{}' closed stdout during initialize", srv.name))?;
            if let Ok(val) = serde_json::from_str::<Value>(&line) {
                if let Some(res) = extract_rpc_result(&val, 1) {
                    res?;
                    break;
                }
            }
        }

        let initialized = serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        write_stdio_msg(&mut stdin, &initialized).await?;

        let req = serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": method, "params": params });
        write_stdio_msg(&mut stdin, &req).await?;

        loop {
            let line = lines
                .next_line()
                .await
                .map_err(|e| format!("MCP read failed: {e}"))?
                .ok_or_else(|| format!("MCP server '{}' closed stdout before responding to {method}", srv.name))?;
            if let Ok(val) = serde_json::from_str::<Value>(&line) {
                if let Some(res) = extract_rpc_result(&val, 2) {
                    return res;
                }
            }
        }
    };

    let res = tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| format!("MCP server '{}' timed out after {} s", srv.name, timeout.as_secs()))?;
    let _ = child.kill().await;
    res
}

fn parse_http_rpc_body(body: &str, expected_id: u64) -> Result<Value, String> {
    if let Ok(val) = serde_json::from_str::<Value>(body) {
        if let Some(res) = extract_rpc_result(&val, expected_id) {
            return res;
        }
    }
    for line in body.lines() {
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            continue;
        };
        if let Ok(val) = serde_json::from_str::<Value>(data) {
            if let Some(res) = extract_rpc_result(&val, expected_id) {
                return res;
            }
        }
    }
    Err("MCP HTTP response did not contain a matching JSON-RPC result".into())
}

async fn mcp_rpc_http(
    srv: &McpServerConfig,
    method: &str,
    params: Value,
    timeout: std::time::Duration,
) -> Result<Value, String> {
    let url = srv
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| format!("External MCP '{}' has no URL configured.", srv.name))?;

    let client = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let post = |body: &Value, session_id: Option<&str>| {
        let mut req = client
            .post(url)
            .header("Accept", "application/json, text/event-stream")
            .header("Content-Type", "application/json")
            .json(body);
        for (k, v) in &srv.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        if let Some(sid) = session_id {
            req = req.header("Mcp-Session-Id", sid);
        }
        req.send()
    };

    let init_resp = post(&init_request(), None)
        .await
        .map_err(|e| format!("MCP HTTP request to '{}' failed: {e}", srv.name))?;
    let status = init_resp.status();
    if !status.is_success() {
        return Err(format!(
            "MCP server '{}' returned HTTP {} during initialize (may require auth or @mention pass-through).",
            srv.name, status
        ));
    }
    let mcp_sid = init_resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let init_body = init_resp.text().await.map_err(|e| format!("MCP HTTP read error: {e}"))?;
    parse_http_rpc_body(&init_body, 1)?;

    let initialized = serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let _ = post(&initialized, mcp_sid.as_deref()).await;

    let req = serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": method, "params": params });
    let resp = post(&req, mcp_sid.as_deref())
        .await
        .map_err(|e| format!("MCP HTTP {method} to '{}' failed: {e}", srv.name))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("MCP server '{}' returned HTTP {} on {method}.", srv.name, status));
    }
    let body = resp.text().await.map_err(|e| format!("MCP HTTP read error: {e}"))?;
    parse_http_rpc_body(&body, 2)
}
