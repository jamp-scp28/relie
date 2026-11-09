//! Agent rules: @mentions → services, the tool allowlist, the briefing prompt, and the CLIs' stream-json events.
use serde_json::Value;
use std::path::Path;

// Shell commands agents get; claude denies every other command in -p mode.
// File tools are deliberately NOT listed: a bare "Read"/"Edit" rule would allow every path on disk. Instead
// --permission-mode acceptEdits lets claude read and edit only inside its working folders (the workspace plus
// any --add-dir links), and it can't touch anything else.
// Claude on Windows may use either its Bash or PowerShell tool, so both spellings are allowed.
/// `mcp`: MCP servers this session may call (from `claude mcp list`); each gets a server-wide allow rule
/// ("mcp__<server>"), claude rejects a global "mcp__*" wildcard. `tools`: pack tool commands this session may run.
/// `read`: folders outside the workspace the agent may read (built-in packs' skills).
pub fn claude_tools(mcp: &[String], tools: &[String], read: &[String]) -> Vec<String> {
    // Web research and claude's own file tools for searching.
    let mut t: Vec<String> = ["WebSearch", "WebFetch", "Glob", "Grep", "TodoWrite", "Skill"].map(String::from).to_vec();
    // your Claude skills live outside the workspace: readable, not editable
    t.push("Read(~/.claude/skills/**)".into());
    t.push("Read(~/.claude/plugins/**)".into());
    for dir in read {
        // claude's absolute-path rules: C:/x → //c/x
        let posix = match dir.split_once(":/") {
            Some((drive, rest)) => format!("//{}/{rest}", drive.to_ascii_lowercase()),
            None => dir.clone(),
        };
        t.push(format!("Read({}/**)", posix.trim_end_matches('/')));
    }
    t.extend(mcp.iter().map(|m| format!("mcp__{m}")));
    let mut commands: Vec<String> = Vec::new();
    for c in tools {
        commands.push(c.clone());
        if let Some(script) = c.strip_prefix("python ") {
            commands.push(format!("python -I {script}")); // isolated mode, same script
        }
    }
    commands.extend(
        [
            "mkdir", "mv", "cp",
            // looking around folders and files (read-only)
            "ls", "dir", "cat", "head", "tail", "wc", "grep", "find", "tree", "pwd",
            // reports: compiling .typ to PDF
            "typst compile", "typst query",
        ]
        .map(String::from),
    );
    for c in commands {
        t.push(format!("Bash({c}:*)"));
        t.push(format!("PowerShell({c}:*)"));
    }
    for c in ["New-Item", "Move-Item", "Copy-Item", "Get-ChildItem", "Get-Content", "Get-Item", "Select-String", "Test-Path", "Resolve-Path", "Measure-Object"] {
        t.push(format!("PowerShell({c}:*)"));
    }
    t
}

/// The briefing an agent gets on its first turn. `packs`: the skills and tools list (app::packs::briefing).
pub fn prompt_for(ws: &Path, packs: &str, user: &str) -> String {
    let d = |p: &str| ws.join(p).display().to_string();
    format!(
        "You are the Relie Autonomous Engine.
         Workspace: \"{}\" (your working folder; run tools from here).
         {packs}
         Downloads: \"{}\".
Output folder: \"{}\".
Library (organized documents): \"{}\".
         Library projects: every top-level folder in library/ is a project with its own wiki (the project-wiki skill):          README.md = brief + index of every file, log.md = history, wiki/ = pages you write. When a task is about a          project, read its README.md first and follow its index. If you file, move or trash a document in a project as          part of your task, add or fix its Index line and a log.md entry while you're at it. Don't re-ingest or reindex          a project unless the user asks (the Library's Index button does that).
         Learning: library/Learn/<Subject>/ holds study material (sources/) and the spaced-repetition cards made from it          (cards/<source name>.md); to make, add or fix study material or cards, follow the study-cards skill exactly.
         Tools & Access: all installed pack tools listed above are approved and globally available for you to execute anytime—never ask the user to @mention a tool that is in your Tools list. All project folders and linked repositories granted in this prompt (and via --add-dir) are already approved for you to read and edit directly—never ask the user to re-mention them. Only unlinked folders or unconfigured external services require an @mention. Never write your own script for what a tool does. Never send the user to Claude Code permission settings: a call that needs approval is asked to the user in Relie, so make the call instead of asking for access in your reply. If it's denied, don't retry it.
         Images: `[image: downloads/attachments/…]` in a message is a picture the user pasted (a screenshot, a mockup…);          open it with Read to see it before acting on it.
         Next steps: when you finish and there are clear follow-ups you could do yourself (send the email you drafted,          start the next phase of the plan, fix what the tests found), end your reply with a block, one step per line written          as an instruction to an agent (at most 4):
<next-steps>
- Send the drafted email in output/email.md to the shelter
</next-steps>
         Relie shows each step to the user under Decisions; an approved one starts a new agent that gets the step, your          reply and the project's handoff. Leave the block out when nothing is worth proposing. It's for work an agent          can do, not questions: ask those (AskUserQuestion) instead.
         Decisions: when you hit ambiguity or a decision gate and call AskUserQuestion, provide 2-3 concise, concrete options (A, B, C) so the user can pick with a single tap in Relie's Decisions panel or Telegram.

         User instruction:
{user}",
        ws.display(), d("downloads"), d("output"), d("library"),
    )
}

/// A reply's `<next-steps>` block (what the agent could do next on its own, for the user to approve as Decisions):
/// (reply without the block, the steps). The last block counts; at most 5 steps of 300 chars.
pub fn split_next_steps(reply: &str) -> (String, Vec<String>) {
    let (Some(start), Some(end)) = (reply.rfind("<next-steps>"), reply.rfind("</next-steps>")) else {
        return (reply.to_string(), Vec::new());
    };
    if end < start {
        return (reply.to_string(), Vec::new());
    }
    let steps = reply[start + "<next-steps>".len()..end]
        .lines()
        .map(|l| l.trim().trim_start_matches(['-', '*', '•']).trim())
        .map(|l| l.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches(['.', ')']).trim())
        .map(|l| l.trim_start_matches("[ ]").trim())
        .filter(|l| !l.is_empty())
        .take(5)
        .map(|l| l.chars().take(300).collect())
        .collect();
    let clean = format!("{}{}", &reply[..start], &reply[end + "</next-steps>".len()..]);
    (clean.trim().to_string(), steps)
}

/// The @name for an MCP server: "claude_ai_Google_Calendar" → "google-calendar", "jira" → "jira".
pub fn service_alias(server: &str) -> String {
    server.trim_start_matches("claude_ai_").replace('_', "-").to_ascii_lowercase()
}

/// MCP servers a set of @mentions asks for. "@calendar" also matches "google-calendar" (any dash-separated part).
pub fn services_mentioned(names: &[String], available: &[String]) -> Vec<String> {
    available
        .iter()
        .filter(|server| {
            let alias = service_alias(server);
            names.iter().any(|n| alias == *n || alias.split('-').any(|part| part == n))
        })
        .cloned()
        .collect()
}

/// "@name" mentions in a prompt (lowercase letters, digits, dashes), in order, no repeats.
pub fn mentions(prompt: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, _) in prompt.match_indices('@') {
        // "ana@mail.com" is an email, not a mention.
        if prompt[..i].chars().last().is_some_and(|c| c.is_alphanumeric()) {
            continue;
        }
        let name: String = prompt[i + 1..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        let name = name.trim_end_matches('-').to_ascii_lowercase();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// Extracts a project tag from prompt: "p:ProjectName", "P:ProjectName", or "project:ProjectName".
/// Returns (Option<project>, cleaned_prompt).
/// Only the first whole-word tag is taken out; the rest of the prompt (newlines, code) stays as typed.
pub fn extract_project(prompt: &str) -> (Option<String>, String) {
    let mut at = 0;
    for word in prompt.split_whitespace() {
        let start = at + prompt[at..].find(word).unwrap_or(0);
        at = start + word.len();
        let lower = word.to_ascii_lowercase();
        let Some(tag) = lower.strip_prefix("project:").or_else(|| lower.strip_prefix("p:")).map(|t| &word[word.len() - t.len()..]) else { continue };
        if !tag.is_empty() && tag.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
            let rest = format!("{}{}", &prompt[..start], prompt[at..].trim_start());
            let rest = rest.trim().to_string();
            return (Some(tag.to_string()), if rest.is_empty() { prompt.to_string() } else { rest });
        }
    }
    (None, prompt.to_string())
}


/// MCP server names as tool prefixes, from `claude mcp list` lines like
/// "claude.ai Google Calendar: https://... - ✔ Connected" → "claude_ai_Google_Calendar".
pub fn parse_mcp_list(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| l.split_once(": ").filter(|(_, rest)| rest.contains(" - ")).map(|(name, _)| name.trim()))
        .map(|n| n.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect())
        .collect()
}

// ---------- stream-json parsers ----------
#[derive(Default, Debug)]
pub struct Event {
    pub log: Option<String>,
    pub result: Option<String>,
    pub error: Option<String>,
    pub cli_id: Option<String>,
}

pub fn short(v: &Value) -> String {
    v.to_string().chars().take(160).collect()
}

/// One line of `claude --output-format stream-json --verbose`.
pub fn parse_claude_event(line: &str) -> Event {
    let Ok(ev) = serde_json::from_str::<Value>(line) else {
        return Event { log: Some(line.to_string()), ..Default::default() };
    };
    match ev["type"].as_str() {
        // What this machine's Claude Code actually runs with: when an agent misbehaves on one PC only, look here first.
        Some("system") if ev["subtype"] == "init" => {
            let plugins: Vec<&str> = ev["plugins"].as_array().map(|a| a.iter().filter_map(|p| p["name"].as_str()).collect()).unwrap_or_default();
            let log = format!(
                "Claude Code {} · {} · cwd {} · plugins: {}",
                ev["claude_code_version"].as_str().unwrap_or("?"),
                ev["permissionMode"].as_str().unwrap_or("?"),
                ev["cwd"].as_str().unwrap_or("?"),
                if plugins.is_empty() { "none".to_string() } else { plugins.join(", ") },
            );
            Event { cli_id: ev["session_id"].as_str().map(String::from), log: Some(log), ..Default::default() }
        }
        // The user's own hooks run in agents too; one that fails or blocks can stop tools Relie allowed.
        Some("system") if ev["subtype"] == "hook_response" && ev["outcome"] != "success" => Event {
            log: Some(format!("Hook {} → {}: {}", ev["hook_name"].as_str().unwrap_or("?"), ev["outcome"], short(&ev["output"]))),
            ..Default::default()
        },
        Some("system") if ev["subtype"] == "compact_boundary" => {
            let m = &ev["compact_metadata"];
            Event { log: Some(format!("Compacted: {} → {} tokens", m["pre_tokens"], m["post_tokens"])), ..Default::default() }
        }
        Some("result") => {
            let text = ev["result"].as_str().unwrap_or("").to_string() + &denials(&ev["permission_denials"]);
            if ev["is_error"].as_bool().unwrap_or(false) {
                let msg = if text.is_empty() { ev["subtype"].as_str().unwrap_or("error").to_string() } else { text };
                Event { error: Some(msg), ..Default::default() }
            } else {
                Event { result: Some(text), ..Default::default() }
            }
        }
        Some("assistant") => {
            let parts: Vec<String> = ev["message"]["content"]
                .as_array()
                .map(|a| a.as_slice())
                .unwrap_or_default()
                .iter()
                .filter_map(|c| match c["type"].as_str() {
                    Some("tool_use") => Some(format!("→ {} {}", c["name"].as_str().unwrap_or("?"), short(&c["input"]))),
                    Some("text") => c["text"].as_str().map(String::from),
                    _ => None,
                })
                .collect();
            Event { log: Some(parts.join("\n")), ..Default::default() }
        }
        _ => Event::default(),
    }
}

/// Claude Code's own list of refused tool calls, as a footer: the agent's explanation of a refusal can be wrong.
fn denials(list: &Value) -> String {
    let Some(items) = list.as_array().filter(|a| !a.is_empty()) else { return String::new() };
    let lines: Vec<String> = items
        .iter()
        .map(|d| {
            let input = &d["tool_input"];
            let what = input["file_path"].as_str().or(input["command"].as_str()).or(input["path"].as_str()).map(String::from).unwrap_or_else(|| short(input));
            format!("- {}: {what}", d["tool_name"].as_str().unwrap_or("?"))
        })
        .collect();
    format!("

---
Claude Code refused {} tool call(s):
{}", items.len(), lines.join("
"))
}

/// One line of `agy --output-format stream-json`: init / step_update / result.
pub fn parse_agy_event(line: &str) -> Event {
    let Ok(ev) = serde_json::from_str::<Value>(line) else {
        return Event { log: Some(line.to_string()), ..Default::default() };
    };
    match ev["event"].as_str() {
        Some("init") => Event { cli_id: ev["conversation_id"].as_str().map(String::from), ..Default::default() },
        Some("result") => {
            let r = &ev["result"];
            let text = r["response"].as_str().unwrap_or("").to_string();
            if r["status"] == "SUCCESS" {
                Event { result: Some(text), ..Default::default() }
            } else {
                Event { error: Some(format!("agy {}: {text}", r["status"].as_str().unwrap_or("failed"))), ..Default::default() }
            }
        }
        Some("step_update") => {
            let st = &ev["step_update"];
            let kind = st["step_type"].as_str().unwrap_or("");
            // Tool steps: log once when done. The reply text itself arrives in the result.
            if st["state"] != "DONE" || matches!(kind, "user_input" | "agent_response") {
                return Event::default();
            }
            // Tool steps: "→ run_command {CommandLine…}" (parameters, not the tool's output).
            if let Some(name) = st["tool_info"]["name"].as_str() {
                return Event { log: Some(format!("→ {name} {}", short(&st["tool_info"]["parameters"]))), ..Default::default() };
            }
            let mut extra = st.clone();
            if let Some(m) = extra.as_object_mut() {
                for k in ["conversation_id", "step_index", "state", "step_type", "usage", "duration_seconds", "text_delta"] {
                    m.remove(k);
                }
            }
            // Steps with nothing left to show (e.g. system_message) are just noise.
            if extra.as_object().is_some_and(|m| m.is_empty()) {
                return Event::default();
            }
            Event { log: Some(format!("→ {kind} {}", short(&extra))), ..Default::default() }
        }
        _ => Event::default(),
    }
}

/// One checklist item parsed from the `## Next` section of `workspace/next/<Project>.md`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NextStep {
    pub index: usize,
    pub text: String,
    pub done: bool,
}

/// Structured Living Context parsed from `workspace/next/<Project>.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectContext {
    pub last_done: String,
    pub next: Vec<NextStep>,
    pub notes: String,
    pub raw: String,
}

/// Parses `workspace/next/<Project>.md` into `last_done`, `next` checklist items, and `notes`.
pub fn parse_handoff(md: &str) -> ProjectContext {
    let mut section = "";
    let mut last_done_lines: Vec<String> = Vec::new();
    let mut next: Vec<NextStep> = Vec::new();
    let mut notes_lines: Vec<String> = Vec::new();

    for line in md.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("## ") {
            let lower = heading.trim().to_ascii_lowercase();
            if lower.starts_with("last done") {
                section = "last_done";
            } else if lower.starts_with("next") {
                section = "next";
            } else if lower.starts_with("notes") || lower.starts_with("rules") {
                section = "notes";
            } else {
                section = "other";
            }
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        match section {
            "last_done" => {
                let clean = trimmed.strip_prefix("- ").unwrap_or(trimmed).trim();
                if !clean.is_empty() {
                    last_done_lines.push(clean.to_string());
                }
            }
            "next" => {
                let (done, text) = if let Some(rest) = trimmed.strip_prefix("- [x]").or_else(|| trimmed.strip_prefix("- [X]")) {
                    (true, rest.trim())
                } else if let Some(rest) = trimmed.strip_prefix("- [ ]") {
                    (false, rest.trim())
                } else if let Some(rest) = trimmed.strip_prefix("- ") {
                    (false, rest.trim())
                } else {
                    continue;
                };
                if !text.is_empty() {
                    let index = next.len();
                    next.push(NextStep { index, text: text.to_string(), done });
                }
            }
            "notes" => {
                let clean = trimmed.strip_prefix("- ").unwrap_or(trimmed).trim();
                if !clean.is_empty() {
                    notes_lines.push(clean.to_string());
                }
            }
            _ => {}
        }
    }

    ProjectContext {
        last_done: last_done_lines.join("\n"),
        next,
        notes: notes_lines.join("\n"),
        raw: md.to_string(),
    }
}

/// Toggles the `target_index`-th item in the `## Next` section of `md` between `- [ ]` and `- [x]`.
pub fn toggle_handoff_step(md: &str, target_index: usize) -> String {
    let mut section = "";
    let mut cur_index = 0usize;
    let mut out: Vec<String> = Vec::new();

    for line in md.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("## ") {
            let lower = heading.trim().to_ascii_lowercase();
            section = if lower.starts_with("next") { "next" } else { "other" };
            out.push(line.to_string());
            continue;
        }
        if section == "next" {
            let parsed = if let Some(rest) = trimmed.strip_prefix("- [x]").or_else(|| trimmed.strip_prefix("- [X]")) {
                Some((true, rest.trim()))
            } else if let Some(rest) = trimmed.strip_prefix("- [ ]") {
                Some((false, rest.trim()))
            } else if let Some(rest) = trimmed.strip_prefix("- ") {
                Some((false, rest.trim()))
            } else {
                None
            };
            if let Some((done, text)) = parsed {
                if !text.is_empty() {
                    if cur_index == target_index {
                        let mark = if done { " " } else { "x" };
                        out.push(format!("- [{mark}] {text}"));
                    } else {
                        out.push(line.to_string());
                    }
                    cur_index += 1;
                    continue;
                }
            }
        }
        out.push(line.to_string());
    }
    let mut joined = out.join("\n");
    if md.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// Appends a new `- [ ] {step_text}` item under `## Next` in `md` (or creates a fresh handoff structure if missing).
pub fn add_handoff_step(md: &str, step_text: &str) -> String {
    let clean = step_text.trim();
    if clean.is_empty() {
        return md.to_string();
    }
    if md.trim().is_empty() {
        return format!("## Last done\n- Initialized project handoff.\n\n## Next\n- [ ] {clean}\n\n## Notes\n");
    }

    let mut out: Vec<String> = Vec::new();
    let mut in_next = false;
    let mut inserted = false;

    for line in md.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("## ") {
            if in_next && !inserted {
                out.push(format!("- [ ] {clean}"));
                out.push(String::new());
                inserted = true;
            }
            in_next = heading.trim().to_ascii_lowercase().starts_with("next");
        }
        out.push(line.to_string());
    }
    if in_next && !inserted {
        out.push(format!("- [ ] {clean}"));
        inserted = true;
    }
    if !inserted {
        if !out.last().is_some_and(|l| l.is_empty()) {
            out.push(String::new());
        }
        out.push("## Next".to_string());
        out.push(format!("- [ ] {clean}"));
    }
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_steps_leave_the_reply() {
        let reply = "Drafted the email in `output/email.md`.\n\n<next-steps>\n- Send the email to the shelter\n2. [ ] Build the reports page\n\n</next-steps>";
        let (clean, steps) = split_next_steps(reply);
        assert_eq!(clean, "Drafted the email in `output/email.md`.");
        assert_eq!(steps, ["Send the email to the shelter", "Build the reports page"]);
        assert_eq!(split_next_steps("No block here.").1.len(), 0);
        assert_eq!(split_next_steps("</next-steps> odd <next-steps>").0, "</next-steps> odd <next-steps>", "malformed stays as is");
    }

    #[test]
    fn parses_claude_stream_events() {
        let tool = parse_claude_event(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"file_path":"a.md"}}]}}"#);
        assert_eq!(tool.log.unwrap(), r#"→ Read {"file_path":"a.md"}"#);
        assert_eq!(parse_claude_event(r#"{"type":"system","subtype":"init","session_id":"abc"}"#).cli_id.unwrap(), "abc");
        assert_eq!(parse_claude_event(r#"{"type":"result","result":"ok","is_error":false}"#).result.unwrap(), "ok");
        let init = parse_claude_event(r#"{"type":"system","subtype":"init","session_id":"abc","claude_code_version":"2.1.303","permissionMode":"acceptEdits","cwd":"C:/ws","plugins":[{"name":"unad"}]}"#);
        assert_eq!(init.log.unwrap(), r"Claude Code 2.1.303 · acceptEdits · cwd C:/ws · plugins: unad");
        assert!(parse_claude_event(r#"{"type":"system","subtype":"hook_response","outcome":"success"}"#).log.is_none());
        let hook = parse_claude_event(r#"{"type":"system","subtype":"hook_response","hook_name":"PreToolUse:Write","outcome":"error","output":"blocked"}"#);
        assert!(hook.log.unwrap().starts_with("Hook PreToolUse:Write"));
        let denied = parse_claude_event(
            r#"{"type":"result","result":"Couldn't write.","is_error":false,"permission_denials":[{"tool_name":"Write","tool_input":{"file_path":"C:/r/a.md"}},{"tool_name":"Bash","tool_input":{"command":"cargo build"}}]}"#,
        );
        assert_eq!(denied.result.unwrap(), "Couldn't write.

---
Claude Code refused 2 tool call(s):
- Write: C:/r/a.md
- Bash: cargo build");
        let compact = r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"pre_tokens":32457,"post_tokens":3837}}"#;
        assert_eq!(parse_claude_event(compact).log.unwrap(), "Compacted: 32457 → 3837 tokens");
        assert_eq!(parse_claude_event(r#"{"type":"result","subtype":"error_max_turns","is_error":true}"#).error.unwrap(), "error_max_turns");
    }

    #[test]
    fn parses_agy_stream_events() {
        assert_eq!(parse_agy_event(r#"{"event":"init","conversation_id":"c1","init":{}}"#).cli_id.unwrap(), "c1");
        let reply = r#"{"event":"step_update","step_update":{"state":"DONE","step_type":"agent_response","text_delta":"x"}}"#;
        assert!(parse_agy_event(reply).log.is_none());
        let tool = r#"{"event":"step_update","step_update":{"state":"DONE","step_type":"run_command","command":"ls","step_index":2}}"#;
        assert_eq!(parse_agy_event(tool).log.unwrap(), r#"→ run_command {"command":"ls"}"#);
        let real = r#"{"event":"step_update","step_update":{"state":"DONE","step_type":"tool","tool_info":{"name":"view_file","output":"7 lines","parameters":{"AbsolutePath":"a.md"}}}}"#;
        assert_eq!(parse_agy_event(real).log.unwrap(), r#"→ view_file {"AbsolutePath":"a.md"}"#);
        assert_eq!(parse_agy_event(r#"{"event":"result","result":{"status":"SUCCESS","response":"pong\n"}}"#).result.unwrap(), "pong\n");
        assert!(parse_agy_event(r#"{"event":"result","result":{"status":"ERROR","response":"boom"}}"#).error.unwrap().contains("boom"));
    }

    #[test]
    fn services_by_mention() {
        let available: Vec<String> = ["claude_ai_Google_Calendar", "claude_ai_Gmail", "jira", "meta-ads"].map(String::from).to_vec();
        assert_eq!(service_alias("claude_ai_Google_Calendar"), "google-calendar");
        let pick = |m: &[&str]| services_mentioned(&m.iter().map(|x| x.to_string()).collect::<Vec<_>>(), &available);
        assert_eq!(pick(&["calendar"]), vec!["claude_ai_Google_Calendar"]);
        assert_eq!(pick(&["gmail", "jira"]), vec!["claude_ai_Gmail", "jira"]);
        assert_eq!(pick(&["meta-ads"]), vec!["meta-ads"]);
        assert!(pick(&["google"]).contains(&"claude_ai_Google_Calendar".to_string())); // a shared part matches both Google ones
        assert!(pick(&["my-app"]).is_empty());
    }

    #[test]
    fn parses_mcp_list() {
        let out = "Checking MCP server health\u{2026}\n\n\
                   claude.ai Google Calendar: https://calendarmcp.googleapis.com/mcp/v1 - \u{2714} Connected\n\
                   meta-ads: https://mcp.facebook.com/ads (HTTP) - ! Needs authentication\n\
                   jira: https://mcp.atlassian.com/v1/sse (SSE) - \u{2714} Connected\n";
        assert_eq!(parse_mcp_list(out), vec!["claude_ai_Google_Calendar", "meta-ads", "jira"]);
    }

    #[test]
    fn finds_mentions() {
        assert_eq!(mentions("fix @MyApp and @relie-ui, then @relie-ui again."), vec!["myapp", "relie-ui"]);
        assert!(mentions("mail ana@example.com about it").is_empty());
        assert!(mentions("just @ alone").is_empty());
    }

    #[test]
    fn extracts_project_tags() {
        let (proj, clean) = extract_project("P:Redhuellas build the landing page");
        assert_eq!(proj.as_deref(), Some("Redhuellas"));
        assert_eq!(clean, "build the landing page");

        let (proj, clean) = extract_project("fix bug in auth p:backend-core");
        assert_eq!(proj.as_deref(), Some("backend-core"));
        assert_eq!(clean, "fix bug in auth");

        let (proj, clean) = extract_project("project:Marketing launch campaign");
        assert_eq!(proj.as_deref(), Some("Marketing"));
        assert_eq!(clean, "launch campaign");

        let (proj, clean) = extract_project("just a regular prompt without tags");
        assert_eq!(proj, None);
        assert_eq!(clean, "just a regular prompt without tags");

        // the prompt keeps its lines; only the tag goes
        let (proj, clean) = extract_project("p:Diseño fix this:\n```\nlet  x = 1;\n```");
        assert_eq!(proj.as_deref(), Some("Diseño"));
        assert_eq!(clean, "fix this:\n```\nlet  x = 1;\n```");
        assert_eq!(extract_project("line one\n\nline  two").1, "line one\n\nline  two");
        assert_eq!(extract_project("open P:\\docs\\a.txt").0, None);
        assert_eq!(extract_project("p:Solo"), (Some("Solo".into()), "p:Solo".into()));
    }

    #[test]
    fn parses_toggles_and_adds_handoff_steps() {
        let md = "## Last done (2026-11-05)\n- Deployed M1 allowlist\n\n## Next\n- [ ] Apply R2 rule\n- [x] Verify /health\n\n## Notes\n- Use PowerShell\n";
        let ctx = parse_handoff(md);
        assert_eq!(ctx.last_done, "Deployed M1 allowlist");
        assert_eq!(ctx.next.len(), 2);
        assert_eq!(ctx.next[0], NextStep { index: 0, text: "Apply R2 rule".into(), done: false });
        assert_eq!(ctx.next[1], NextStep { index: 1, text: "Verify /health".into(), done: true });
        assert_eq!(ctx.notes, "Use PowerShell");

        let toggled = toggle_handoff_step(md, 0);
        let ctx2 = parse_handoff(&toggled);
        assert!(ctx2.next[0].done);

        let added = add_handoff_step(&toggled, "Configure Helpets env");
        let ctx3 = parse_handoff(&added);
        assert_eq!(ctx3.next.len(), 3);
        assert_eq!(ctx3.next[2].text, "Configure Helpets env");
        assert!(!ctx3.next[2].done);
    }
}

