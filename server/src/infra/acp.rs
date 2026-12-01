//! Agent Client Protocol (ACP) JSON-RPC 2.0 stdio transport for `agy acp` and `claude-agent-acp`.
//!
//! Each turn starts a fresh ACP agent process and creates a clean session (`session/new`), avoiding bloated
//! multi-hundred-thousand-token resumed sessions while delegating built-in tool execution to the agent and
//! routing `session/request_permission` callbacks through Relie's interactive approval cards.
use crate::app::{approvals, emit, emit_activity_if_changed, emit_session_log, AppState};
use crate::domain::activity::format_tool_call;
use crate::domain::agents::claude_tools;
use crate::infra::cli::{self, Grants, CHROME};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// Claude Code tools a Relie turn can't use (no wakeups after the turn, no review UI, no cron, no
/// cross-session messaging); their schemas cost ~2.9k tokens on every request.
const CLAUDE_DISALLOWED: [&str; 8] = [
    "ScheduleWakeup",
    "ReportFindings",
    "ListAgents",
    "RemoteTrigger",
    "CronCreate",
    "CronDelete",
    "CronList",
    "PushNotification",
];

/// Session-only settings (the SDK's flag tier; ~/.claude/settings.json is untouched).
/// Long skill descriptions are the largest piece of the per-request floor (~5k tokens at the
/// default length); 250 chars keeps each skill's trigger phrases. claude.ai connectors
/// (Claude Docs, Gmail, Calendar, Atlassian Rovo) stay off unless the turn was granted one: this setting
/// overrides `ENABLE_CLAUDEAI_MCP_SERVERS`, so leaving it on would block a granted connector.
fn claude_session_settings(claude_ai_connectors: bool) -> Value {
    json!({ "skillListingMaxDescChars": 250, "disableClaudeAiConnectors": !claude_ai_connectors })
}

/// Claude-only `session/new` params for the lightweight voice talking agent: built-in tools disabled
/// (`tools: []`), only `relie-backend` MCP allowed, and custom `systemPrompt` so the full coding
/// prompt (~10k tokens) is not loaded.
pub fn claude_talk_session_params(
    cwd: &std::path::Path,
    claude_mcp: &serde_json::Map<String, Value>,
    system_prompt: &str,
) -> Value {
    json!({
        "cwd": cwd.display().to_string(),
        "mcpServers": [],
        "additionalDirectories": [],
        "_meta": {
            "claudeCode": {
                "options": {
                    "mcpServers": claude_mcp,
                    "tools": [],
                    "allowedTools": ["mcp__relie-backend"],
                    "additionalDirectories": [],
                    "extraArgs": {},
                    "disallowedTools": CLAUDE_DISALLOWED,
                    "strictMcpConfig": true,
                    "promptSuggestions": false,
                    "systemPrompt": system_prompt,
                    "settings": claude_session_settings(false),
                    "env": { "ENABLE_CLAUDEAI_MCP_SERVERS": "false" },
                }
            }
        }
    })
}

/// Result of a single `AcpClient::prompt_stream` turn.
#[derive(Default, Debug)]
pub struct AcpPromptResult {
    pub text: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cost_usd: Option<f64>,
}

/// Persistent ACP JSON-RPC 2.0 client that keeps one child process alive across multiple
/// `session/prompt` turns and `session/new` rollovers.
pub struct AcpClient {
    child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    rpc_seq: i64,
    stderr_tail: std::sync::Arc<parking_lot::Mutex<String>>,
}

impl AcpClient {
    /// Spawns the ACP process and completes `initialize` + optional `authenticate` once.
    pub async fn connect(
        bin: &str,
        args: &[String],
        cwd: &std::path::Path,
        port: u16,
        token: &str,
        links_env: &str,
        idle: Duration,
    ) -> Result<Self, String> {
        let mut child = Command::new(bin)
            .args(args)
            .creation_flags(crate::infra::os::NO_WINDOW)
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
            .env("CLAUDE_CODE_EXECUTABLE", crate::infra::cli::claude_bin())
            .env("RELIE_LINKS", links_env)
            .env("RELIE_PORT", port.to_string())
            .env("RELIE_TOKEN", token)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Failed to start ACP agent ({bin}): {e}"))?;

        let stdin = child.stdin.take().ok_or_else(|| "Failed to open ACP stdin".to_string())?;
        let stdout = child.stdout.take().ok_or_else(|| "Failed to open ACP stdout".to_string())?;
        let stderr = child.stderr.take();

        let stderr_tail = std::sync::Arc::new(parking_lot::Mutex::new(String::new()));
        if let Some(mut se) = stderr {
            let tail = stderr_tail.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                loop {
                    match se.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let chunk = String::from_utf8_lossy(&buf[..n]);
                            let mut g = tail.lock();
                            g.push_str(&chunk);
                            if g.len() > 4096 {
                                let drain = g.len() - 4096;
                                let boundary = g.ceil_char_boundary(drain);
                                g.drain(..boundary);
                            }
                        }
                    }
                }
            });
        }

        let mut client = Self {
            child,
            stdin,
            lines: BufReader::new(stdout).lines(),
            rpc_seq: 0,
            stderr_tail,
        };

        let init_id = client.next_id();
        send_rpc(
            &mut client.stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": init_id,
                "method": "initialize",
                "params": {
                    "protocolVersion": 1,
                    "clientCapabilities": {},
                    "clientInfo": {
                        "name": "relie",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            }),
        )
        .await?;

        let init_res = client.wait_rpc(init_id, idle, &mut |_| {}, &mut |_| {}).await?;

        if let Some(methods) = init_res["authMethods"].as_array().filter(|a| !a.is_empty()) {
            let method_id = methods
                .iter()
                .find_map(|m| m["id"].as_str().filter(|id| *id == "oauth-personal"))
                .or_else(|| methods[0]["id"].as_str())
                .unwrap_or("oauth-personal");
            let auth_id = client.next_id();
            send_rpc(
                &mut client.stdin,
                &json!({
                    "jsonrpc": "2.0",
                    "id": auth_id,
                    "method": "authenticate",
                    "params": { "methodId": method_id }
                }),
            )
            .await?;
            client.wait_rpc(auth_id, idle, &mut |_| {}, &mut |_| {}).await?;
        }

        Ok(client)
    }

    fn next_id(&mut self) -> i64 {
        self.rpc_seq += 1;
        self.rpc_seq
    }

    /// Returns `true` if the underlying ACP child process has not exited yet.
    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Opens a fresh ACP session (`session/new`), configures `model` and `permission_mode`, and returns `sessionId`.
    pub async fn new_session(
        &mut self,
        engine: &str,
        new_params: Value,
        model: Option<&str>,
        permission_mode: &str,
        idle: Duration,
    ) -> Result<String, String> {
        let new_id = self.next_id();
        send_rpc(
            &mut self.stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": new_id,
                "method": "session/new",
                "params": new_params,
            }),
        )
        .await?;

        let new_res = match self.wait_rpc(new_id, idle, &mut |_| {}, &mut |_| {}).await {
            Ok(v) => v,
            Err(e) if e.contains("Invalid params") && has_mcp(&new_params) => {
                let retry_id = self.next_id();
                send_rpc(
                    &mut self.stdin,
                    &json!({ "jsonrpc": "2.0", "id": retry_id, "method": "session/new", "params": without_mcp(new_params) }),
                )
                .await?;
                self.wait_rpc(retry_id, idle, &mut |_| {}, &mut |_| {}).await?
            }
            Err(e) => return Err(e),
        };

        let acp_sid = new_res["sessionId"]
            .as_str()
            .ok_or_else(|| "ACP session/new did not return a sessionId".to_string())?
            .to_string();

        let available_modes: Vec<String> = new_res["modes"]["availableModes"]
            .as_array()
            .map(|arr| arr.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect())
            .unwrap_or_default();

        if let Some(m) = model
            .map(str::trim)
            .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("default"))
        {
            let model_req_id = self.next_id();
            let req = if engine == "claude" {
                json!({
                    "jsonrpc": "2.0",
                    "id": model_req_id,
                    "method": "session/set_config_option",
                    "params": { "sessionId": acp_sid, "configId": "model", "value": m }
                })
            } else {
                json!({
                    "jsonrpc": "2.0",
                    "id": model_req_id,
                    "method": "session/set_model",
                    "params": { "sessionId": acp_sid, "modelId": m }
                })
            };
            send_rpc(&mut self.stdin, &req).await?;
            let _ = self.wait_rpc(model_req_id, idle, &mut |_| {}, &mut |_| {}).await;
        }

        let mode_to_set = resolve_acp_mode(permission_mode, &available_modes);
        let current_mode = new_res["modes"]["currentModeId"].as_str().unwrap_or("");
        if !mode_to_set.is_empty() && mode_to_set != current_mode {
            let mode_req_id = self.next_id();
            send_rpc(
                &mut self.stdin,
                &json!({
                    "jsonrpc": "2.0",
                    "id": mode_req_id,
                    "method": "session/set_mode",
                    "params": { "sessionId": acp_sid, "modeId": mode_to_set }
                }),
            )
            .await?;
            let _ = self.wait_rpc(mode_req_id, idle, &mut |_| {}, &mut |_| {}).await;
        }

        Ok(acp_sid)
    }

    /// Sends `session/prompt` on `acp_sid`, streaming `agent_message_chunk` deltas and tool logs.
    pub async fn prompt_stream<F, T>(
        &mut self,
        acp_sid: &str,
        prompt: &str,
        idle: Duration,
        mut on_delta: F,
        mut on_tool: T,
    ) -> Result<AcpPromptResult, String>
    where
        F: FnMut(&str) + Send,
        T: FnMut(&str) + Send,
    {
        let prompt_id = self.next_id();
        send_rpc(
            &mut self.stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": prompt_id,
                "method": "session/prompt",
                "params": {
                    "sessionId": acp_sid,
                    "prompt": [{ "type": "text", "text": prompt }]
                }
            }),
        )
        .await?;

        let mut text = String::new();
        let res = self
            .wait_rpc(
                prompt_id,
                idle,
                &mut |chunk| {
                    text.push_str(chunk);
                    on_delta(chunk);
                },
                &mut on_tool,
            )
            .await?;

        let trimmed = text.trim().to_string();
        let final_text = if !trimmed.is_empty() {
            trimmed
        } else {
            res["text"]
                .as_str()
                .or_else(|| res["response"].as_str())
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let u = &res["usage"];
        Ok(AcpPromptResult {
            text: final_text,
            input_tokens: u["inputTokens"]
                .as_u64()
                .or_else(|| u["input_tokens"].as_u64())
                .unwrap_or(0),
            output_tokens: u["outputTokens"]
                .as_u64()
                .or_else(|| u["output_tokens"].as_u64())
                .unwrap_or(0),
            cache_read_tokens: u["cachedReadTokens"]
                .as_u64()
                .or_else(|| u["cache_read_tokens"].as_u64())
                .unwrap_or(0),
            cost_usd: res["totalCostUsd"]
                .as_f64()
                .or_else(|| res["total_cost_usd"].as_f64()),
        })
    }

    async fn wait_rpc<F: FnMut(&str) + Send, T: FnMut(&str) + Send>(
        &mut self,
        target_id: i64,
        idle: Duration,
        on_delta: &mut F,
        on_tool: &mut T,
    ) -> Result<Value, String> {
        let mut tracked_tools: HashMap<String, (String, Value)> = HashMap::new();
        let mut logged_tools: HashSet<String> = HashSet::new();
        loop {
            let line = match tokio::time::timeout(idle, self.lines.next_line()).await {
                Ok(Ok(Some(l))) => l,
                Ok(Ok(None)) => {
                    let tail = self.stderr_tail.lock().trim().to_string();
                    return Err(if tail.is_empty() {
                        "ACP stream closed unexpectedly".into()
                    } else {
                        tail
                    });
                }
                Ok(Err(e)) => return Err(format!("ACP read error: {e}")),
                Err(_) => return Err("ACP talking agent timed out".into()),
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };

            if msg.get("id").is_some() && msg.get("method").is_some() {
                let req_id = msg["id"].clone();
                let method = msg["method"].as_str().unwrap_or("");
                if method == "session/request_permission" {
                    // The talking agent has no approval card: anything domain::command_policy holds is refused.
                    let (_, input) = normalize_permission_request(&msg["params"], &tracked_tools);
                    let allow = crate::domain::command_policy::hold_reason_for(&input).is_none();
                    let options = msg["params"]["options"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                    send_permission_reply(&mut self.stdin, req_id, options, allow).await?;
                } else {
                    send_method_not_found(&mut self.stdin, req_id, method).await?;
                }
                continue;
            }

            if msg["method"].as_str() == Some("session/update") {
                let effect = parse_session_update(&msg["params"]["update"], &mut tracked_tools, &mut logged_tools);
                if let Some(chunk) = effect.text_chunk {
                    on_delta(&chunk);
                }
                if let Some(log_text) = effect.log.filter(|t| !t.is_empty()) {
                    on_tool(&log_text);
                }
                continue;
            }

            if msg["id"].as_i64() == Some(target_id) {
                return match msg.get("error") {
                    Some(err) => Err(extract_rpc_error(err)),
                    None => Ok(msg["result"].clone()),
                };
            }
        }
    }
}

async fn send_permission_reply(
    stdin: &mut ChildStdin,
    req_id: Value,
    options: &[Value],
    allow: bool,
) -> Result<(), String> {
    let chosen = select_permission_option(options, allow);
    send_rpc(
        stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "outcome": {
                    "outcome": "selected",
                    "optionId": chosen,
                },
                "decision": chosen,
            }
        }),
    )
    .await
}

async fn send_method_not_found(stdin: &mut ChildStdin, req_id: Value, method: &str) -> Result<(), String> {
    send_rpc(
        stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {
                "code": -32601,
                "message": format!("Method not supported by client: {method}")
            }
        }),
    )
    .await
}

fn extract_rpc_error(err: &Value) -> String {
    let message = err["message"].as_str().unwrap_or("ACP error");
    let details = err
        .get("data")
        .and_then(|d| d.as_str().map(String::from).or_else(|| Some(d.to_string())))
        .filter(|d| !d.is_empty() && d != "null");
    match details {
        Some(d) => format!("{message}: {d}"),
        None => message.to_string(),
    }
}

/// Configuration for a single ACP turn.
pub struct AcpTurnConfig<'a> {
    pub engine: &'a str,
    pub prompt: &'a str,
    pub dirs: &'a [String],
    pub grants: &'a Grants,
    pub permission_mode: &'a str,
    pub model: Option<&'a str>,
    pub links_env: &'a str,
    pub idle: Duration,
    pub mcp_servers: &'a [Value],
    /// Claude turns: the same servers in claude's own config format (see `TurnServers::native`).
    pub claude_mcp: &'a serde_json::Map<String, Value>,
    /// A claude.ai connector (Gmail, Calendar…) was granted: claude must load its cloud connectors, which have no
    /// URL to pass in `mcpServers`.
    pub claude_ai_connectors: bool,
}

/// Extracted effect from a single `session/update` notification.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct UpdateEffect {
    pub text_chunk: Option<String>,
    pub log: Option<String>,
    pub cli_session_id: Option<String>,
}

/// Spawns an ACP server process (`agy.exe acp` or `node .../claude-agent-acp/dist/index.js`) with piped stdio.
pub fn spawn_acp(bin: &str, args: &[String], links_env: &str, s: &AppState, cargo_target_dir: Option<&str>) -> Result<Child, String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .creation_flags(crate::infra::os::NO_WINDOW)
        // "true", not "1": agy ignores any other value and keeps spawning its background updater.
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .env("CLAUDE_CODE_EXECUTABLE", crate::infra::cli::claude_bin())
        .env("RELIE_LINKS", links_env)
        .env("RELIE_PORT", s.port.to_string())
        .env("RELIE_TOKEN", &*s.agent_token)
        .current_dir(&s.ws)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = cargo_target_dir {
        cmd.env("CARGO_TARGET_DIR", dir);
    }
    cmd.spawn()
        .map_err(|e| format!("Failed to start ACP agent ({bin}): {e}"))
}

async fn send_rpc(stdin: &mut ChildStdin, msg: &Value) -> Result<(), String> {
    let mut line = serde_json::to_string(msg).map_err(|e| e.to_string())?;
    line.push('\n');
    stdin.write_all(line.as_bytes()).await.map_err(|e| format!("ACP write failed: {e}"))?;
    stdin.flush().await.map_err(|e| format!("ACP flush failed: {e}"))
}

/// Maps Relie's permission mode (`acceptEdits`, `auto`, `bypassPermissions`, `default`, `plan`)
/// onto the modes advertised by the ACP agent in `session/new` (`acceptEdits` vs `accept-edits`, etc.).
pub fn resolve_acp_mode(requested: &str, available: &[String]) -> String {
    let has = |m: &str| available.iter().any(|a| a == m);
    let accept_edits_spelling = || {
        if has("acceptEdits") {
            "acceptEdits".to_string()
        } else if has("accept-edits") {
            "accept-edits".to_string()
        } else {
            requested.to_string()
        }
    };
    match requested {
        // Relie's bypass is enforced by Relie, not the agent: the agent stays in accept-edits so every command
        // still arrives as session/request_permission, and wait_for_response auto-approves all but what
        // domain::command_policy holds for the user. The agent's own bypass mode would skip Relie entirely.
        "bypassPermissions" => accept_edits_spelling(),
        "auto" => {
            if has("auto") {
                "auto".to_string()
            } else {
                accept_edits_spelling()
            }
        }
        "acceptEdits" | "accept-edits" => accept_edits_spelling(),
        "plan" if has("plan") => "plan".to_string(),
        "default" if has("default") => "default".to_string(),
        _ => accept_edits_spelling(),
    }
}

/// Selects the appropriate `optionId` from `session/request_permission`'s `options` array.
pub fn select_permission_option(options: &[Value], allow: bool) -> String {
    if allow {
        for target_kind in ["allow_once", "allow_always"] {
            if let Some(id) = options
                .iter()
                .find(|o| o["kind"].as_str() == Some(target_kind))
                .and_then(|o| o["optionId"].as_str())
            {
                return id.to_string();
            }
        }
        if let Some(id) = options
            .iter()
            .find(|o| o["optionId"].as_str().is_some_and(|s| s.contains("allow")))
            .and_then(|o| o["optionId"].as_str())
        {
            return id.to_string();
        }
        "allow_once".to_string()
    } else {
        for target_kind in ["reject_once", "reject_always"] {
            if let Some(id) = options
                .iter()
                .find(|o| o["kind"].as_str() == Some(target_kind))
                .and_then(|o| o["optionId"].as_str())
            {
                return id.to_string();
            }
        }
        if let Some(id) = options
            .iter()
            .find(|o| {
                o["optionId"]
                    .as_str()
                    .is_some_and(|s| s.contains("reject") || s.contains("deny"))
            })
            .and_then(|o| o["optionId"].as_str())
        {
            return id.to_string();
        }
        "reject_once".to_string()
    }
}

/// Extracts `(tool_display_name, normalized_input)` from an ACP `session/request_permission` params payload
/// so Relie's `AgentQuestion.tsx` card displays the tool name and command/file path clearly.
pub fn normalize_permission_request(
    params: &Value,
    tracked_tools: &HashMap<String, (String, Value)>,
) -> (String, Value) {
    let tc = &params["toolCall"];
    let tc_id = tc["toolCallId"].as_str().unwrap_or("");
    let tracked = tracked_tools.get(tc_id);

    let raw_name = tc["name"]
        .as_str()
        .or_else(|| tc["_meta"]["claudeCode"]["toolName"].as_str())
        .or_else(|| tracked.map(|(n, _)| n.as_str()))
        .or_else(|| tc["title"].as_str())
        .or_else(|| params["title"].as_str())
        .unwrap_or("Tool");

    let mut input = if tc["rawInput"].as_object().is_some_and(|m| !m.is_empty()) {
        tc["rawInput"].clone()
    } else if tc["args"].as_object().is_some_and(|m| !m.is_empty()) {
        tc["args"].clone()
    } else if let Some((_, tr_in)) = tracked.filter(|(_, v)| v.as_object().is_some_and(|m| !m.is_empty())) {
        tr_in.clone()
    } else {
        json!({})
    };

    if let Some(obj) = input.as_object_mut() {
        // Normalize Antigravity tool keys (`CommandLine`, `Path`, `TargetFile`) so UI's
        // `q.input.command ?? q.input.file_path ?? q.input.path` renders them cleanly.
        if !obj.contains_key("command") {
            if let Some(cmd) = obj.get("CommandLine").and_then(Value::as_str).map(String::from) {
                obj.insert("command".into(), Value::String(cmd));
            }
        }
        if !obj.contains_key("file_path") {
            if let Some(p) = obj
                .get("Path")
                .or_else(|| obj.get("TargetFile"))
                .or_else(|| obj.get("AbsolutePath"))
                .and_then(Value::as_str)
                .map(String::from)
            {
                obj.insert("file_path".into(), Value::String(p));
            }
        }
        if obj.is_empty() {
            if let Some(title) = tc["title"].as_str().or_else(|| params["title"].as_str()) {
                obj.insert("command".into(), Value::String(title.to_string()));
            }
        }
    }

    (raw_name.to_string(), input)
}

/// Processes a single `params.update` object from a `session/update` notification.
pub fn parse_session_update(
    update: &Value,
    tracked_tools: &mut HashMap<String, (String, Value)>,
    logged_tools: &mut HashSet<String>,
) -> UpdateEffect {
    let kind = update["sessionUpdate"].as_str().unwrap_or("");
    match kind {
        "agent_message_chunk" => {
            let text = update["content"]["text"]
                .as_str()
                .or_else(|| update["text"].as_str())
                .unwrap_or("");
            if !text.is_empty() {
                return UpdateEffect {
                    text_chunk: Some(text.to_string()),
                    ..Default::default()
                };
            }
            UpdateEffect::default()
        }
        "tool_call" | "tool_call_update" => {
            let tc_id = update["toolCallId"].as_str().unwrap_or("").to_string();
            let incoming_name = update["name"]
                .as_str()
                .or_else(|| update["_meta"]["claudeCode"]["toolName"].as_str());
            let incoming_input = if update["rawInput"].as_object().is_some_and(|m| !m.is_empty()) {
                Some(update["rawInput"].clone())
            } else if update["args"].as_object().is_some_and(|m| !m.is_empty()) {
                Some(update["args"].clone())
            } else {
                None
            };

            let entry = tracked_tools
                .entry(tc_id.clone())
                .or_insert_with(|| (incoming_name.unwrap_or("tool").to_string(), json!({})));
            if let Some(n) = incoming_name {
                entry.0 = n.to_string();
            }
            if let Some(inp) = incoming_input {
                entry.1 = inp;
            }
            let tool_name = entry.0.clone();
            let tool_input = entry.1.clone();
            let has_args = tool_input.as_object().is_some_and(|m| !m.is_empty());
            let status = update["status"].as_str().unwrap_or("");

            // Emit a clean human-readable log line as soon as non-empty arguments are known,
            // or when a zero-argument tool completes.
            if !tc_id.is_empty() && !logged_tools.contains(&tc_id) && (has_args || status == "completed" || status == "in_progress") {
                if has_args || status == "completed" {
                    logged_tools.insert(tc_id);
                    let parsed = format_tool_call(
                        &tool_name,
                        &tool_input,
                        update["title"].as_str(),
                        update["kind"].as_str(),
                        update.get("locations"),
                    );
                    return UpdateEffect {
                        log: Some(parsed.log_line),
                        ..Default::default()
                    };
                }
            }
            UpdateEffect::default()
        }
        _ => UpdateEffect::default(),
    }
}

/// Processes a `session/update` notification for a running Relie session:
/// appends message text to `reply`, records clean formatted log lines, and emits
/// `session_activity` updates whenever the max-3-bullet summary changes.
fn process_session_update(
    s: &AppState,
    session_id: &str,
    update: &Value,
    tracked_tools: &mut HashMap<String, (String, Value)>,
    reply: &mut String,
) {
    let kind = update["sessionUpdate"].as_str().unwrap_or("");
    let (log_line, snap_change) = match kind {
        "agent_message_chunk" => {
            let text = update["content"]["text"]
                .as_str()
                .or_else(|| update["text"].as_str())
                .unwrap_or("");
            if text.is_empty() {
                return;
            }
            reply.push_str(text);
            let mut map = s.activity.lock();
            let act = map.entry(session_id.to_string()).or_default();
            act.on_message_chunk(text);
            (None, act.take_if_changed())
        }
        "agent_thought_chunk" => {
            let text = update["content"]["text"]
                .as_str()
                .or_else(|| update["text"].as_str())
                .unwrap_or("");
            if text.is_empty() {
                return;
            }
            let mut map = s.activity.lock();
            let act = map.entry(session_id.to_string()).or_default();
            act.on_thought_chunk(text);
            (None, act.take_if_changed())
        }
        "plan" | "plan_update" => {
            let entries = update["entries"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            let mut map = s.activity.lock();
            let act = map.entry(session_id.to_string()).or_default();
            let log = act.on_plan_update(entries);
            let snap = act.take_if_changed();
            (log, snap)
        }
        "tool_call" | "tool_call_update" => {
            let tc_id = update["toolCallId"].as_str().unwrap_or("").to_string();
            let incoming_name = update["name"]
                .as_str()
                .or_else(|| update["_meta"]["claudeCode"]["toolName"].as_str());
            let incoming_input = if update["rawInput"].as_object().is_some_and(|m| !m.is_empty()) {
                Some(update["rawInput"].clone())
            } else if update["args"].as_object().is_some_and(|m| !m.is_empty()) {
                Some(update["args"].clone())
            } else {
                None
            };

            let entry = tracked_tools
                .entry(tc_id.clone())
                .or_insert_with(|| (incoming_name.unwrap_or("tool").to_string(), json!({})));
            if let Some(n) = incoming_name {
                entry.0 = n.to_string();
            }
            if let Some(inp) = incoming_input {
                entry.1 = inp;
            }
            let tool_name = entry.0.clone();
            let tool_input = entry.1.clone();
            let status = update["status"].as_str().unwrap_or("");
            let err_detail = update["error"]["message"]
                .as_str()
                .or_else(|| update["error"].as_str());

            let mut map = s.activity.lock();
            let act = map.entry(session_id.to_string()).or_default();
            let log = act.on_tool_update(
                &tc_id,
                &tool_name,
                &tool_input,
                status,
                update["title"].as_str(),
                update["kind"].as_str(),
                update.get("locations"),
                err_detail,
            );
            let snap = act.take_if_changed();
            (log, snap)
        }
        _ => return,
    };

    if let Some(text) = log_line {
        emit(s, json!({ "type": "log", "session": session_id, "text": text }));
    }
    emit_activity_if_changed(s, session_id, snap_change);
}

/// Runs a single turn over ACP (`initialize` -> optional `authenticate` -> `session/new` ->
/// `session/set_model` / `session/set_config_option` -> `session/set_mode` -> `session/prompt`).
pub async fn run_turn(s: &AppState, session_id: &str, cfg: AcpTurnConfig<'_>) -> Result<String, String> {
    let (bin, args) = cli::acp_command(cfg.engine, cfg.dirs, Some(cfg.permission_mode))
        .ok_or_else(|| format!("Unknown engine \"{}\"", cfg.engine))?;
    run_turn_with_cmd(s, session_id, &bin, &args, cfg).await
}

/// Runs a single ACP turn using an explicit `(bin, args)` command.
pub async fn run_turn_with_cmd(
    s: &AppState,
    session_id: &str,
    bin: &str,
    args: &[String],
    cfg: AcpTurnConfig<'_>,
) -> Result<String, String> {
    let cargo_target = {
        let c = s.db.lock();
        crate::infra::db::batch_cargo_target_dir(&c, session_id)
    };
    let mut child = spawn_acp(bin, args, cfg.links_env, s, cargo_target.as_deref())?;
    let mut stdin = child.stdin.take().ok_or_else(|| "Failed to open ACP stdin".to_string())?;
    let stdout = child.stdout.take().ok_or_else(|| "Failed to open ACP stdout".to_string())?;
    let mut stderr = child.stderr.take().ok_or_else(|| "Failed to open ACP stderr".to_string())?;

    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf).await;
        buf
    });

    let mut lines = BufReader::new(stdout).lines();
    let mut tracked_tools: HashMap<String, (String, Value)> = HashMap::new();
    let mut logged_tools: HashSet<String> = HashSet::new();
    let mut reply = String::new();
    let auto_approve = matches!(cfg.permission_mode, "auto" | "bypassPermissions");
    let mut rpc_seq: i64 = 0;
    let mut next_id = || {
        rpc_seq += 1;
        rpc_seq
    };

    // 1. initialize
    let init_id = next_id();
    send_rpc(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": init_id,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {},
                "clientInfo": {
                    "name": "relie",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
    )
    .await?;

    let init_res = wait_for_response(
        s,
        session_id,
        &mut lines,
        &mut stdin,
        init_id,
        cfg.idle,
        auto_approve,
        &mut tracked_tools,
        &mut logged_tools,
        &mut reply,
    )
    .await?;

    // 2. authenticate (if the agent advertises authMethods, e.g. `agy acp` requires `oauth-personal`)
    if let Some(methods) = init_res["authMethods"].as_array().filter(|a| !a.is_empty()) {
        let method_id = methods
            .iter()
            .find_map(|m| m["id"].as_str().filter(|id| *id == "oauth-personal"))
            .or_else(|| methods[0]["id"].as_str())
            .unwrap_or("oauth-personal");
        let auth_id = next_id();
        send_rpc(
            &mut stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": auth_id,
                "method": "authenticate",
                "params": { "methodId": method_id }
            }),
        )
        .await?;
        wait_for_response(
            s,
            session_id,
            &mut lines,
            &mut stdin,
            auth_id,
            cfg.idle,
            auto_approve,
            &mut tracked_tools,
            &mut logged_tools,
            &mut reply,
        )
        .await?;
    }

    // 3. session/new (always a fresh session so context stays fast and compact)
    let new_id = next_id();
    let new_params = if cfg.engine == "claude" {
        let allowed = claude_tools(&cfg.grants.mcp, &cfg.grants.tools, &cfg.grants.read);
        let mut extra_args = serde_json::Map::new();
        // Claude in Chrome (`--chrome`) only when granted (@chrome, or a prompt with clear browser intent).
        // Its tools are deferred, but `--chrome` still injects ~25 KB (~6k tokens) of instructions into every
        // system prompt, so it must not be on by default.
        if cfg.grants.mcp.iter().any(|m| m == CHROME) {
            extra_args.insert("chrome".into(), Value::Null);
        }
        json!({
            "cwd": s.ws.display().to_string(),
            // Not through ACP's `mcpServers`: its schema can't carry `oauth`, `headersHelper`… and rejects partial
            // entries. The adapter merges `options.mcpServers` into claude's `--mcp-config` as-is.
            "mcpServers": [],
            "additionalDirectories": cfg.dirs,
            "_meta": {
                "claudeCode": {
                    "options": {
                        "mcpServers": cfg.claude_mcp,
                        "allowedTools": allowed,
                        "additionalDirectories": cfg.dirs,
                        "extraArgs": extra_args,
                        "disallowedTools": CLAUDE_DISALLOWED,
                        // Only the servers Relie granted (cfg.mcp_servers): user-level ones from ~/.claude.json
                        // (stitch, jira, meta-ads…) otherwise load in every session (~2.3k tokens). claude.ai
                        // connectors come from the account, not a config, so a turn that needs one can't be strict.
                        "strictMcpConfig": !cfg.claude_ai_connectors,
                        // An extra model call over the whole cached context at the end of each turn; Relie never shows it.
                        "promptSuggestions": false,
                        "settings": claude_session_settings(cfg.claude_ai_connectors),
                        "env": { "ENABLE_CLAUDEAI_MCP_SERVERS": if cfg.claude_ai_connectors { "true" } else { "false" } },
                    }
                }
            }
        })
    } else {
        json!({
            "cwd": s.ws.display().to_string(),
            "mcpServers": cfg.mcp_servers,
            "additionalDirectories": cfg.dirs,
        })
    };

    send_rpc(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": new_id,
            "method": "session/new",
            "params": new_params,
        }),
    )
    .await?;

    let new_res = match wait_for_response(
        s,
        session_id,
        &mut lines,
        &mut stdin,
        new_id,
        cfg.idle,
        auto_approve,
        &mut tracked_tools,
        &mut logged_tools,
        &mut reply,
    )
    .await
    {
        Ok(v) => v,
        // A bad MCP entry (missing field, odd shape) must not kill the turn: retry once with no MCP servers, so
        // the @mention just reads as plain text.
        Err(e) if e.contains("Invalid params") && has_mcp(&new_params) => {
            emit_session_log(
                s,
                session_id,
                format!("⚠ MCP servers left out of this turn (the agent rejected their config): {}", e.chars().take(160).collect::<String>()),
            );
            let retry_id = next_id();
            send_rpc(
                &mut stdin,
                &json!({ "jsonrpc": "2.0", "id": retry_id, "method": "session/new", "params": without_mcp(new_params) }),
            )
            .await?;
            wait_for_response(
                s,
                session_id,
                &mut lines,
                &mut stdin,
                retry_id,
                cfg.idle,
                auto_approve,
                &mut tracked_tools,
                &mut logged_tools,
                &mut reply,
            )
            .await?
        }
        Err(e) => return Err(e),
    };

    let acp_sid = new_res["sessionId"]
        .as_str()
        .ok_or_else(|| "ACP session/new did not return a sessionId".to_string())?
        .to_string();

    let _ = crate::infra::db::set_cli_id(&s.db.lock(), session_id, &acp_sid);

    let available_modes: Vec<String> = new_res["modes"]["availableModes"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m["id"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();

    // 4. Configure model (if specified and not "default")
    if let Some(m) = cfg
        .model
        .map(str::trim)
        .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("default"))
    {
        let model_req_id = next_id();
        let req = if cfg.engine == "claude" {
            json!({
                "jsonrpc": "2.0",
                "id": model_req_id,
                "method": "session/set_config_option",
                "params": {
                    "sessionId": acp_sid,
                    "configId": "model",
                    "value": m,
                }
            })
        } else {
            json!({
                "jsonrpc": "2.0",
                "id": model_req_id,
                "method": "session/set_model",
                "params": {
                    "sessionId": acp_sid,
                    "modelId": m,
                }
            })
        };
        send_rpc(&mut stdin, &req).await?;
        // Non-fatal if a user's saved model string isn't offered by the current account tier
        if let Err(e) = wait_for_response(
            s,
            session_id,
            &mut lines,
            &mut stdin,
            model_req_id,
            cfg.idle,
            auto_approve,
            &mut tracked_tools,
            &mut logged_tools,
            &mut reply,
        )
        .await
        {
            emit_session_log(
                s,
                session_id,
                format!("Note: model '{m}' could not be selected ({e}); using default."),
            );
        }
    }

    // 5. Configure permission mode (`session/set_mode`)
    let mode_to_set = resolve_acp_mode(cfg.permission_mode, &available_modes);
    let current_mode = new_res["modes"]["currentModeId"].as_str().unwrap_or("");
    if !mode_to_set.is_empty() && mode_to_set != current_mode {
        let mode_req_id = next_id();
        send_rpc(
            &mut stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": mode_req_id,
                "method": "session/set_mode",
                "params": {
                    "sessionId": acp_sid,
                    "modeId": mode_to_set,
                }
            }),
        )
        .await?;
        let _ = wait_for_response(
            s,
            session_id,
            &mut lines,
            &mut stdin,
            mode_req_id,
            cfg.idle,
            auto_approve,
            &mut tracked_tools,
            &mut logged_tools,
            &mut reply,
        )
        .await;
    }

    let agent_title = init_res["agentInfo"]["name"]
        .as_str()
        .unwrap_or(cfg.engine);
    let agent_ver = init_res["agentInfo"]["version"].as_str().unwrap_or("?");
    emit_session_log(
        s,
        session_id,
        format!("ACP {agent_title} {agent_ver} · {mode_to_set} · cwd {}", s.ws.display()),
    );

    // 6. Send `session/prompt` and stream updates until turn completion
    let prompt_id = next_id();
    send_rpc(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": prompt_id,
            "method": "session/prompt",
            "params": {
                "sessionId": acp_sid,
                "prompt": [
                    { "type": "text", "text": cfg.prompt }
                ]
            }
        }),
    )
    .await?;

    let prompt_res = wait_for_response(
        s,
        session_id,
        &mut lines,
        &mut stdin,
        prompt_id,
        cfg.idle,
        auto_approve,
        &mut tracked_tools,
        &mut logged_tools,
        &mut reply,
    )
    .await;

    // Close stdin so the ACP agent process shuts down cleanly.
    drop(stdin);

    match prompt_res {
        Ok(res) => {
            let trimmed = reply.trim().to_string();
            if !trimmed.is_empty() {
                Ok(trimmed)
            } else if let Some(fallback) = res["text"].as_str().or_else(|| res["response"].as_str()) {
                Ok(fallback.trim().to_string())
            } else {
                Ok("Done.".to_string())
            }
        }
        Err(err) => {
            let stderr_out = tokio::time::timeout(Duration::from_millis(500), stderr_task)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            if err.contains("ACP stream closed") && !stderr_out.trim().is_empty() {
                Err(stderr_out.trim().to_string())
            } else {
                Err(err)
            }
        }
    }
}

/// Reads JSON-RPC lines from `stdout`, dispatching `session/update` notifications and
/// `session/request_permission` callbacks until the response for `target_id` arrives.
#[allow(clippy::too_many_arguments)]
/// Whether `session/new` params carry any MCP server (ACP `mcpServers` or claude's own `options.mcpServers`).
fn has_mcp(params: &Value) -> bool {
    let acp = params["mcpServers"].as_array().is_some_and(|a| !a.is_empty());
    let native = params["_meta"]["claudeCode"]["options"]["mcpServers"].as_object().is_some_and(|m| !m.is_empty());
    acp || native
}

/// The same `session/new` params with every MCP server removed.
fn without_mcp(mut params: Value) -> Value {
    params["mcpServers"] = json!([]);
    if let Some(opts) = params.pointer_mut("/_meta/claudeCode/options").and_then(Value::as_object_mut) {
        opts.insert("mcpServers".into(), json!({}));
    }
    params
}

async fn wait_for_response(
    s: &AppState,
    session_id: &str,
    lines: &mut Lines<BufReader<ChildStdout>>,
    stdin: &mut ChildStdin,
    target_id: i64,
    idle: Duration,
    auto_approve: bool,
    tracked_tools: &mut HashMap<String, (String, Value)>,
    _logged_tools: &mut HashSet<String>,
    reply: &mut String,
) -> Result<Value, String> {
    loop {
        let line = match tokio::time::timeout(idle, lines.next_line()).await {
            Ok(Ok(Some(l))) => l,
            Ok(Ok(None)) => return Err("ACP stream closed unexpectedly".into()),
            Ok(Err(e)) => return Err(format!("ACP read error: {e}")),
            Err(_) if approvals::waiting(s, session_id) => continue,
            Err(_) => {
                return Err(format!(
                    "Stopped: the agent had no ACP activity for {} min, so it looked stuck. (Settings → Agent idle limit)",
                    idle.as_secs() / 60
                ))
            }
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        // 1. Incoming request from the ACP agent to Relie (has both `id` and `method`)
        if msg.get("id").is_some() && msg.get("method").is_some() {
            let req_id = msg["id"].clone();
            let method = msg["method"].as_str().unwrap_or("");
            if method == "session/request_permission" {
                let params = &msg["params"];
                let (tool_name, mut input) = normalize_permission_request(params, tracked_tools);
                // Installs, system changes, persistence and download-and-run always go to the user, even in auto /
                // bypass mode (domain::command_policy: an EDR would pin them on Relie).
                let hold = crate::domain::command_policy::hold_reason_for(&input);
                if let (Some(why), Some(obj)) = (hold, input.as_object_mut()) {
                    obj.insert("relie_policy".into(), Value::String(crate::domain::command_policy::hold_summary(why)));
                    emit_session_log(s, session_id, format!("! Held for your approval: this command {why}."));
                }
                let allow = if auto_approve && hold.is_none() && tool_name != "AskUserQuestion" && tool_name != "ask_question" {
                    true
                } else {
                    let parsed = format_tool_call(&tool_name, &input, params["title"].as_str(), None, None);
                    {
                        let snap = {
                            let mut map = s.activity.lock();
                            let act = map.entry(session_id.to_string()).or_default();
                            act.set_waiting_approval(Some(parsed.active_label.clone()));
                            act.take_if_changed()
                        };
                        emit_activity_if_changed(s, session_id, snap);
                    }
                    emit_session_log(
                        s,
                        session_id,
                        format!("? Waiting for approval: {}", parsed.log_line),
                    );
                    let decision = approvals::ask(s, session_id, &tool_name, input).await;
                    {
                        let snap = {
                            let mut map = s.activity.lock();
                            let act = map.entry(session_id.to_string()).or_default();
                            act.set_waiting_approval(None);
                            act.take_if_changed()
                        };
                        emit_activity_if_changed(s, session_id, snap);
                    }
                    decision["behavior"].as_str() == Some("allow")
                };
                let options = params["options"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                send_permission_reply(stdin, req_id, options, allow).await?;
            } else {
                // Unknown agent->client request: return standard JSON-RPC Method Not Found (-32601)
                send_method_not_found(stdin, req_id, method).await?;
            }
            continue;
        }

        // 2. Notification from the ACP agent (`method` present, no `id`)
        if let Some(method) = msg["method"].as_str() {
            if method == "session/update" {
                let update = &msg["params"]["update"];
                // claude-agent-acp forwards the SDK's rate_limit_event on a usage_update (app::limits).
                if let Some(info) = update["_meta"].get("_claude/rateLimit").filter(|v| v.is_object()) {
                    crate::app::limits::record_claude(s, info);
                }
                process_session_update(s, session_id, update, tracked_tools, reply);
            }
            continue;
        }

        // 3. Response to a request sent by Relie (`id` matches `target_id`)
        if msg["id"].as_i64() == Some(target_id) {
            return match msg.get("error") {
                Some(err) => Err(extract_rpc_error(err)),
                None => Ok(msg["result"].clone()),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_ai_connectors_only_disabled_when_not_granted() {
        assert_eq!(claude_session_settings(false)["disableClaudeAiConnectors"], json!(true));
        // A granted connector (e.g. "claude.ai Atlassian Rovo") must not be blocked by the setting.
        assert_eq!(claude_session_settings(true)["disableClaudeAiConnectors"], json!(false));
    }

    #[test]
    fn strips_mcp_for_retry() {
        let claude = json!({ "mcpServers": [], "_meta": { "claudeCode": { "options": { "mcpServers": { "atlassian": { "type": "http" } }, "allowedTools": ["x"] } } } });
        assert!(has_mcp(&claude));
        let c = without_mcp(claude);
        assert!(!has_mcp(&c));
        assert_eq!(c["_meta"]["claudeCode"]["options"]["allowedTools"], json!(["x"]));
        let agy = json!({ "cwd": ".", "mcpServers": [{ "type": "http", "name": "a", "url": "u" }] });
        assert!(has_mcp(&agy));
        assert!(!has_mcp(&without_mcp(agy)));
        assert!(!has_mcp(&json!({ "mcpServers": [] })));
    }

    #[test]
    fn resolve_modes_across_claude_and_agy() {
        let claude_modes: Vec<String> = ["default", "acceptEdits", "plan", "auto", "bypassPermissions"]
            .into_iter()
            .map(String::from)
            .collect();
        let agy_modes: Vec<String> = ["default", "accept-edits", "plan"]
            .into_iter()
            .map(String::from)
            .collect();

        assert_eq!(resolve_acp_mode("acceptEdits", &claude_modes), "acceptEdits");
        assert_eq!(resolve_acp_mode("acceptEdits", &agy_modes), "accept-edits");
        assert_eq!(resolve_acp_mode("auto", &claude_modes), "auto");
        assert_eq!(resolve_acp_mode("auto", &agy_modes), "accept-edits");
        assert_eq!(resolve_acp_mode("bypassPermissions", &claude_modes), "acceptEdits");
        assert_eq!(resolve_acp_mode("bypassPermissions", &agy_modes), "accept-edits");
    }

    #[test]
    fn select_permission_option_picks_allow_or_reject() {
        let opts = vec![
            json!({ "optionId": "allow", "name": "Allow", "kind": "allow_once" }),
            json!({ "optionId": "allow_always", "name": "Always Allow", "kind": "allow_always" }),
            json!({ "optionId": "reject", "name": "Reject", "kind": "reject_once" }),
        ];
        assert_eq!(select_permission_option(&opts, true), "allow");
        assert_eq!(select_permission_option(&opts, false), "reject");
    }

    #[test]
    fn normalize_permission_request_maps_agy_and_claude_fields() {
        let tracked = HashMap::new();
        let agy_req = json!({
            "toolCall": {
                "toolCallId": "tc1",
                "name": "run_command",
                "title": "Running `git status`",
                "rawInput": { "CommandLine": "git status" }
            }
        });
        let (name, input) = normalize_permission_request(&agy_req, &tracked);
        assert_eq!(name, "run_command");
        assert_eq!(input["command"], "git status");

        let claude_req = json!({
            "toolCall": {
                "toolCallId": "tc2",
                "_meta": { "claudeCode": { "toolName": "Edit" } },
                "rawInput": { "file_path": "C:/repo/src/main.rs" }
            }
        });
        let (c_name, c_input) = normalize_permission_request(&claude_req, &tracked);
        assert_eq!(c_name, "Edit");
        assert_eq!(c_input["file_path"], "C:/repo/src/main.rs");
    }

    #[test]
    fn session_update_streams_text_and_dedupes_tool_calls() {
        let mut tracked = HashMap::new();
        let mut logged = HashSet::new();

        // 1. Claude-style pending tool_call with empty rawInput waits for tool_call_update
        let pending = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "toolu_1",
            "name": "Read",
            "rawInput": {},
            "status": "pending"
        });
        assert_eq!(parse_session_update(&pending, &mut tracked, &mut logged).log, None);

        // 2. Refinement carries rawInput -> emits clean formatted read log once
        let refined = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "toolu_1",
            "rawInput": { "file_path": "Cargo.toml" }
        });
        assert_eq!(
            parse_session_update(&refined, &mut tracked, &mut logged).log.as_deref(),
            Some("📄 Read Cargo.toml")
        );

        // 3. Completion update for same toolCallId does not duplicate log
        let done = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "toolu_1",
            "status": "completed"
        });
        assert_eq!(parse_session_update(&done, &mut tracked, &mut logged).log, None);

        // 4. AGY-style immediate tool_call with args logs immediately
        let agy_tc = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_99",
            "name": "run_command",
            "args": { "CommandLine": "cargo test" },
            "status": "in_progress"
        });
        assert_eq!(
            parse_session_update(&agy_tc, &mut tracked, &mut logged).log.as_deref(),
            Some("⚡ Run cargo test")
        );

        // 5. Agent message chunks stream text
        let chunk = json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": "Hello ACP!" }
        });
        assert_eq!(
            parse_session_update(&chunk, &mut tracked, &mut logged).text_chunk.as_deref(),
            Some("Hello ACP!")
        );
    }

    #[tokio::test]
    async fn full_acp_handshake_and_permission_roundtrip() {
        let ws = std::env::temp_dir().join(format!("relie-acp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let db = crate::infra::db::open(&ws).unwrap();
        crate::infra::db::create_session(&db, "sess-acp", "ACP Test", "agy", None, "now").unwrap();
        let s = AppState {
            ws: ws.clone(),
            db: std::sync::Arc::new(parking_lot::Mutex::new(db)),
            procs: Default::default(),
            events: tokio::sync::broadcast::channel(32).0,
            sse: Default::default(),
            mcp: Default::default(),
            port: 0,
            token: "tok".into(), agent_token: "agent-tok".into(), talk_token: "talk-tok".into(), session_tokens: Default::default(),
            settings: Default::default(),
            approvals: Default::default(),
            queues: Default::default(),
            activity: Default::default(),
        };

        // Mock ACP server in node: handles initialize -> authenticate -> session/new ->
        // session/set_model -> session/set_mode -> session/prompt (with tool_call + request_permission + message chunks)
        let mock_js = r#"
            const rl = require('readline').createInterface({ input: process.stdin });
            const send = (obj) => process.stdout.write(JSON.stringify(obj) + '\n');
            rl.on('line', (line) => {
                const msg = JSON.parse(line);
                if (msg.method === 'initialize') {
                    send({ jsonrpc: '2.0', id: msg.id, result: {
                        protocolVersion: 1,
                        agentInfo: { name: 'MockACP', version: '1.0' },
                        authMethods: [{ id: 'oauth-personal' }]
                    }});
                } else if (msg.method === 'authenticate') {
                    send({ jsonrpc: '2.0', id: msg.id, result: {} });
                } else if (msg.method === 'session/new') {
                    send({ jsonrpc: '2.0', id: msg.id, result: {
                        sessionId: 'acp-sess-42',
                        modes: { currentModeId: 'default', availableModes: [{ id: 'default' }, { id: 'accept-edits' }] }
                    }});
                } else if (msg.method === 'session/set_model' || msg.method === 'session/set_config_option' || msg.method === 'session/set_mode') {
                    send({ jsonrpc: '2.0', id: msg.id, result: {} });
                } else if (msg.method === 'session/prompt') {
                    send({ jsonrpc: '2.0', method: 'session/update', params: {
                        sessionId: 'acp-sess-42',
                        update: { sessionUpdate: 'tool_call', toolCallId: 'tc_1', name: 'run_command', rawInput: { CommandLine: 'echo hi' }, status: 'in_progress' }
                    }});
                    // Ask Relie for permission (id: 900)
                    send({ jsonrpc: '2.0', id: 900, method: 'session/request_permission', params: {
                        sessionId: 'acp-sess-42',
                        toolCall: { toolCallId: 'tc_1', name: 'run_command', rawInput: { CommandLine: 'echo hi' } },
                        options: [
                            { optionId: 'allow_once_id', name: 'Allow', kind: 'allow_once' },
                            { optionId: 'reject_once_id', name: 'Reject', kind: 'reject_once' }
                        ]
                    }});
                    global.promptId = msg.id;
                } else if (msg.id === 900) {
                    const chosen = msg.result.outcome.optionId;
                    send({ jsonrpc: '2.0', method: 'session/update', params: {
                        sessionId: 'acp-sess-42',
                        update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'Approved with ' + chosen } }
                    }});
                    send({ jsonrpc: '2.0', id: global.promptId, result: { stopReason: 'end_turn' } });
                }
            });
        "#;

        // Spawn a background task that approves the permission request as soon as it arrives in `s.approvals`
        let s_approver = s.clone();
        tokio::spawn(async move {
            loop {
                let list = crate::app::approvals::list(&s_approver);
                if let Some(first) = list.as_array().and_then(|a| a.first()) {
                    if let Some(qid) = first["id"].as_str() {
                        let _ = crate::app::approvals::answer(&s_approver, qid, true, None, None);
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        });

        let grants = Grants::default();
        let script = ws.join("mock-acp-handshake.js");
        std::fs::write(&script, mock_js).unwrap();
        let args = vec![script.display().to_string()];
        let out = run_turn_with_cmd(
            &s,
            "sess-acp",
            "node",
            &args,
            AcpTurnConfig {
                engine: "claude",
                prompt: "Hello",
                dirs: &[],
                grants: &grants,
                permission_mode: "acceptEdits",
                model: Some("sonnet"),
                links_env: "[]",
                idle: Duration::from_secs(60),
                mcp_servers: &[],
                claude_mcp: &serde_json::Map::new(),
                claude_ai_connectors: false,
            },
        )
        .await
        .unwrap();

        assert_eq!(out, "Approved with allow_once_id");
        let meta = crate::infra::db::session_meta(&s.db.lock(), "sess-acp").unwrap();
        assert_eq!(meta.cli_id.as_deref(), Some("acp-sess-42"));
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn persistent_acp_client_multi_turn_and_rollover() {
        let ws = std::env::temp_dir().join(format!("relie-acp-client-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();

        let mock_js = r#"
            const rl = require('readline').createInterface({ input: process.stdin });
            const send = (obj) => process.stdout.write(JSON.stringify(obj) + '\n');
            let sessSeq = 0;
            rl.on('line', (line) => {
                const msg = JSON.parse(line);
                if (msg.method === 'initialize') {
                    send({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: 1, authMethods: [] } });
                } else if (msg.method === 'session/new') {
                    sessSeq += 1;
                    send({ jsonrpc: '2.0', id: msg.id, result: {
                        sessionId: 'acp-talk-' + sessSeq,
                        modes: { currentModeId: 'bypassPermissions', availableModes: [{ id: 'bypassPermissions' }] }
                    }});
                } else if (msg.method === 'session/set_config_option' || msg.method === 'session/set_model') {
                    send({ jsonrpc: '2.0', id: msg.id, result: {} });
                } else if (msg.method === 'session/prompt') {
                    const sid = msg.params.sessionId;
                    const text = msg.params.prompt[0].text;
                    send({ jsonrpc: '2.0', method: 'session/update', params: {
                        sessionId: sid,
                        update: { sessionUpdate: 'tool_call', toolCallId: 'tc_' + msg.id, name: 'list_sessions', rawInput: { include_closed: false }, status: 'completed' }
                    }});
                    send({ jsonrpc: '2.0', method: 'session/update', params: {
                        sessionId: sid,
                        update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: sid + ':' + text } }
                    }});
                    send({ jsonrpc: '2.0', id: msg.id, result: { stopReason: 'end_turn', usage: { inputTokens: 10, outputTokens: 5 } } });
                }
            });
        "#;

        let script = ws.join("mock-acp-persistent.js");
        std::fs::write(&script, mock_js).unwrap();
        let args = vec![script.display().to_string()];
        let mut client = AcpClient::connect("node", &args, &ws, 0, "tok", "[]", Duration::from_secs(60))
            .await
            .unwrap();
        assert!(client.is_alive());

        let sid1 = client
            .new_session("claude", json!({ "cwd": ws.display().to_string(), "mcpServers": [] }), Some("haiku"), "bypassPermissions", Duration::from_secs(60))
            .await
            .unwrap();
        assert_eq!(sid1, "acp-talk-1");

        let mut deltas = String::new();
        let mut tools = Vec::new();
        let r1 = client
            .prompt_stream(&sid1, "hello", Duration::from_secs(60), |d| deltas.push_str(d), |t| tools.push(t.to_string()))
            .await
            .unwrap();
        assert_eq!(r1.text, "acp-talk-1:hello");
        assert_eq!(deltas, "acp-talk-1:hello");
        assert_eq!(tools.len(), 1);
        assert_eq!(r1.input_tokens, 10);
        assert_eq!(r1.output_tokens, 5);

        // Rollover via session/new on the same warm process
        let sid2 = client
            .new_session("claude", json!({ "cwd": ws.display().to_string(), "mcpServers": [] }), Some("haiku"), "bypassPermissions", Duration::from_secs(60))
            .await
            .unwrap();
        assert_eq!(sid2, "acp-talk-2");
        let r2 = client
            .prompt_stream(&sid2, "after-compact", Duration::from_secs(60), |_| {}, |_| {})
            .await
            .unwrap();
        assert_eq!(r2.text, "acp-talk-2:after-compact");

        let _ = std::fs::remove_dir_all(&ws);
    }
}
