//! Conventional commit message formatting for Relie commits, task merges, and batch merges.
//! Builds `<type>(<scope>): <=72-char subject` with an optional diff-stat or file-list body.

const MAX_SUBJECT_CHARS: usize = 72;
const MAX_SCOPE_CHARS: usize = 16;
const MAX_BODY_FILES: usize = 20;

const VALID_TYPES: &[&str] = &[
    "feat", "fix", "refactor", "docs", "test", "chore", "build", "ci", "perf", "style",
];

/// Builds a conventional commit message for a direct commit (e.g. commit gate or worker auto-commit).
pub fn for_commit(title: &str, files: &[String], diff_stat: Option<&str>) -> String {
    let cleaned = clean_title(title);
    let (explicit_type, explicit_scope, desc) = parse_conventional(&cleaned);
    let commit_type = explicit_type.unwrap_or_else(|| infer_type(&desc, files, "chore"));
    let scope = explicit_scope
        .map(|s| sanitize_scope(&s, "repo"))
        .unwrap_or_else(|| infer_scope(files, "repo"));
    let desc = if desc.is_empty() {
        if files.is_empty() {
            "update repository".to_string()
        } else {
            format!("update {} file(s)", files.len())
        }
    } else {
        desc
    };
    let subject = build_subject(&commit_type, &scope, &desc);
    let body = format_body(&[], files, diff_stat);
    join_subject_body(subject, body)
}

/// Builds a conventional merge commit message for merging a batch task branch into the integration branch.
pub fn for_task_merge(
    task_id: i64,
    task_title: &str,
    worker_branch: &str,
    files: &[String],
    diff_stat: Option<&str>,
) -> String {
    let cleaned = clean_title(task_title);
    let (explicit_type, explicit_scope, desc) = parse_conventional(&cleaned);
    let commit_type = explicit_type.unwrap_or_else(|| infer_type(&desc, files, "feat"));
    let scope = explicit_scope
        .map(|s| sanitize_scope(&s, "batch"))
        .unwrap_or_else(|| infer_scope(files, "batch"));
    let desc = if desc.is_empty() {
        format!("merge task #{task_id}")
    } else {
        desc
    };
    let subject = build_subject(&commit_type, &scope, &desc);
    let mut meta = vec![format!("Task: #{task_id}")];
    if !worker_branch.trim().is_empty() {
        meta.push(format!("Branch: {}", worker_branch.trim()));
    }
    let body = format_body(&meta, files, diff_stat);
    join_subject_body(subject, body)
}

/// Builds a conventional merge commit message for merging an integration branch into the base branch.
pub fn for_batch_merge(
    integration_branch: &str,
    base_branch: &str,
    files: &[String],
    diff_stat: Option<&str>,
) -> String {
    let commit_type = infer_type("", files, "chore");
    let scope = infer_scope(files, "batch");
    let int_short = integration_branch.trim().rsplit('/').next().unwrap_or(integration_branch.trim());
    let base = base_branch.trim();
    let desc = if int_short.is_empty() {
        format!("merge into {base}")
    } else if base.is_empty() {
        format!("merge {int_short}")
    } else {
        format!("merge {int_short} into {base}")
    };
    let subject = build_subject(&commit_type, &scope, &desc);
    let mut meta = Vec::new();
    if !integration_branch.trim().is_empty() && !base.is_empty() {
        meta.push(format!("Merge: {} -> {}", integration_branch.trim(), base));
    }
    let body = format_body(&meta, files, diff_stat);
    join_subject_body(subject, body)
}

fn clean_title(raw: &str) -> String {
    let single_line: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut s = single_line.trim();
    for prefix in ["[Gate] ", "[gate] ", "goal: ", "Goal: ", "relie: ", "Relie: "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim();
        }
    }
    s.to_string()
}

fn parse_conventional(s: &str) -> (Option<String>, Option<String>, String) {
    let Some((head, rest)) = s.split_once(':') else {
        return (None, None, s.to_string());
    };
    let head = head.trim();
    let (ty, scope) = if let Some((t, sc)) = head.split_once('(') {
        if let Some(sc) = sc.strip_suffix(')') {
            (t.trim().to_ascii_lowercase(), Some(sc.trim().to_string()))
        } else {
            return (None, None, s.to_string());
        }
    } else {
        (head.to_ascii_lowercase(), None)
    };
    if VALID_TYPES.contains(&ty.as_str()) {
        (Some(ty), scope.filter(|sc| !sc.is_empty()), rest.trim().to_string())
    } else {
        (None, None, s.to_string())
    }
}

fn infer_type(desc: &str, files: &[String], default: &str) -> String {
    let lower = desc.to_ascii_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |keys: &[&str]| words.iter().any(|w| keys.contains(w));

    if has(&["fix", "fixes", "fixed", "bug", "broken", "crash", "error", "fail", "failure", "failures", "conflict", "conflicts", "resolve", "regression", "patch"]) {
        return "fix".into();
    }
    if has(&["refactor", "clean", "cleanup", "rename", "extract", "simplify", "reorganize"]) {
        return "refactor".into();
    }
    if has(&["perf", "optimize", "speed", "latency", "memory", "ram", "cache"]) {
        return "perf".into();
    }
    if has(&["test", "tests", "spec", "verify"]) {
        return "test".into();
    }
    if has(&["doc", "docs", "readme", "wiki", "comment", "changelog"]) {
        return "docs".into();
    }
    if has(&["add", "implement", "create", "new", "feature", "support", "wire", "enable", "ship"]) {
        return "feat".into();
    }

    if !files.is_empty() {
        let all_docs = files.iter().all(|f| {
            let l = f.to_ascii_lowercase();
            l.ends_with(".md") || l.ends_with(".txt") || l.ends_with(".rst")
        });
        if all_docs {
            return "docs".into();
        }
        let all_tests = files.iter().all(|f| {
            let l = f.to_ascii_lowercase();
            l.contains("/tests/") || l.starts_with("tests/") || l.contains("_test.") || l.contains(".test.") || l.contains(".spec.")
        });
        if all_tests {
            return "test".into();
        }
    }

    default.into()
}

fn infer_scope(files: &[String], fallback: &str) -> String {
    if files.is_empty() {
        return fallback.into();
    }
    let norm: Vec<Vec<String>> = files
        .iter()
        .map(|f| {
            let replaced = f.replace('\\', "/");
            let trimmed = replaced.trim().trim_start_matches("./");
            trimmed
                .split('/')
                .filter(|seg| !seg.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|parts| !parts.is_empty())
        .collect();

    if norm.is_empty() {
        return fallback.into();
    }

    if norm.len() == 1 {
        let parts = &norm[0];
        if let Some(file) = parts.last() {
            let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
            let stem_lower = stem.to_ascii_lowercase();
            if !matches!(stem_lower.as_str(), "mod" | "lib" | "main" | "index" | "readme") {
                return sanitize_scope(stem, fallback);
            }
        }
        for seg in parts[..parts.len().saturating_sub(1)].iter().rev() {
            if !matches!(seg.to_ascii_lowercase().as_str(), "src" | "lib") {
                return sanitize_scope(seg, fallback);
            }
        }
        return sanitize_scope(&norm[0][0], fallback);
    }

    // Multiple files: find longest common directory prefix.
    let min_dir_len = norm.iter().map(|p| p.len().saturating_sub(1)).min().unwrap_or(0);
    let mut common: Vec<&str> = Vec::new();
    for i in 0..min_dir_len {
        let seg = &norm[0][i];
        if norm.iter().all(|p| p[i] == *seg) {
            common.push(seg);
        } else {
            break;
        }
    }
    for seg in common.iter().rev() {
        if !matches!(seg.to_ascii_lowercase().as_str(), "src" | "lib") {
            return sanitize_scope(seg, fallback);
        }
    }
    if let Some(first) = common.first() {
        return sanitize_scope(first, fallback);
    }
    fallback.into()
}

fn sanitize_scope(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        let c = ch.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= MAX_SCOPE_CHARS {
            break;
        }
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '_').to_string();
    if trimmed.is_empty() {
        fallback.into()
    } else {
        trimmed
    }
}

fn build_subject(commit_type: &str, scope: &str, desc: &str) -> String {
    let prefix = format!("{commit_type}({scope}): ");
    let prefix_chars = prefix.chars().count();
    let max_desc = MAX_SUBJECT_CHARS.saturating_sub(prefix_chars);
    let desc = desc.trim();
    if desc.chars().count() <= max_desc {
        format!("{prefix}{desc}")
    } else if max_desc == 0 {
        prefix.chars().take(MAX_SUBJECT_CHARS).collect()
    } else {
        let cut: String = desc.chars().take(max_desc.saturating_sub(1)).collect();
        format!("{prefix}{}…", cut.trim_end())
    }
}

fn format_body(meta: &[String], files: &[String], diff_stat: Option<&str>) -> String {
    let mut sections: Vec<String> = Vec::new();
    if !meta.is_empty() {
        sections.push(meta.join("\n"));
    }
    if let Some(stat) = diff_stat.map(str::trim).filter(|s| !s.is_empty()) {
        sections.push(stat.to_string());
    } else if !files.is_empty() {
        let mut lines = vec![format!("Files ({}):", files.len())];
        for f in files.iter().take(MAX_BODY_FILES) {
            lines.push(format!("- {f}"));
        }
        if files.len() > MAX_BODY_FILES {
            lines.push(format!("... and {} more", files.len() - MAX_BODY_FILES));
        }
        sections.push(lines.join("\n"));
    }
    sections.join("\n\n")
}

fn join_subject_body(subject: String, body: String) -> String {
    if body.is_empty() {
        subject
    } else {
        format!("{subject}\n\n{body}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subject_respects_72_char_limit_and_conventional_format() {
        let long_title = "goal: fixes in relie, 2. Do Parakeet and Kokoro have FP16? Yes — both have drop-in FP16 ONNX builds, and moving to FP16 cuts memory significantly";
        let files = vec!["server/src/app/gates.rs".into()];
        let msg = for_commit(long_title, &files, Some(" server/src/app/gates.rs | 10 +++++-----\n 1 file changed, 5 insertions(+), 5 deletions(-)"));
        let first_line = msg.lines().next().unwrap();
        assert!(first_line.starts_with("fix(gates): "), "got: {first_line}");
        assert!(first_line.chars().count() <= 72, "len={} line={first_line}", first_line.chars().count());
        assert!(first_line.ends_with('…'));
        assert!(msg.contains("1 file changed"));
    }

    #[test]
    fn preserves_explicit_conventional_prefix() {
        let files = vec!["ui/src/App.tsx".into()];
        let msg = for_commit("feat(ui): add compact batch card", &files, None);
        let first_line = msg.lines().next().unwrap();
        assert_eq!(first_line, "feat(ui): add compact batch card");
        assert!(msg.contains("Files (1):\n- ui/src/App.tsx"));
    }

    #[test]
    fn for_task_merge_formats_subject_and_diff_stat() {
        let files = vec![
            "server/src/domain/commit_msg.rs".into(),
            "server/src/domain/mod.rs".into(),
        ];
        let stat = " server/src/domain/commit_msg.rs | 120 ++++\n 2 files changed, 121 insertions(+)";
        let msg = for_task_merge(107, "Add commit_msg module", "relie/b19-t107", &files, Some(stat));
        let first_line = msg.lines().next().unwrap();
        assert_eq!(first_line, "feat(domain): Add commit_msg module");
        assert!(msg.contains("Task: #107"));
        assert!(msg.contains("Branch: relie/b19-t107"));
        assert!(msg.contains("2 files changed"));
    }

    #[test]
    fn for_batch_merge_formats_subject_and_meta() {
        let files = vec!["README.md".into(), "docs/guide.md".into()];
        let stat = " README.md | 4 ++--\n 2 files changed, 2 insertions(+), 2 deletions(-)";
        let msg = for_batch_merge("relie/goal-69-b19", "main", &files, Some(stat));
        let first_line = msg.lines().next().unwrap();
        assert_eq!(first_line, "docs(batch): merge goal-69-b19 into main");
        assert!(msg.contains("Merge: relie/goal-69-b19 -> main"));
        assert!(msg.contains("2 files changed"));
    }

    #[test]
    fn empty_title_and_files_still_produce_valid_subject() {
        let msg = for_commit("", &[], None);
        assert_eq!(msg, "chore(repo): update repository");
    }
}
