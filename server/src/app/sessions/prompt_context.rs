//! Prompt shaping for a turn: offloading huge pastes to a file, the compact prior-turn summary handed to a
//! fresh ACP session, and the full-history archive it points to.

use super::{since_compaction, REDIRECTED};
use crate::app::AppState;
use crate::infra::db;
use serde_json::Value;

const INLINE_PROMPT_LIMIT: usize = 30_000;

/// Offloads huge pasted dumps (> 30,000 chars) to `workspace/downloads/prompts/<id>-<ts>.md` and returns
/// `(cli_prompt, Some(rel_path))` so massive raw pastes don't bloat the conversation context window.
pub(super) fn prepare_prompt_payload(ws: &std::path::Path, session_id: &str, prompt: &str) -> (String, Option<String>) {
    let char_count = prompt.chars().count();
    if char_count <= INLINE_PROMPT_LIMIT {
        return (prompt.to_string(), None);
    }
    let dir = ws.join("downloads").join("prompts");
    let _ = std::fs::create_dir_all(&dir);
    let ts = chrono::Utc::now().format("%Y%m%d-%H%M%S-%3f");
    let file_name = format!("{session_id}-{ts}.md");
    let rel_path = format!("downloads/prompts/{file_name}");
    let full_path = dir.join(&file_name);
    if std::fs::write(&full_path, prompt).is_err() {
        return (prompt.chars().take(INLINE_PROMPT_LIMIT).collect(), None);
    }
    let line_count = prompt.lines().count();
    let head: String = prompt.chars().take(2000).collect();
    let tail: String = prompt
        .chars()
        .rev()
        .take(800)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let wrapped = format!(
        "[LARGE CONTEXT SAVED TO FILE]\n\
         The user pasted a long prompt/context ({char_count} characters, {line_count} lines).\n\
         To keep the context window lean, the complete untruncated text has been saved in your workspace at:\n\
         \"{rel_path}\"\n\n\
         IMPORTANT: Read \"{rel_path}\" right away (use Read, or Grep / head / tail if very large) so you have the full details before acting.\n\n\
         --- Beginning of user prompt (first 2,000 chars) ---\n\
         {head}\n\n\
         ... [middle saved in {rel_path}] ...\n\n\
         --- End of user prompt (last 800 chars) ---\n\
         {tail}"
    );
    (wrapped, Some(rel_path))
}

/// Formats a compact summary of recent user/agent messages in the current Relie chat session so each fresh ACP
/// session (`session/new`) retains full conversational continuity without reloading 100k+ tokens of tool-call outputs.
pub(super) fn format_prior_turns(s: &AppState, session_id: &str, turns: &[Value]) -> String {
    let (digest, turns) = since_compaction(turns);
    let meaningful: Vec<(&str, &str)> = turns
        .iter()
        .filter_map(|t| {
            let role = t["role"].as_str()?;
            let text = t["text"].as_str()?.trim();
            if (role == "user" || role == "agent") && !text.is_empty() && text != REDIRECTED {
                Some((role, text))
            } else {
                None
            }
        })
        .collect();

    if meaningful.is_empty() && digest.is_none() {
        return String::new();
    }

    const MAX_RECENT_TURNS: usize = 6;
    const MAX_TURN_CHARS: usize = 1500;

    let start_idx = meaningful.len().saturating_sub(MAX_RECENT_TURNS);
    let recent = &meaningful[start_idx..];
    let mut any_truncated = start_idx > 0;
    let mut lines = Vec::with_capacity(recent.len());

    for (role, text) in recent {
        let label = if *role == "user" { "User" } else { "Agent" };
        let count = text.chars().count();
        if count > MAX_TURN_CHARS {
            any_truncated = true;
            let snippet: String = text.chars().take(MAX_TURN_CHARS).collect();
            lines.push(format!("**{label}**: {snippet}… [truncated]"));
        } else {
            lines.push(format!("**{label}**: {text}"));
        }
    }

    let mut out = format!(
        "\n\nPrior conversation in this chat session (fresh ACP session started for token efficiency):\n{}",
        lines.join("\n\n")
    );
    if let Some(d) = digest {
        out = format!("\n\nThis chat was compacted. Before that:\n{d}{}", if lines.is_empty() { String::new() } else { out });
        any_truncated = true;
    }
    if any_truncated {
        let hist_rel = archive_turns_for_rollover(s, session_id);
        out.push_str(&format!(
            "\n\n(Earlier turns or full untruncated messages from this chat are saved at `{hist_rel}` if you need them.)"
        ));
    }
    out
}

/// Dumps a session's prior turns from SQLite to `workspace/downloads/prompts/<id>-history.md`.
pub(super) fn archive_turns_for_rollover(s: &AppState, session_id: &str) -> String {
    let dir = s.ws.join("downloads").join("prompts");
    let _ = std::fs::create_dir_all(&dir);
    let file_name = format!("{session_id}-history.md");
    let rel_path = format!("downloads/prompts/{file_name}");
    let turns = db::get_turns(&s.db.lock().unwrap(), session_id).unwrap_or_default();
    let mut md = format!("# Archived Conversation History ({session_id})\n\n");
    for t in turns {
        let role = t["role"].as_str().unwrap_or("turn").to_uppercase();
        let created = t["createdAt"].as_str().unwrap_or("");
        let text = t["text"].as_str().unwrap_or("");
        md.push_str(&format!("## {role} ({created})\n\n{text}\n\n---\n\n"));
    }
    let _ = std::fs::write(dir.join(&file_name), md);
    rel_path
}
