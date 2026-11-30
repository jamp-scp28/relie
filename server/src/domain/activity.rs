//! Live ACP activity formatting and 3-bullet smart summaries.
//!
//! Turns raw ACP `session/update` payloads (`tool_call`, `tool_call_update`, `plan`,
//! `agent_message_chunk`, `agent_thought_chunk`) into human-readable log lines and a
//! concise, max-3-bullet live summary of what the agent is doing and changing.
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Maximum formatted log lines retained per session turn.
pub const MAX_ACTIVITY_LOGS: usize = 200;
/// Maximum smart summary bullet points exposed to the UI.
pub const MAX_SUMMARY_BULLETS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Read,
    Edit,
    Write,
    Delete,
    Search,
    Execute,
    Web,
    Subagent,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandStatus {
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedToolCall {
    pub kind: ToolKind,
    pub log_line: String,
    pub active_label: String,
    pub path: Option<String>,
    pub command: Option<String>,
    pub search: Option<String>,
}

/// Wire-ready snapshot returned on `GET /api/sessions/{id}` and `session_activity` SSE events.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionActivitySnapshot {
    pub bullets: Vec<String>,
    pub files_changed: Vec<String>,
    pub active_step: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub logs: Vec<String>,
}

/// Truncates `text` cleanly at a char boundary with an ellipsis if longer than `max_chars`.
pub fn clip_chars(text: &str, max_chars: usize) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() <= max_chars {
        return single;
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = single.chars().take(keep).collect();
    out.push('…');
    out
}

/// Shortens a filesystem path to at most its last two segments (`dir/file.rs`), normalizing `\`.
pub fn short_path(raw: &str) -> String {
    let normalized = raw.trim().replace('\\', "/");
    let parts: Vec<&str> = normalized.split('/').filter(|p| !p.is_empty()).collect();
    match parts.len() {
        0 => String::new(),
        1 => parts[0].to_string(),
        n => {
            let parent = parts[n - 2];
            let file = parts[n - 1];
            if parent.ends_with(':') {
                file.to_string()
            } else {
                format!("{parent}/{file}")
            }
        }
    }
}

fn str_at<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn u64_at(v: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_u64))
}

fn extract_path(input: &Value, locations: Option<&Value>) -> Option<String> {
    const PATH_KEYS: &[&str] = &[
        "Path",
        "path",
        "file_path",
        "TargetFile",
        "AbsolutePath",
        "File",
        "DirectoryPath",
        "SearchPath",
        "target_file",
        "file",
    ];
    if let Some(p) = str_at(input, PATH_KEYS) {
        return Some(p.to_string());
    }
    locations
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|loc| str_at(loc, &["path", "file_path", "Path"]))
        .map(String::from)
}

fn classify_tool(name: &str, acp_kind: Option<&str>) -> ToolKind {
    let lower = name.to_ascii_lowercase();
    let short_name = lower.rsplit("::").next().unwrap_or(&lower);
    match short_name {
        "read_file" | "read" | "view_file" | "view_file_outline" | "view_code_item"
        | "get_file_content" | "read_terminal" => return ToolKind::Read,
        "write_file" | "write" | "write_to_file" | "create_file" => return ToolKind::Write,
        "edit_file" | "edit" | "multiedit" | "multi_edit" | "notebookedit"
        | "replace_file_content" | "multi_replace_file_content" => return ToolKind::Edit,
        "delete_file" | "remove_file" => return ToolKind::Delete,
        "grep" | "grep_search" | "glob" | "find_by_name" | "list_dir" | "search_files" | "ls" => {
            return ToolKind::Search
        }
        "run_command" | "bash" | "powershell" | "execute" | "command_status"
        | "send_command_input" => return ToolKind::Execute,
        "search_web" | "websearch" | "webfetch" | "web_search" | "web_fetch" | "read_url_content" => {
            return ToolKind::Web
        }
        "invoke_subagent" | "agent" | "task" | "swarm" => return ToolKind::Subagent,
        _ => {}
    }
    match acp_kind.unwrap_or("").to_ascii_lowercase().as_str() {
        "read" => ToolKind::Read,
        "edit" => ToolKind::Edit,
        "delete" => ToolKind::Delete,
        "search" => ToolKind::Search,
        "execute" => ToolKind::Execute,
        "fetch" => ToolKind::Web,
        _ => ToolKind::Other,
    }
}

fn compact_kv(input: &Value) -> String {
    let Some(obj) = input.as_object() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for (k, v) in obj {
        if matches!(k.as_str(), "toolSummary" | "ArtifactMetadata" | "WaitMsBeforeAsync" | "Overwrite") {
            continue;
        }
        let val = match v {
            Value::Null => continue,
            Value::String(s) if s.trim().is_empty() => continue,
            Value::String(s) => clip_chars(s, 48),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => n.to_string(),
            Value::Array(a) if a.is_empty() => continue,
            Value::Array(a) => format!("[{} items]", a.len()),
            Value::Object(m) if m.is_empty() => continue,
            Value::Object(m) => format!("{{{} keys}}", m.len()),
        };
        parts.push(format!("{k}={val}"));
        if parts.len() >= 3 {
            break;
        }
    }
    clip_chars(&parts.join(", "), 100)
}

/// Converts a raw ACP tool call into a readable log line and structured metadata.
pub fn format_tool_call(
    name: &str,
    input: &Value,
    title: Option<&str>,
    acp_kind: Option<&str>,
    locations: Option<&Value>,
) -> ParsedToolCall {
    let kind = classify_tool(name, acp_kind);
    let raw_path = extract_path(input, locations);
    let spath = raw_path.as_deref().map(short_path).filter(|s| !s.is_empty());
    let summary_hint = str_at(input, &["toolSummary", "description"])
        .or_else(|| title.map(str::trim).filter(|t| !t.is_empty() && *t != name));

    match kind {
        ToolKind::Read => {
            let target = spath.clone().unwrap_or_else(|| "file".into());
            let range = match (
                u64_at(input, &["StartLine", "start_line", "offset"]),
                u64_at(input, &["EndLine", "end_line", "limit"]),
            ) {
                (Some(s), Some(e)) => format!(" (L{s}–{e})"),
                (Some(s), None) => format!(" (from L{s})"),
                _ => String::new(),
            };
            ParsedToolCall {
                kind,
                log_line: format!("📄 Read {target}{range}"),
                active_label: format!("Reading {target}"),
                path: spath,
                command: None,
                search: None,
            }
        }
        ToolKind::Edit => {
            let target = spath.clone().unwrap_or_else(|| "file".into());
            let range = match (
                u64_at(input, &["StartLine", "start_line"]),
                u64_at(input, &["EndLine", "end_line"]),
            ) {
                (Some(s), Some(e)) => format!(" (L{s}–{e})"),
                _ => String::new(),
            };
            ParsedToolCall {
                kind,
                log_line: format!("✎ Edit {target}{range}"),
                active_label: format!("Editing {target}"),
                path: spath,
                command: None,
                search: None,
            }
        }
        ToolKind::Write => {
            let target = spath.clone().unwrap_or_else(|| "file".into());
            ParsedToolCall {
                kind,
                log_line: format!("✎ Write {target}"),
                active_label: format!("Writing {target}"),
                path: spath,
                command: None,
                search: None,
            }
        }
        ToolKind::Delete => {
            let target = spath.clone().unwrap_or_else(|| "file".into());
            ParsedToolCall {
                kind,
                log_line: format!("🗑 Delete {target}"),
                active_label: format!("Deleting {target}"),
                path: spath,
                command: None,
                search: None,
            }
        }
        ToolKind::Search => {
            let query = str_at(input, &["Query", "query", "pattern", "Pattern", "glob", "PatternMatches"])
                .map(|q| clip_chars(q, 52));
            let lower = name.to_ascii_lowercase();
            if lower.contains("list") || lower == "ls" {
                let target = spath.clone().unwrap_or_else(|| "workspace".into());
                return ParsedToolCall {
                    kind,
                    log_line: format!("📁 List {target}"),
                    active_label: format!("Listing {target}"),
                    path: spath,
                    command: None,
                    search: Some(target),
                };
            }
            let q_label = query.clone().unwrap_or_else(|| "files".into());
            let in_part = spath.as_deref().map(|p| format!(" in {p}")).unwrap_or_default();
            ParsedToolCall {
                kind,
                log_line: format!("🔎 Search \"{q_label}\"{in_part}"),
                active_label: format!("Searching \"{q_label}\""),
                path: spath,
                command: None,
                search: Some(q_label),
            }
        }
        ToolKind::Execute => {
            let cmd = str_at(input, &["CommandLine", "command", "Command", "cmd"])
                .map(|c| clip_chars(c, 84));
            let label = match (summary_hint, cmd.as_deref()) {
                (Some(sum), Some(c)) if !sum.eq_ignore_ascii_case(c) => {
                    format!("{} · {}", clip_chars(sum, 44), clip_chars(c, 52))
                }
                (Some(sum), _) => clip_chars(sum, 84),
                (None, Some(c)) => c.to_string(),
                (None, None) => name.to_string(),
            };
            let cmd_short = cmd
                .or_else(|| summary_hint.map(|s| clip_chars(s, 64)))
                .unwrap_or_else(|| name.to_string());
            ParsedToolCall {
                kind,
                log_line: format!("⚡ Run {label}"),
                active_label: format!("Running {}", clip_chars(&cmd_short, 56)),
                path: None,
                command: Some(cmd_short),
                search: None,
            }
        }
        ToolKind::Web => {
            let q = str_at(input, &["query", "Query", "url", "Url"])
                .map(|s| clip_chars(s, 72))
                .or_else(|| summary_hint.map(|s| clip_chars(s, 72)))
                .unwrap_or_else(|| name.to_string());
            let prefix = if name.to_ascii_lowercase().contains("fetch") || q.starts_with("http") {
                "🌐 Fetch"
            } else {
                "🌐 Web search"
            };
            ParsedToolCall {
                kind,
                log_line: format!("{prefix} {q}"),
                active_label: format!("Web: {}", clip_chars(&q, 52)),
                path: None,
                command: None,
                search: Some(q),
            }
        }
        ToolKind::Subagent => {
            let role = str_at(input, &["Role", "description", "TypeName", "subagent_type"])
                .or(summary_hint)
                .map(|s| clip_chars(s, 64))
                .unwrap_or_else(|| "helper".into());
            ParsedToolCall {
                kind,
                log_line: format!("🤖 Subagent: {role}"),
                active_label: format!("Subagent: {role}"),
                path: None,
                command: None,
                search: None,
            }
        }
        ToolKind::Other => {
            let detail = summary_hint
                .map(|s| clip_chars(s, 84))
                .unwrap_or_else(|| compact_kv(input));
            let clean_name = name.strip_prefix("mcp__").unwrap_or(name);
            let log_line = if detail.is_empty() {
                format!("⚙ {clean_name}")
            } else if summary_hint.is_some() {
                format!("⚙ {detail}")
            } else {
                format!("⚙ {clean_name} ({detail})")
            };
            ParsedToolCall {
                kind,
                log_line,
                active_label: if detail.is_empty() {
                    clean_name.to_string()
                } else {
                    clip_chars(&detail, 60)
                },
                path: spath,
                command: None,
                search: None,
            }
        }
    }
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !item.is_empty() && !list.iter().any(|x| x == &item) {
        list.push(item);
    }
}

fn format_file_list(files: &[String]) -> String {
    match files.len() {
        0 => String::new(),
        1 => files[0].clone(),
        2 | 3 => files.join(", "),
        n => format!("{}, {}, {} (+{} more)", files[0], files[1], files[2], n - 3),
    }
}

fn clean_prose_line(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Strip markdown heading/bullet prefixes and bold markers.
    let no_prefix = trimmed
        .trim_start_matches(['#', '-', '*', '•', '>', ' '])
        .replace("**", "")
        .replace('`', "");
    let normalized = no_prefix.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() < 14 {
        return None;
    }
    // Skip lines that look like JSON/code punctuation rather than natural language.
    if normalized.starts_with('{') || normalized.starts_with('[') || normalized.starts_with('<') {
        return None;
    }
    Some(clip_chars(&normalized, 108))
}

/// Stateful tracker for one ACP turn (or preserved last turn) producing clean logs and <= 3 bullets.
#[derive(Debug, Default)]
pub struct TurnActivity {
    active_tools: Vec<(String, ParsedToolCall)>,
    logged_tools: HashSet<String>,
    tool_kinds: HashMap<String, ParsedToolCall>,
    edited_files: Vec<String>,
    read_files: Vec<String>,
    searches: Vec<String>,
    commands: Vec<(String, String, CommandStatus)>,
    plan_steps: Vec<(String, String)>,
    last_plan_logged: Option<String>,
    latest_note: Option<String>,
    msg_buf: String,
    thought_buf: String,
    in_code_fence: bool,
    in_control_tag: bool,
    waiting_approval: Option<String>,
    pub logs: Vec<String>,
    last_snapshot_sig: String,
}

impl TurnActivity {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_log(&mut self, line: String) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.logs.last().is_some_and(|last| last == trimmed) {
            return;
        }
        if self.logs.len() >= MAX_ACTIVITY_LOGS {
            let overflow = self.logs.len() + 1 - MAX_ACTIVITY_LOGS;
            self.logs.drain(0..overflow);
        }
        self.logs.push(trimmed.to_string());
    }

    pub fn set_waiting_approval(&mut self, label: Option<String>) {
        self.waiting_approval = label;
    }

    pub fn on_tool_update(
        &mut self,
        tc_id: &str,
        name: &str,
        input: &Value,
        status: &str,
        title: Option<&str>,
        acp_kind: Option<&str>,
        locations: Option<&Value>,
        error_detail: Option<&str>,
    ) -> Option<String> {
        let parsed = format_tool_call(name, input, title, acp_kind, locations);
        let has_args = input.as_object().is_some_and(|m| !m.is_empty())
            || title.is_some_and(|t| !t.trim().is_empty())
            || locations.and_then(Value::as_array).is_some_and(|a| !a.is_empty());

        let is_done = matches!(status, "completed" | "failed" | "error" | "cancelled");
        let is_failed = matches!(status, "failed" | "error");

        if !tc_id.is_empty() {
            self.tool_kinds.insert(tc_id.to_string(), parsed.clone());
            if is_done {
                self.active_tools.retain(|(id, _)| id != tc_id);
            } else if has_args || status == "in_progress" {
                if let Some(slot) = self.active_tools.iter_mut().find(|(id, _)| id == tc_id) {
                    slot.1 = parsed.clone();
                } else {
                    self.active_tools.push((tc_id.to_string(), parsed.clone()));
                }
            }
        }

        let mut emitted = None;
        if !tc_id.is_empty() && !self.logged_tools.contains(tc_id) && (has_args || status == "completed" || is_failed) {
            self.logged_tools.insert(tc_id.to_string());
            match parsed.kind {
                ToolKind::Edit | ToolKind::Write | ToolKind::Delete => {
                    if let Some(p) = &parsed.path {
                        let entry = if parsed.kind == ToolKind::Delete {
                            format!("{p} (deleted)")
                        } else {
                            p.clone()
                        };
                        push_unique(&mut self.edited_files, entry);
                    }
                }
                ToolKind::Read => {
                    if let Some(p) = &parsed.path {
                        push_unique(&mut self.read_files, p.clone());
                    }
                }
                ToolKind::Search => {
                    if let Some(q) = &parsed.search {
                        push_unique(&mut self.searches, q.clone());
                    }
                }
                ToolKind::Execute => {
                    let cmd_label = parsed.command.clone().unwrap_or_else(|| parsed.active_label.clone());
                    let st = if is_failed {
                        CommandStatus::Failed
                    } else if status == "completed" {
                        CommandStatus::Succeeded
                    } else {
                        CommandStatus::Running
                    };
                    self.commands.push((tc_id.to_string(), cmd_label, st));
                }
                _ => {}
            }
            self.push_log(parsed.log_line.clone());
            emitted = Some(parsed.log_line.clone());
        } else if !tc_id.is_empty() && parsed.kind == ToolKind::Execute && is_done {
            let next_status = if is_failed {
                CommandStatus::Failed
            } else {
                CommandStatus::Succeeded
            };
            if let Some(cmd) = self.commands.iter_mut().find(|(id, _, _)| id == tc_id) {
                cmd.2 = next_status;
            }
        }

        if is_failed && !tc_id.is_empty() {
            let label = self
                .tool_kinds
                .get(tc_id)
                .map(|p| p.active_label.as_str())
                .unwrap_or(name);
            let fail_line = match error_detail.map(str::trim).filter(|s| !s.is_empty()) {
                Some(why) => format!("✗ {label} failed: {}", clip_chars(why, 80)),
                None => format!("✗ {label} failed"),
            };
            self.push_log(fail_line.clone());
            emitted = Some(fail_line);
        }

        emitted
    }

    pub fn on_plan_update(&mut self, entries: &[Value]) -> Option<String> {
        let mut parsed = Vec::new();
        for entry in entries {
            let content = entry["content"].as_str().unwrap_or("").trim();
            if content.is_empty() {
                continue;
            }
            let status = entry["status"].as_str().unwrap_or("pending").trim().to_string();
            parsed.push((clip_chars(content, 88), status));
        }
        if parsed.is_empty() {
            return None;
        }
        self.plan_steps = parsed;
        let total = self.plan_steps.len();
        let active = self
            .plan_steps
            .iter()
            .enumerate()
            .find(|(_, (_, st))| st == "in_progress")
            .or_else(|| self.plan_steps.iter().enumerate().find(|(_, (_, st))| st == "pending"));
        if let Some((idx, (content, _))) = active {
            let line = format!("Plan ({}/{}): {content}", idx + 1, total);
            if self.last_plan_logged.as_deref() != Some(line.as_str()) {
                self.last_plan_logged = Some(line.clone());
                self.push_log(line.clone());
                return Some(line);
            }
        }
        None
    }

    pub fn on_message_chunk(&mut self, text: &str) {
        self.msg_buf.push_str(text);
        let mut lines_to_process = Vec::new();
        while let Some(idx) = self.msg_buf.find('\n') {
            let line = self.msg_buf[..idx].to_string();
            self.msg_buf.drain(..=idx);
            lines_to_process.push(line);
        }
        for line in lines_to_process {
            let t = line.trim();
            if t.starts_with("```") {
                self.in_code_fence = !self.in_code_fence;
                continue;
            }
            let opens = t.contains("<next-steps>")
                || t.contains("<parked>")
                || t.contains("<goal-status>")
                || t.contains("<lesson>")
                || t.contains("<spoken>");
            let closes = t.contains("</next-steps>")
                || t.contains("</parked>")
                || t.contains("</goal-status>")
                || t.contains("</lesson>")
                || t.contains("</spoken>");
            if opens {
                self.in_control_tag = !closes;
                continue;
            }
            if closes {
                self.in_control_tag = false;
                continue;
            }
            if self.in_code_fence || self.in_control_tag {
                continue;
            }
            if let Some(clean) = clean_prose_line(t) {
                self.latest_note = Some(clean);
            }
        }
    }

    pub fn on_thought_chunk(&mut self, text: &str) {
        self.thought_buf.push_str(text);
        while let Some(idx) = self.thought_buf.find('\n') {
            let line = self.thought_buf[..idx].to_string();
            self.thought_buf.drain(..=idx);
            if let Some(clean) = clean_prose_line(&line) {
                if self.latest_note.is_none() || self.active_tools.is_empty() {
                    self.latest_note = Some(clean);
                }
            }
        }
    }

    pub fn finish_turn(&mut self) {
        self.active_tools.clear();
        self.waiting_approval = None;
        if !self.msg_buf.trim().is_empty() && !self.in_code_fence && !self.in_control_tag {
            if let Some(clean) = clean_prose_line(&self.msg_buf) {
                self.latest_note = Some(clean);
            }
        }
        self.msg_buf.clear();
        self.thought_buf.clear();
    }

    pub fn active_step(&self) -> Option<String> {
        if let Some(wait) = &self.waiting_approval {
            return Some(format!("Waiting approval: {}", clip_chars(wait, 48)));
        }
        if let Some((_, tool)) = self.active_tools.last() {
            return Some(clip_chars(&tool.active_label, 56));
        }
        if let Some((content, _)) = self.plan_steps.iter().find(|(_, st)| st == "in_progress") {
            return Some(clip_chars(content, 56));
        }
        None
    }

    /// Generates at most [`MAX_SUMMARY_BULLETS`] (3) concise, scannable bullets summarizing
    /// what the ACP agent is doing, what files changed, and command/check progress.
    pub fn bullets(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::with_capacity(MAX_SUMMARY_BULLETS);

        // Bullet 1: Current focus (approval -> active tool -> active plan -> latest note)
        let mut used_note_as_primary = false;
        if let Some(wait) = &self.waiting_approval {
            out.push(format!("Waiting for approval: {}", clip_chars(wait, 82)));
        } else if let Some((_, tool)) = self.active_tools.last() {
            out.push(format!("Now: {}", clip_chars(&tool.active_label, 96)));
        } else if let Some((idx, (content, _))) = self
            .plan_steps
            .iter()
            .enumerate()
            .find(|(_, (_, st))| st == "in_progress")
        {
            out.push(format!("Step {}/{}: {}", idx + 1, self.plan_steps.len(), clip_chars(content, 86)));
        } else if let Some(note) = &self.latest_note {
            used_note_as_primary = true;
            out.push(clip_chars(note, 108));
        }

        // Bullet 2: Files changed so far, or files/searches inspected if no edits yet
        if !self.edited_files.is_empty() {
            let n = self.edited_files.len();
            let noun = if n == 1 { "file" } else { "files" };
            out.push(format!(
                "Changes ({n} {noun}): {}",
                format_file_list(&self.edited_files)
            ));
        } else if !self.read_files.is_empty() {
            let n = self.read_files.len();
            let noun = if n == 1 { "file" } else { "files" };
            out.push(format!(
                "Inspecting {n} {noun}: {}",
                format_file_list(&self.read_files)
            ));
        } else if !self.searches.is_empty() {
            let last = self.searches.last().map(String::as_str).unwrap_or("");
            out.push(format!("Searched: {}", clip_chars(last, 88)));
        }

        // Bullet 3: Checks / commands or secondary context note
        if !self.commands.is_empty() {
            let total = self.commands.len();
            let failed = self.commands.iter().filter(|(_, _, st)| *st == CommandStatus::Failed).count();
            let running = self.commands.iter().filter(|(_, _, st)| *st == CommandStatus::Running).count();
            let (_, last_cmd, last_st) = self.commands.last().unwrap();
            let check_line = if failed > 0 {
                format!("Checks: {failed} of {total} failed (last: {})", clip_chars(last_cmd, 56))
            } else if running > 0 && self.active_tools.last().is_none_or(|(_, t)| t.kind != ToolKind::Execute) {
                format!("Running check: {}", clip_chars(last_cmd, 78))
            } else {
                let status_word = match last_st {
                    CommandStatus::Running => "running",
                    CommandStatus::Succeeded => "passed",
                    CommandStatus::Failed => "failed",
                };
                if total == 1 {
                    format!("Check ({status_word}): {}", clip_chars(last_cmd, 72))
                } else {
                    format!("Ran {total} commands (last {status_word}: {})", clip_chars(last_cmd, 54))
                }
            };
            out.push(check_line);
        } else if !used_note_as_primary {
            if let Some(note) = &self.latest_note {
                out.push(clip_chars(note, 108));
            } else if !self.edited_files.is_empty() && !self.read_files.is_empty() {
                out.push(format!("Read {} file(s) for context", self.read_files.len()));
            }
        }

        out.truncate(MAX_SUMMARY_BULLETS);
        out
    }

    pub fn snapshot(&self, include_logs: bool) -> SessionActivitySnapshot {
        SessionActivitySnapshot {
            bullets: self.bullets(),
            files_changed: self.edited_files.clone(),
            active_step: self.active_step(),
            logs: if include_logs { self.logs.clone() } else { Vec::new() },
        }
    }

    pub fn take_if_changed(&mut self) -> Option<SessionActivitySnapshot> {
        let snap = self.snapshot(false);
        let sig = format!(
            "{:?}|{:?}|{:?}",
            snap.bullets, snap.files_changed, snap.active_step
        );
        if self.last_snapshot_sig.is_empty()
            && snap.bullets.is_empty()
            && snap.files_changed.is_empty()
            && snap.active_step.is_none()
        {
            self.last_snapshot_sig = sig;
            return None;
        }
        if sig == self.last_snapshot_sig {
            None
        } else {
            self.last_snapshot_sig = sig;
            Some(snap)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_tools_cleanly_without_raw_json_dumps() {
        let read = format_tool_call(
            "read_file",
            &json!({ "AbsolutePath": r"C:\Users\jorge\source\repos\relie\desktop\island-gpui\src\console\session.rs", "StartLine": 1475, "EndLine": 1850 }),
            None,
            None,
            None,
        );
        assert_eq!(read.log_line, "📄 Read console/session.rs (L1475–1850)");
        assert_eq!(read.path.as_deref(), Some("console/session.rs"));

        let edit = format_tool_call(
            "edit_file",
            &json!({ "ArtifactMetadata": null, "Path": r"C:\Users\jorge\source\repos\relie\server\src\infra\acp.rs", "Replacement": "huge code block..." }),
            None,
            None,
            None,
        );
        assert_eq!(edit.log_line, "✎ Edit infra/acp.rs");
        assert_eq!(edit.kind, ToolKind::Edit);

        let cmd = format_tool_call(
            "run_command",
            &json!({ "CommandLine": "cargo test -p relie-server -q", "toolSummary": "Run server unit tests" }),
            None,
            None,
            None,
        );
        assert_eq!(cmd.log_line, "⚡ Run Run server unit tests · cargo test -p relie-server -q");
        assert_eq!(cmd.kind, ToolKind::Execute);
    }

    #[test]
    fn turn_activity_produces_at_most_three_smart_bullets() {
        let mut act = TurnActivity::new();

        act.on_plan_update(&[
            json!({ "content": "Inspect ACP update handler", "status": "completed" }),
            json!({ "content": "Format live logs and emit 3-bullet summaries", "status": "in_progress" }),
        ]);
        act.on_tool_update(
            "tc1",
            "Read",
            &json!({ "file_path": "server/src/infra/acp.rs" }),
            "completed",
            None,
            None,
            None,
            None,
        );
        act.on_tool_update(
            "tc2",
            "Edit",
            &json!({ "file_path": "server/src/infra/acp.rs" }),
            "completed",
            None,
            None,
            None,
            None,
        );
        act.on_tool_update(
            "tc3",
            "Write",
            &json!({ "file_path": "server/src/domain/activity.rs" }),
            "completed",
            None,
            None,
            None,
            None,
        );
        act.on_tool_update(
            "tc4",
            "Bash",
            &json!({ "command": "cargo test -p relie-server -q" }),
            "in_progress",
            None,
            None,
            None,
            None,
        );

        let bullets = act.bullets();
        assert_eq!(bullets.len(), 3, "got {bullets:?}");
        assert!(bullets[0].contains("Running cargo test -p relie-server -q"));
        assert_eq!(bullets[1], "Changes (2 files): infra/acp.rs, domain/activity.rs");
        assert!(bullets[2].contains("Check (running): cargo test -p relie-server -q") || bullets[2].contains("Running check"));

        act.on_tool_update("tc4", "Bash", &json!({}), "completed", None, None, None, None);
        let bullets_after = act.bullets();
        assert!(bullets_after.len() <= 3);
        assert!(bullets_after[0].starts_with("Step 2/2:"));
        assert!(bullets_after[2].starts_with("Check (passed):"));
    }

    #[test]
    fn message_chunks_ignore_code_fences_and_control_tags() {
        let mut act = TurnActivity::new();
        act.on_message_chunk("Checking how session updates flow to the console.\n");
        act.on_message_chunk("```rust\nlet ignored_code = true;\n```\n");
        act.on_message_chunk("<next-steps>\n- [Verify] Do not leak tags\n</next-steps>\n");
        act.on_message_chunk("<spoken>Single line spoken summary.</spoken>\n");
        act.on_message_chunk("<spoken>\nMulti-line spoken summary.\n</spoken>\n");
        assert_eq!(
            act.bullets(),
            vec!["Checking how session updates flow to the console.".to_string()]
        );

        act.on_message_chunk("Follow-up prose after spoken tags.\n");
        assert_eq!(
            act.bullets(),
            vec!["Follow-up prose after spoken tags.".to_string()]
        );
    }

    #[test]
    fn take_if_changed_skips_initial_empty_snapshot() {
        let mut act = TurnActivity::new();
        // Partial chunks before any complete bullet/step must not emit a spurious empty snapshot.
        act.on_thought_chunk("Thinking");
        assert!(act.take_if_changed().is_none());
        act.on_message_chunk("Starting");
        assert!(act.take_if_changed().is_none());

        // Once real activity appears, take_if_changed emits it.
        act.on_message_chunk(" investigation into the follow-up live activity bug.\n");
        let snap = act.take_if_changed().expect("expected non-empty snapshot");
        assert_eq!(snap.bullets.len(), 1);
        assert!(act.take_if_changed().is_none());
    }
}
