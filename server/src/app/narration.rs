//! Zero-token background narration formatters for sessions, approvals, digests, clock, and reminders.
use serde_json::Value;

const MAX_SPOKEN_CHARS: usize = 240;
const MAX_STEP_CHARS: usize = 120;

/// Extracts the inner text of a `<spoken>...</spoken>` tag if present and non-empty.
pub fn extract_spoken_tag(text: &str) -> Option<&str> {
    let start = text.find("<spoken>")? + "<spoken>".len();
    let end = text[start..].find("</spoken>")?;
    let inner = text[start..start + end].trim();
    if inner.is_empty() {
        None
    } else {
        Some(inner)
    }
}

/// Formats a finished/errored session event for TTS without calling an LLM.
///
/// Uses `spoken_override` (or an inline `<spoken>...</spoken>` tag in `reply`) when non-empty;
/// otherwise strips markdown, fenced code, XML blocks, and URLs to 1-2 sentences plus the top
/// next step (when `!failed`).
pub fn format_session_event(
    proj: &str,
    title: &str,
    failed: bool,
    spoken_override: Option<&str>,
    reply: &str,
    steps: &[String],
) -> String {
    if let Some(ov) = spoken_override.map(str::trim).filter(|s| !s.is_empty()) {
        return collapse_whitespace(ov);
    }
    if let Some(tag) = extract_spoken_tag(reply) {
        return collapse_whitespace(tag);
    }

    let proj = fallback_if_empty(proj, "General");
    let title = fallback_if_empty(title, "agent");
    let lead = if failed {
        format!("{proj} hit an error on {title}.")
    } else {
        format!("{proj} finished {title}.")
    };

    let cleaned = strip_markdown_for_speech(reply);
    let summary = first_sentences(&cleaned, 2, MAX_SPOKEN_CHARS);

    let mut out = if summary.is_empty() {
        lead
    } else {
        format!("{lead} {summary}")
    };

    if !failed {
        if let Some(top) = steps.first().map(|s| clean_step(s)).filter(|s| !s.is_empty()) {
            out.push_str(" Next up: ");
            out.push_str(&top);
        }
    }

    out
}

/// Formats a pending approval or `AskUserQuestion` prompt for TTS.
pub fn format_approval(proj: &str, tool: &str, input: &Value) -> String {
    let proj = fallback_if_empty(proj, "General");
    if tool == "AskUserQuestion" {
        let mut spoken = Vec::new();
        for q in input["questions"].as_array().into_iter().flatten().take(3) {
            let question = q["question"].as_str().unwrap_or("").trim();
            if question.is_empty() {
                continue;
            }
            let opts: Vec<String> = q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| o["label"].as_str())
                .enumerate()
                .map(|(i, label)| format!("{}, {}", (b'A' + i as u8) as char, label.trim()))
                .collect();
            if opts.is_empty() {
                spoken.push(ensure_sentence_end(question));
            } else {
                spoken.push(format!("{question} {}.", opts.join(". ")));
            }
        }
        if spoken.is_empty() {
            return format!("{proj} has a question waiting for you.");
        }
        return format!("{proj} asks: {}", spoken.join(" "));
    }
    format!("{proj} needs permission to use {tool}.")
}

/// Formats a do-not-disturb catch-up digest from counts of missed events.
pub fn format_digest(waiting: usize, errors: usize, finished: usize, other: usize) -> String {
    let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut parts = Vec::new();
    if waiting > 0 {
        parts.push(format!("{} waiting on you", plural(waiting, "agent is", "agents are")));
    }
    if errors > 0 {
        parts.push(format!("{} an error", plural(errors, "task hit", "tasks hit")));
    }
    if finished > 0 {
        parts.push(format!("{} finished", plural(finished, "task", "tasks")));
    }
    if other > 0 {
        parts.push(plural(other, "other update", "other updates"));
    }
    match parts.len() {
        0 => "Nothing happened while you were away.".into(),
        1 => format!("While you were away, {}.", parts[0]),
        _ => {
            let last = parts.pop().unwrap();
            format!("While you were away, {} and {last}.", parts.join(", "))
        }
    }
}

/// Formats a work clock event (`pause_due`, `pause_over`, etc.) for TTS.
pub fn format_clock(event: &str) -> String {
    match event.trim() {
        "pause_due" => "Time for a short pause. Step away and stretch.".into(),
        "pause_over" => "Pause is over. Ready to get back to work.".into(),
        "" => "Work clock update.".into(),
        other => format!("Work clock: {}.", other.replace('_', " ")),
    }
}

/// Formats a due task reminder for TTS.
pub fn format_reminder(title: &str) -> String {
    let cleaned = collapse_whitespace(&strip_inline_markdown(title.trim()));
    if cleaned.is_empty() {
        "Reminder.".into()
    } else {
        ensure_sentence_end(&format!("Reminder: {cleaned}"))
    }
}

fn fallback_if_empty<'a>(s: &'a str, default: &'a str) -> &'a str {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        default
    } else {
        trimmed
    }
}

fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn ensure_sentence_end(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.ends_with(['.', '!', '?', '…']) {
        trimmed.to_string()
    } else {
        format!("{trimmed}.")
    }
}

fn clean_step(step: &str) -> String {
    let mut s = step.trim();
    for prefix in ["[Immediate]", "[Next]", "[Verify]", "[Done]"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim();
            break;
        }
    }
    let stripped = collapse_whitespace(&strip_inline_markdown(s));
    if stripped.is_empty() {
        return String::new();
    }
    let truncated = truncate_words(&stripped, MAX_STEP_CHARS);
    ensure_sentence_end(&truncated)
}

fn strip_markdown_for_speech(input: &str) -> String {
    let without_xml = strip_xml_blocks(input);
    let mut out_lines = Vec::new();
    let mut in_fence = false;

    for raw_line in without_xml.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() {
            continue;
        }
        if is_horizontal_rule(trimmed) || is_table_separator(trimmed) {
            continue;
        }
        let line = strip_block_prefix(trimmed);
        let inline = strip_inline_markdown(line);
        let collapsed = collapse_whitespace(&inline);
        if !collapsed.is_empty() {
            out_lines.push(collapsed);
        }
    }

    out_lines.join(" ")
}

fn strip_xml_blocks(input: &str) -> String {
    let mut text = input.to_string();
    for tag in ["next-steps", "parked", "goal-status", "spoken"] {
        let open = format!("<{tag}>");
        let close = format!("</{tag}>");
        while let Some(start) = text.find(&open) {
            if let Some(rel_end) = text[start..].find(&close) {
                text.replace_range(start..start + rel_end + close.len(), " ");
            } else {
                text.truncate(start);
                break;
            }
        }
    }
    text
}

fn is_horizontal_rule(line: &str) -> bool {
    let chars: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).collect();
    chars.len() >= 3 && (chars.iter().all(|&c| c == '-') || chars.iter().all(|&c| c == '*') || chars.iter().all(|&c| c == '_'))
}

fn is_table_separator(line: &str) -> bool {
    line.starts_with('|') && line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

fn strip_block_prefix(mut line: &str) -> &str {
    loop {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix('>') {
            line = rest;
            continue;
        }
        if trimmed.starts_with('#') {
            let after_hashes = trimmed.trim_start_matches('#');
            if after_hashes.is_empty() || after_hashes.starts_with(' ') {
                line = after_hashes.trim_start();
                continue;
            }
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            line = rest
                .trim_start()
                .strip_prefix("[ ] ")
                .or_else(|| rest.trim_start().strip_prefix("[x] "))
                .or_else(|| rest.trim_start().strip_prefix("[X] "))
                .unwrap_or(rest);
            continue;
        }
        if let Some(rest) = strip_ordered_list_prefix(trimmed) {
            line = rest;
            continue;
        }
        return trimmed;
    }
}

fn strip_ordered_list_prefix(s: &str) -> Option<&str> {
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let after = &s[digits..];
    if let Some(rest) = after.strip_prefix(". ").or_else(|| after.strip_prefix(") ")) {
        Some(rest)
    } else {
        None
    }
}

fn strip_inline_markdown(input: &str) -> String {
    let no_links = strip_markdown_links(input);
    let no_urls = strip_bare_urls(&no_links);
    let no_code = no_urls.replace('`', "");
    let no_markers = no_code.replace("**", "").replace("__", "").replace("~~", "");
    strip_emphasis_stars(&no_markers)
}

fn strip_markdown_links(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open) = rest.find('[') {
        let is_image = open > 0 && rest.as_bytes()[open - 1] == b'!';
        let Some(mid) = rest[open..].find("](") else {
            break;
        };
        let Some(close) = rest[open + mid + 2..].find(')') else {
            break;
        };
        let label = &rest[open + 1..open + mid];
        let prefix_end = if is_image { open - 1 } else { open };
        out.push_str(&rest[..prefix_end]);
        if !is_image && !is_url(label.trim()) {
            out.push_str(label);
        }
        rest = &rest[open + mid + 2 + close + 1..];
    }
    out.push_str(rest);
    out
}

fn strip_bare_urls(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    loop {
        let next_http = rest.find("http://");
        let next_https = rest.find("https://");
        let idx = match (next_http, next_https) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => break,
        };
        out.push_str(&rest[..idx]);
        let after = &rest[idx..];
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '>' | '"' | '\'' | ']'))
            .unwrap_or(after.len());
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn is_url(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

fn strip_emphasis_stars(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    for (i, ch) in input.char_indices() {
        if ch == '*' {
            let prev_space = i == 0 || bytes[i - 1].is_ascii_whitespace();
            let next_space = i + 1 >= bytes.len() || bytes[i + 1].is_ascii_whitespace();
            // Keep math operators like `2 * 3` surrounded by spaces; drop `*word*`.
            if !(prev_space && next_space) {
                continue;
            }
        }
        out.push(ch);
    }
    out
}

fn first_sentences(text: &str, max_sentences: usize, max_chars: usize) -> String {
    let text = text.trim();
    if text.is_empty() || max_sentences == 0 {
        return String::new();
    }

    let mut ends = Vec::new();
    let mut iter = text.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        if matches!(ch, '.' | '!' | '?') {
            let next_is_boundary = iter.peek().is_none_or(|&(_, next)| next.is_whitespace());
            if next_is_boundary {
                ends.push(idx + ch.len_utf8());
                if ends.len() >= max_sentences {
                    break;
                }
            }
        }
    }

    if ends.is_empty() {
        return ensure_sentence_end(&truncate_words(text, max_chars));
    }

    let mut chosen_end = ends[0];
    for &end in &ends[1..] {
        if text[..end].chars().count() <= max_chars {
            chosen_end = end;
        } else {
            break;
        }
    }

    let slice = text[..chosen_end].trim();
    if slice.chars().count() > max_chars {
        ensure_sentence_end(&truncate_words(slice, max_chars))
    } else {
        slice.to_string()
    }
}

fn truncate_words(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let byte_limit = text
        .char_indices()
        .nth(max_chars)
        .map(|(i, _)| i)
        .unwrap_or(text.len());
    let head = &text[..byte_limit];
    let cut = head.rfind(char::is_whitespace).unwrap_or(byte_limit);
    let trimmed = head[..cut].trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':'));
    if trimmed.is_empty() {
        head.trim().to_string()
    } else {
        format!("{trimmed}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn session_event_uses_spoken_override_or_inline_tag() {
        let out = format_session_event(
            "Relie",
            "build",
            false,
            Some("  Tests passed   with zero warnings.  "),
            "Long **markdown** reply",
            &["Deploy it".into()],
        );
        assert_eq!(out, "Tests passed with zero warnings.");

        let inline = format_session_event(
            "Relie",
            "build",
            false,
            None,
            "Detailed report.\n<spoken>  Build succeeded on main.  </spoken>",
            &[],
        );
        assert_eq!(inline, "Build succeeded on main.");
    }

    #[test]
    fn session_event_strips_headings_and_appends_top_step() {
        let reply = "\
## Summary
Fixed the **narration** leak in `talking.rs`! It now skips background LLM calls. Third sentence should be dropped.
<next-steps>
- [Immediate] Run cargo test
</next-steps>";
        let steps = vec!["[Immediate] Run `cargo test` in server".into(), "Commit changes".into()];
        let out = format_session_event("Relie", "fix leak", false, None, reply, &steps);
        assert_eq!(
            out,
            "Relie finished fix leak. Summary Fixed the narration leak in talking.rs! It now skips background LLM calls. Next up: Run cargo test in server."
        );
    }

    #[test]
    fn session_event_strips_code_and_urls_cleanly() {
        let reply = "\
- Fixed **narration** in `talking.rs`.
- See [the PR](https://example.com/pr/1) and https://example.com/logs for details.
```rust
fn secret() {}
```
Third sentence is omitted.
<parked>
- Ignore this
</parked>";
        let steps = vec!["[Verify] Run `cargo test`".into()];
        let out = format_session_event("Relie", "fix leak", false, None, reply, &steps);
        assert!(!out.contains("```"));
        assert!(!out.contains("secret"));
        assert!(!out.contains("https://"));
        assert!(!out.contains("Third sentence"));
        assert!(!out.contains("Ignore this"));
        assert!(out.starts_with("Relie finished fix leak."));
        assert!(out.contains("Fixed narration in talking.rs."));
        assert!(out.ends_with("Next up: Run cargo test."));
    }

    #[test]
    fn session_event_failed_falls_back_and_skips_steps() {
        let out = format_session_event(
            "Relie",
            "deploy",
            true,
            None,
            "```bash\nexit 1\n```",
            &["Retry deploy".into()],
        );
        assert_eq!(out, "Relie hit an error on deploy.");
    }

    #[test]
    fn approval_formats_question_and_permission() {
        let q = json!({
            "questions": [{
                "question": "Which branch?",
                "options": [{"label": "main"}, {"label": "dev"}]
            }]
        });
        assert_eq!(
            format_approval("Relie", "AskUserQuestion", &q),
            "Relie asks: Which branch? A, main. B, dev."
        );
        assert_eq!(
            format_approval("Relie", "AskUserQuestion", &json!({})),
            "Relie has a question waiting for you."
        );
        assert_eq!(
            format_approval("Relie", "Bash", &json!({"command": "cargo test"})),
            "Relie needs permission to use Bash."
        );
    }

    #[test]
    fn digest_clock_and_reminder_format_expected_phrases() {
        assert_eq!(format_digest(0, 0, 0, 0), "Nothing happened while you were away.");
        assert_eq!(format_digest(0, 0, 1, 0), "While you were away, 1 task finished.");
        assert_eq!(
            format_digest(1, 2, 3, 1),
            "While you were away, 1 agent is waiting on you, 2 tasks hit an error, 3 tasks finished and 1 other update."
        );

        assert_eq!(format_clock("pause_due"), "Time for a short pause. Step away and stretch.");
        assert_eq!(format_clock("pause_over"), "Pause is over. Ready to get back to work.");
        assert_eq!(format_clock("focus_start"), "Work clock: focus start.");

        assert_eq!(format_reminder("Standup in 5m"), "Reminder: Standup in 5m.");
        assert_eq!(format_reminder("Call **Alex**!"), "Reminder: Call Alex!");
        assert_eq!(format_reminder("   "), "Reminder.");
    }
}
