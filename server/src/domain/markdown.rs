//! Agent answers are Markdown; Telegram only understands a small HTML subset (b, i, s, code, pre, a, blockquote).
//! This turns one into the other: headings → bold, lists → bullets, tables → a monospace block.

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Wraps text between pairs of `delim` in `<tag>`, when the pair hugs its content (`**a b**`, not `2 * 3 * 4`).
fn pairs(s: &str, delim: &str, tag: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find(delim) {
        let after = &rest[a + delim.len()..];
        let Some(b) = after.find(delim) else { break };
        let inner = &after[..b];
        if inner.is_empty() || inner.starts_with(' ') || inner.ends_with(' ') {
            out.push_str(&rest[..a + delim.len()]);
            rest = after;
            continue;
        }
        out.push_str(&rest[..a]);
        out.push_str(&format!("<{tag}>{inner}</{tag}>"));
        rest = &after[b + delim.len()..];
    }
    out + rest
}

/// `[text](http…)` → a link; any other target keeps just the text.
fn links(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find('[') {
        let Some(m) = rest[a..].find("](") else { break };
        let Some(e) = rest[a + m..].find(')') else { break };
        let (text, url) = (&rest[a + 1..a + m], &rest[a + m + 2..a + m + e]);
        out.push_str(&rest[..a]);
        if url.starts_with("http://") || url.starts_with("https://") {
            out.push_str(&format!("<a href=\"{}\">{text}</a>", url.replace('"', "&quot;")));
        } else {
            out.push_str(text);
        }
        rest = &rest[a + m + e + 1..];
    }
    out + rest
}

/// One line of text: code spans stay literal, the rest gets links, bold, italic and strikethrough.
fn inline(s: &str) -> String {
    s.split('`')
        .enumerate()
        .map(|(i, part)| {
            if i % 2 == 1 {
                format!("<code>{}</code>", esc(part))
            } else {
                // `_` italics are left out on purpose: they'd mangle snake_case and file names
                pairs(&pairs(&pairs(&links(&esc(part)), "**", "b"), "~~", "s"), "*", "i")
            }
        })
        .collect()
}

/// A Markdown table as aligned monospace rows (Telegram has no tables).
fn table(rows: &[&str]) -> String {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .filter(|r| !r.chars().all(|c| "|-: ".contains(c)))
        .map(|r| r.trim().trim_matches('|').split('|').map(|c| c.trim().replace(['*', '`'], "")).collect())
        .collect();
    let cols = cells.iter().map(Vec::len).max().unwrap_or(0);
    let width: Vec<usize> = (0..cols).map(|i| cells.iter().filter_map(|r| r.get(i)).map(|c| c.chars().count()).max().unwrap_or(0)).collect();
    let lines: Vec<String> = cells
        .iter()
        .map(|r| {
            let padded: Vec<String> = (0..cols).map(|i| format!("{:w$}", r.get(i).map_or("", String::as_str), w = width[i])).collect();
            padded.join("  ").trim_end().to_string()
        })
        .collect();
    format!("<pre>{}</pre>", esc(&lines.join("\n")))
}

/// Markdown → Telegram HTML (parse_mode "HTML").
pub fn to_telegram_html(md: &str) -> String {
    let lines: Vec<&str> = md.lines().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim_start();
        if let Some(lang) = t.strip_prefix("```") {
            let mut body = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with("```") {
                body.push(lines[i]);
                i += 1;
            }
            let lang = lang.trim();
            let class = if lang.is_empty() { String::new() } else { format!(" class=\"language-{}\"", esc(lang)) };
            out.push(format!("<pre><code{class}>{}</code></pre>", esc(&body.join("\n"))));
        } else if t.starts_with('|') {
            let start = i;
            while i + 1 < lines.len() && lines[i + 1].trim_start().starts_with('|') {
                i += 1;
            }
            out.push(table(&lines[start..=i]));
        } else if t.starts_with('>') {
            let mut body = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                body.push(inline(lines[i].trim_start().trim_start_matches('>').trim_start()));
                i += 1;
            }
            out.push(format!("<blockquote>{}</blockquote>", body.join("\n")));
            continue;
        } else if t.starts_with('#') && t.trim_start_matches('#').starts_with(' ') {
            out.push(format!("<b>{}</b>", inline(t.trim_start_matches('#').trim())));
        } else if !t.is_empty() && t.chars().all(|c| "-*_ ".contains(c)) && t.chars().filter(|c| *c != ' ').count() >= 3 {
            out.push("──────────".to_string());
        } else if let Some(item) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("+ ")) {
            let indent = "  ".repeat((line.len() - t.len()) / 2);
            let item = item.strip_prefix("[ ] ").map(|x| format!("☐ {x}")).or_else(|| item.strip_prefix("[x] ").map(|x| format!("☑ {x}")));
            out.push(format!("{indent}• {}", inline(item.as_deref().unwrap_or(&t[2..]))));
        } else {
            out.push(inline(line));
        }
        i += 1;
    }
    out.join("\n")
}

/// Splits Markdown into pieces of at most `max` characters, between paragraphs and never inside a code block,
/// so each piece converts on its own. A paragraph longer than `max` is cut by characters.
pub fn split(md: &str, max: usize) -> Vec<String> {
    let mut blocks: Vec<String> = Vec::new();
    let mut fence = false;
    for line in md.lines() {
        let starts_block = !fence && line.trim().is_empty();
        if line.trim_start().starts_with("```") {
            fence = !fence;
        }
        match blocks.last_mut() {
            Some(b) if !starts_block && !b.is_empty() => {
                b.push('\n');
                b.push_str(line);
            }
            _ if starts_block => blocks.push(String::new()),
            _ => blocks.push(line.to_string()),
        }
    }
    let mut out: Vec<String> = Vec::new();
    for b in blocks.into_iter().filter(|b| !b.trim().is_empty()) {
        let fits = out.last().is_some_and(|last: &String| last.chars().count() + 2 + b.chars().count() <= max);
        if fits {
            let last = out.last_mut().unwrap();
            last.push_str("\n\n");
            last.push_str(&b);
        } else if b.chars().count() <= max {
            out.push(b);
        } else {
            let chars: Vec<char> = b.chars().collect();
            out.extend(chars.chunks(max).map(|c| c.iter().collect::<String>()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_what_telegram_can_show() {
        let h = to_telegram_html("## Done\n\nI wrote **docs/api.md** with *14* endpoints and `a<b>`.\n\n- one\n  - nested\n1. first\n\n> note\n\n---");
        assert!(h.contains("<b>Done</b>"));
        assert!(h.contains("<b>docs/api.md</b>"));
        assert!(h.contains("<i>14</i>"));
        assert!(h.contains("<code>a&lt;b&gt;</code>"));
        assert!(h.contains("• one\n  • nested"));
        assert!(h.contains("1. first"));
        assert!(h.contains("<blockquote>note</blockquote>"));
        assert!(h.contains("──"));
    }

    #[test]
    fn escapes_html_and_keeps_only_web_links() {
        let h = to_telegram_html("<script>x</script> [ok](https://e.com) [bad](javascript:alert(1)) snake_case_name 2 * 3 * 4");
        assert!(h.contains("&lt;script&gt;"));
        assert!(h.contains("<a href=\"https://e.com\">ok</a>"));
        assert!(!h.contains("javascript"));
        assert!(h.contains("snake_case_name"));
        assert!(h.contains("2 * 3 * 4"));
    }

    #[test]
    fn code_blocks_and_tables_become_pre() {
        let h = to_telegram_html("```rust\nlet a = 1 < 2;\n```\n| A | Bee |\n|---|---|\n| 1 | **2** |");
        assert!(h.contains("<pre><code class=\"language-rust\">let a = 1 &lt; 2;</code></pre>"));
        assert!(h.contains("<pre>A  Bee\n1  2</pre>"));
    }

    #[test]
    fn splits_between_paragraphs_not_inside_code() {
        let md = format!("{}\n\n```\n{}\n\nstill code\n```\n\nend", "a".repeat(30), "b".repeat(30));
        let parts = split(&md, 50);
        assert_eq!(parts[0], "a".repeat(30));
        assert!(parts[1].starts_with("```") && parts[1].ends_with("```"), "{parts:?}");
        assert_eq!(parts[2], "end");
        assert!(split(&"x".repeat(120), 50).iter().all(|p| p.chars().count() <= 50));
    }
}
