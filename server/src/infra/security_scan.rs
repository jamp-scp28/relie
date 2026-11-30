//! Embedded security scanner for changed files in a repository:
//! 1. In-process `ast-grep` YAML rule pack (`security_rules/*.yaml`) over supported languages.
//! 2. Diff-line secret scanner combining known-token regexes and Shannon entropy checks.
//! 3. Optional `opengrep` CLI pass when installed and enabled.

use ast_grep_config::{CombinedScan, GlobalRules, RuleConfig, Severity, from_yaml_string};
use ast_grep_core::Language;
use ast_grep_core::matcher::PatternBuilder;
use ast_grep_core::tree_sitter::{LanguageExt, StrDoc, TSLanguage};
use ast_grep_core::{Pattern, PatternError};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::process::Command;

const MAX_FILE_BYTES: u64 = 512 * 1024;
const DEFAULT_MIN_ENTROPY: f64 = 4.5;
const MIN_ENTROPY_LEN: usize = 20;
const OPENGREP_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingSeverity {
    Error,
    Warning,
    Info,
    Hint,
}

impl From<&Severity> for FindingSeverity {
    fn from(sev: &Severity) -> Self {
        match sev {
            Severity::Error => Self::Error,
            Severity::Warning => Self::Warning,
            Severity::Info => Self::Info,
            Severity::Hint | Severity::Off => Self::Hint,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingSource {
    AstGrep,
    SecretScan,
    Opengrep,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawSecurityFinding {
    pub rule_id: String,
    pub source: FindingSource,
    pub severity: FindingSeverity,
    pub file: String,
    pub line: usize,
    pub end_line: Option<usize>,
    pub column: Option<usize>,
    pub message: String,
    pub snippet: Option<String>,
    pub cwe: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SecurityScanOptions {
    /// Git base ref to diff against (e.g. `"HEAD"`, `"origin/main"`). Defaults to `HEAD` when `None`.
    pub base_ref: Option<String>,
    /// Explicit repo-relative file paths to scan. When `None`, changed + untracked files are discovered via git.
    pub changed_files: Option<Vec<String>>,
    /// Run `opengrep scan --json` if available on `PATH`.
    pub enable_opengrep: bool,
    /// Minimum Shannon entropy (bits/char) for generic secret detection (default `4.5`).
    pub min_entropy: Option<f64>,
}

/// Supported languages for the embedded `ast-grep` rule pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
pub enum ScanLang {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    CSharp,
    Go,
    Java,
}

impl ScanLang {
    pub fn from_path(path: &str) -> Option<Self> {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_ascii_lowercase();
        if name.ends_with(".min.js") {
            return None;
        }
        Some(match name.rsplit_once('.')?.1 {
            "rs" => Self::Rust,
            "py" | "pyi" => Self::Python,
            "js" | "jsx" | "mjs" | "cjs" => Self::JavaScript,
            "ts" | "mts" | "cts" => Self::TypeScript,
            "tsx" => Self::Tsx,
            "cs" => Self::CSharp,
            "go" => Self::Go,
            "java" => Self::Java,
            _ => return None,
        })
    }

    fn ts_language(self) -> TSLanguage {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
            Self::Java => tree_sitter_java::LANGUAGE.into(),
        }
    }
}

impl Language for ScanLang {
    fn expando_char(&self) -> char {
        // `µ` is a valid identifier char across Rust, Python, Go, JS/TS, C#, and Java,
        // avoiding syntax errors where `$` is invalid (e.g. Python, Go) or special (Rust macros).
        'µ'
    }

    fn pre_process_pattern<'q>(&self, query: &'q str) -> Cow<'q, str> {
        if query.contains('$') {
            Cow::Owned(query.replace('$', "µ"))
        } else {
            Cow::Borrowed(query)
        }
    }

    fn kind_to_id(&self, kind: &str) -> u16 {
        self.ts_language().id_for_node_kind(kind, true)
    }

    fn field_to_id(&self, field: &str) -> Option<u16> {
        self.ts_language().field_id_for_name(field).map(|f| f.get())
    }

    fn build_pattern(&self, builder: &PatternBuilder) -> Result<Pattern, PatternError> {
        builder.build(|src| StrDoc::try_new(src, *self))
    }
}

impl LanguageExt for ScanLang {
    fn get_ts_language(&self) -> TSLanguage {
        self.ts_language()
    }
}

const EMBEDDED_RULES: &[(&str, &str)] = &[
    ("rust.yaml", include_str!("security_rules/rust.yaml")),
    ("python.yaml", include_str!("security_rules/python.yaml")),
    ("javascript.yaml", include_str!("security_rules/javascript.yaml")),
    ("go.yaml", include_str!("security_rules/go.yaml")),
    ("csharp.yaml", include_str!("security_rules/csharp.yaml")),
    ("java.yaml", include_str!("security_rules/java.yaml")),
];

static RULE_PACK: LazyLock<HashMap<ScanLang, Vec<RuleConfig<ScanLang>>>> = LazyLock::new(|| {
    let globals = GlobalRules::default();
    let mut by_lang: HashMap<ScanLang, Vec<RuleConfig<ScanLang>>> = HashMap::new();
    for (name, yaml) in EMBEDDED_RULES {
        let rules = from_yaml_string::<ScanLang>(yaml, &globals)
            .unwrap_or_else(|e| panic!("invalid embedded security rule pack {name}: {e}"));
        for rule in rules {
            if !matches!(rule.severity, Severity::Off) {
                by_lang.entry(rule.language).or_default().push(rule);
            }
        }
    }
    by_lang
});

/// Runs all enabled security scanners on changed files in `repo`.
pub async fn run_security_scan(
    repo: &Path,
    opts: &SecurityScanOptions,
) -> Result<Vec<RawSecurityFinding>, String> {
    if !repo.is_dir() {
        return Err(format!("repository path does not exist: {}", repo.display()));
    }

    let files = match &opts.changed_files {
        Some(explicit) => normalize_paths(explicit),
        None => discover_changed_files(repo, opts.base_ref.as_deref()),
    };

    let mut findings = scan_ast_rules_on_files(repo, &files);

    let min_entropy = opts.min_entropy.unwrap_or(DEFAULT_MIN_ENTROPY);
    let diff_text = collect_diff_for_secrets(repo, opts.base_ref.as_deref(), &files);
    findings.extend(scan_diff_secrets(&diff_text, min_entropy));

    if opts.enable_opengrep && !files.is_empty() {
        findings.extend(scan_opengrep(repo, &files).await);
    }

    dedup_and_sort(&mut findings);
    Ok(findings)
}

/// Scans `files` (repo-relative paths) against the embedded `ast-grep` security rule pack.
pub fn scan_ast_rules_on_files(repo: &Path, files: &[String]) -> Vec<RawSecurityFinding> {
    let mut findings = Vec::new();
    for rel in files {
        let Some(lang) = ScanLang::from_path(rel) else {
            continue;
        };
        let full = repo.join(rel);
        let Ok(meta) = std::fs::metadata(&full) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            continue;
        }
        let Ok(src) = std::fs::read_to_string(&full) else {
            continue;
        };
        findings.extend(scan_ast_str(lang, rel, &src));
    }
    findings
}

/// Scans a single in-memory source string with the embedded `ast-grep` rules for `lang`.
pub fn scan_ast_str(lang: ScanLang, file: &str, src: &str) -> Vec<RawSecurityFinding> {
    let Some(rules) = RULE_PACK.get(&lang) else {
        return Vec::new();
    };
    if rules.is_empty() {
        return Vec::new();
    }
    let Ok(doc) = StrDoc::try_new(src, lang) else {
        return Vec::new();
    };
    let root = ast_grep_core::AstGrep::doc(doc);
    let refs: Vec<&RuleConfig<ScanLang>> = rules.iter().collect();
    let combined = CombinedScan::new(refs);
    let result = combined.scan(&root, false);

    let mut out = Vec::new();
    for (rule, matches) in result.matches {
        let cwe = rule
            .metadata
            .as_ref()
            .and_then(|m| serde_json::to_value(m).ok())
            .and_then(|v| v.get("cwe").and_then(|c| c.as_str()).map(str::to_string));
        for nm in matches {
            let start = nm.start_pos();
            let end = nm.end_pos();
            let raw_text = nm.text();
            let snippet = truncate_snippet(&raw_text, 160);
            out.push(RawSecurityFinding {
                rule_id: rule.id.clone(),
                source: FindingSource::AstGrep,
                severity: FindingSeverity::from(&rule.severity),
                file: file.replace('\\', "/"),
                line: start.line() + 1,
                end_line: Some(end.line() + 1),
                column: Some(start.column(&nm) + 1),
                message: rule.message.clone(),
                snippet: Some(snippet),
                cwe: cwe.clone(),
            });
        }
    }
    out
}

struct SecretPattern {
    rule_id: &'static str,
    severity: FindingSeverity,
    message: &'static str,
    cwe: &'static str,
    regex: Regex,
}

static SECRET_PATTERNS: LazyLock<Vec<SecretPattern>> = LazyLock::new(|| {
    vec![
        SecretPattern {
            rule_id: "secret.aws-access-key",
            severity: FindingSeverity::Error,
            message: "Potential AWS Access Key ID committed in diff",
            cwe: "CWE-798",
            regex: Regex::new(r"\bAKIA[0-9A-Z]{16}\b").unwrap(),
        },
        SecretPattern {
            rule_id: "secret.github-token",
            severity: FindingSeverity::Error,
            message: "Potential GitHub personal/OAuth/app token committed in diff",
            cwe: "CWE-798",
            regex: Regex::new(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9_]{36,}\b|\bgithub_pat_[A-Za-z0-9_]{22}_[A-Za-z0-9_]{59}\b").unwrap(),
        },
        SecretPattern {
            rule_id: "secret.anthropic-key",
            severity: FindingSeverity::Error,
            message: "Potential Anthropic API key committed in diff",
            cwe: "CWE-798",
            regex: Regex::new(r"\bsk-ant-[A-Za-z0-9_-]{20,}\b").unwrap(),
        },
        SecretPattern {
            rule_id: "secret.openai-key",
            severity: FindingSeverity::Error,
            message: "Potential OpenAI API key committed in diff",
            cwe: "CWE-798",
            regex: Regex::new(r"\bsk-(?:proj-|svcacct-)?[A-Za-z0-9_-]{20,}\b").unwrap(),
        },
        SecretPattern {
            rule_id: "secret.slack-token",
            severity: FindingSeverity::Error,
            message: "Potential Slack token committed in diff",
            cwe: "CWE-798",
            regex: Regex::new(r"\bxox[baprs]-[0-9A-Za-z-]{10,}\b").unwrap(),
        },
        SecretPattern {
            rule_id: "secret.google-api-key",
            severity: FindingSeverity::Error,
            message: "Potential Google API key committed in diff",
            cwe: "CWE-798",
            regex: Regex::new(r"\bAIza[0-9A-Za-z\-_]{35}\b").unwrap(),
        },
        SecretPattern {
            rule_id: "secret.stripe-key",
            severity: FindingSeverity::Error,
            message: "Potential Stripe live secret/restricted key committed in diff",
            cwe: "CWE-798",
            regex: Regex::new(r"\b(?:sk|rk)_live_[0-9a-zA-Z]{24,}\b").unwrap(),
        },
        SecretPattern {
            rule_id: "secret.private-key",
            severity: FindingSeverity::Error,
            message: "Private key material committed in diff",
            cwe: "CWE-321",
            regex: Regex::new(r"-----BEGIN (?:RSA |EC |DSA |OPENSSH |PGP )?PRIVATE KEY-----").unwrap(),
        },
    ]
});

static GENERIC_SECRET_ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(?:api[_-]?key|secret[_-]?key|access[_-]?token|auth[_-]?token|client[_-]?secret|password|passwd|private[_-]?key)\s*[:=]\s*["']([^"'\s]{12,})["']"#).unwrap()
});

static QUOTED_TOKEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"["']([^\s"']{20,})["']"#).unwrap()
});

static HUNK_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@").unwrap()
});

/// Scans unified diff added lines (`+`) for secret regexes and high-entropy string literals.
pub fn scan_diff_secrets(diff_text: &str, min_entropy: f64) -> Vec<RawSecurityFinding> {
    let mut out = Vec::new();
    let mut current_file: Option<String> = None;
    let mut current_line: usize = 0;

    for raw_line in diff_text.lines() {
        if let Some(rest) = raw_line.strip_prefix("+++ ") {
            let trimmed = rest.trim();
            current_file = if trimmed == "/dev/null" {
                None
            } else {
                Some(trimmed.strip_prefix("b/").unwrap_or(trimmed).replace('\\', "/"))
            };
            continue;
        }
        if raw_line.starts_with("--- ") || raw_line.starts_with("diff --git ") {
            continue;
        }
        if let Some(caps) = HUNK_HEADER_RE.captures(raw_line) {
            current_line = caps[1].parse::<usize>().unwrap_or(1).saturating_sub(1);
            continue;
        }
        if let Some(added) = raw_line.strip_prefix('+') {
            current_line += 1;
            let Some(file) = current_file.as_deref() else {
                continue;
            };
            scan_added_line(file, current_line, added, min_entropy, &mut out);
        }
    }
    out
}

fn scan_added_line(
    file: &str,
    line_no: usize,
    line: &str,
    min_entropy: f64,
    out: &mut Vec<RawSecurityFinding>,
) {
    let mut matched_ranges: Vec<(usize, usize)> = Vec::new();

    for pat in SECRET_PATTERNS.iter() {
        for m in pat.regex.find_iter(line) {
            matched_ranges.push((m.start(), m.end()));
            out.push(RawSecurityFinding {
                rule_id: pat.rule_id.to_string(),
                source: FindingSource::SecretScan,
                severity: pat.severity,
                file: file.to_string(),
                line: line_no,
                end_line: Some(line_no),
                column: Some(m.start() + 1),
                message: pat.message.to_string(),
                snippet: Some(redact_secret(m.as_str())),
                cwe: Some(pat.cwe.to_string()),
            });
        }
    }

    for caps in GENERIC_SECRET_ASSIGN.captures_iter(line) {
        let Some(val) = caps.get(1) else { continue };
        if overlaps(&matched_ranges, val.start(), val.end()) || is_placeholder_secret(val.as_str()) {
            continue;
        }
        matched_ranges.push((val.start(), val.end()));
        out.push(RawSecurityFinding {
            rule_id: "secret.generic-assignment".to_string(),
            source: FindingSource::SecretScan,
            severity: FindingSeverity::Warning,
            file: file.to_string(),
            line: line_no,
            end_line: Some(line_no),
            column: Some(val.start() + 1),
            message: "Hardcoded credential assignment in diff".to_string(),
            snippet: Some(redact_secret(val.as_str())),
            cwe: Some("CWE-798".to_string()),
        });
    }

    for caps in QUOTED_TOKEN_RE.captures_iter(line) {
        let Some(tok) = caps.get(1) else { continue };
        let s = tok.as_str();
        if s.len() < MIN_ENTROPY_LEN
            || overlaps(&matched_ranges, tok.start(), tok.end())
            || is_placeholder_secret(s)
            || looks_like_non_secret_token(s)
        {
            continue;
        }
        if char_class_count(s) >= 3 && shannon_entropy(s) >= min_entropy {
            out.push(RawSecurityFinding {
                rule_id: "secret.high-entropy".to_string(),
                source: FindingSource::SecretScan,
                severity: FindingSeverity::Warning,
                file: file.to_string(),
                line: line_no,
                end_line: Some(line_no),
                column: Some(tok.start() + 1),
                message: "High-entropy string literal in diff may be a hardcoded secret".to_string(),
                snippet: Some(redact_secret(s)),
                cwe: Some("CWE-798".to_string()),
            });
        }
    }
}

/// Computes Shannon entropy in bits per character.
pub fn shannon_entropy(s: &str) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    let mut counts: HashMap<u8, usize> = HashMap::new();
    let bytes = s.as_bytes();
    for &b in bytes {
        *counts.entry(b).or_insert(0) += 1;
    }
    let len = bytes.len() as f64;
    counts.values().fold(0.0, |acc, &c| {
        let p = c as f64 / len;
        acc - p * p.log2()
    })
}

fn char_class_count(s: &str) -> u8 {
    let mut lower = false;
    let mut upper = false;
    let mut digit = false;
    let mut symbol = false;
    for ch in s.chars() {
        if ch.is_ascii_lowercase() {
            lower = true;
        } else if ch.is_ascii_uppercase() {
            upper = true;
        } else if ch.is_ascii_digit() {
            digit = true;
        } else {
            symbol = true;
        }
    }
    u8::from(lower) + u8::from(upper) + u8::from(digit) + u8::from(symbol)
}

fn overlaps(ranges: &[(usize, usize)], start: usize, end: usize) -> bool {
    ranges.iter().any(|&(s, e)| start < e && end > s)
}

fn is_placeholder_secret(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.contains("example")
        || lower.contains("placeholder")
        || lower.contains("changeme")
        || lower.contains("your_")
        || lower.contains("dummy")
        || lower.contains("test_key")
        || lower.starts_with("${")
        || lower.starts_with("<")
        || s.bytes().all(|b| b == s.as_bytes()[0])
}

fn looks_like_non_secret_token(s: &str) -> bool {
    // Pure hex (e.g. SHA-256), URLs, or Unix/Windows-like multi-segment paths without base64 '=' padding
    s.bytes().all(|b| b.is_ascii_hexdigit())
        || s.starts_with("http://")
        || s.starts_with("https://")
        || (s.starts_with('/') && !s.ends_with('='))
}

fn redact_secret(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 8 {
        return "***".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 2..].iter().collect();
    format!("{head}***{tail}")
}

fn truncate_snippet(s: &str, max_chars: usize) -> String {
    let single = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = single.chars().take(max_chars).collect();
    if single.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

#[derive(Deserialize)]
struct OpengrepOutput {
    #[serde(default)]
    results: Vec<OpengrepResult>,
}

#[derive(Deserialize)]
struct OpengrepResult {
    check_id: String,
    path: String,
    start: OpengrepPos,
    end: Option<OpengrepPos>,
    extra: OpengrepExtra,
}

#[derive(Deserialize)]
struct OpengrepPos {
    line: usize,
    col: Option<usize>,
}

#[derive(Deserialize)]
struct OpengrepExtra {
    message: String,
    severity: Option<String>,
    lines: Option<String>,
}

/// Runs `opengrep scan --json --quiet` on `files` in `repo`, returning empty if `opengrep` is not installed.
pub async fn scan_opengrep(repo: &Path, files: &[String]) -> Vec<RawSecurityFinding> {
    if files.is_empty() {
        return Vec::new();
    }
    let mut cmd = Command::new("opengrep");
    cmd.arg("scan")
        .arg("--json")
        .arg("--quiet")
        .args(files)
        .current_dir(repo)
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(crate::infra::os::NO_WINDOW);

    let Ok(Ok(out)) = tokio::time::timeout(OPENGREP_TIMEOUT, cmd.output()).await else {
        return Vec::new();
    };
    if out.stdout.is_empty() {
        return Vec::new();
    }
    parse_opengrep_json(&String::from_utf8_lossy(&out.stdout))
}

/// Parses `opengrep --json` output into `RawSecurityFinding` items.
pub fn parse_opengrep_json(raw_json: &str) -> Vec<RawSecurityFinding> {
    let Ok(parsed) = serde_json::from_str::<OpengrepOutput>(raw_json) else {
        return Vec::new();
    };
    parsed
        .results
        .into_iter()
        .map(|r| {
            let sev = match r.extra.severity.as_deref().unwrap_or("").to_ascii_uppercase().as_str() {
                "ERROR" | "CRITICAL" | "HIGH" => FindingSeverity::Error,
                "WARNING" | "MEDIUM" => FindingSeverity::Warning,
                "INFO" | "LOW" => FindingSeverity::Info,
                _ => FindingSeverity::Warning,
            };
            RawSecurityFinding {
                rule_id: format!("opengrep.{}", r.check_id),
                source: FindingSource::Opengrep,
                severity: sev,
                file: r.path.replace('\\', "/"),
                line: r.start.line,
                end_line: r.end.map(|e| e.line),
                column: r.start.col,
                message: r.extra.message,
                snippet: r.extra.lines.map(|l| truncate_snippet(&l, 160)),
                cwe: None,
            }
        })
        .collect()
}

fn normalize_paths(paths: &[String]) -> Vec<String> {
    let mut out: Vec<String> = paths
        .iter()
        .map(|p| p.trim().replace('\\', "/"))
        .filter(|p| !p.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

fn run_git(repo: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(repo).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::infra::os::NO_WINDOW);
    }
    let out = cmd.output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn discover_changed_files(repo: &Path, base_ref: Option<&str>) -> Vec<String> {
    let mut files = Vec::new();
    let base = base_ref.unwrap_or("HEAD");
    if let Some(diff_names) = run_git(repo, &["diff", "--name-only", base]) {
        files.extend(diff_names.lines().map(str::to_string));
    }
    if let Some(untracked) = run_git(repo, &["ls-files", "--others", "--exclude-standard"]) {
        files.extend(untracked.lines().map(str::to_string));
    }
    normalize_paths(&files)
}

fn collect_diff_for_secrets(repo: &Path, base_ref: Option<&str>, files: &[String]) -> String {
    let base = base_ref.unwrap_or("HEAD");
    let mut combined = run_git(repo, &["diff", "-U0", base]).unwrap_or_default();

    // Also include untracked files as synthetic `+` diff hunks so newly created files are secret-scanned.
    let untracked: HashSet<String> = run_git(repo, &["ls-files", "--others", "--exclude-standard"])
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().replace('\\', "/"))
        .collect();

    for rel in files {
        if !untracked.contains(rel) {
            continue;
        }
        let full = repo.join(rel);
        let Ok(meta) = std::fs::metadata(&full) else { continue };
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&full) else { continue };
        combined.push_str(&format!("\n+++ b/{rel}\n@@ -0,0 +1,{} @@\n", content.lines().count().max(1)));
        for line in content.lines() {
            combined.push('+');
            combined.push_str(line);
            combined.push('\n');
        }
    }
    combined
}

fn dedup_and_sort(findings: &mut Vec<RawSecurityFinding>) {
    findings.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.rule_id.cmp(&b.rule_id))
    });
    findings.dedup_by(|a, b| {
        a.file == b.file && a.line == b.line && a.rule_id == b.rule_id && a.source == b.source
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_rule_pack_loads_all_languages() {
        assert!(!RULE_PACK.is_empty());
        assert!(RULE_PACK.contains_key(&ScanLang::Rust));
        assert!(RULE_PACK.contains_key(&ScanLang::Python));
        assert!(RULE_PACK.contains_key(&ScanLang::JavaScript));
        assert!(RULE_PACK.contains_key(&ScanLang::TypeScript));
        assert!(RULE_PACK.contains_key(&ScanLang::Tsx));
        assert!(RULE_PACK.contains_key(&ScanLang::Go));
        assert!(RULE_PACK.contains_key(&ScanLang::CSharp));
        assert!(RULE_PACK.contains_key(&ScanLang::Java));
    }

    #[test]
    fn ast_scan_detects_rust_findings_and_ignores_safe_code() {
        let vuln = r#"
fn danger(q: &str) {
    let _ = unsafe { std::mem::transmute::<u32, f32>(1) };
    let _ = std::process::Command::new("sh");
    let _ = sqlx::query(&format!("SELECT * FROM users WHERE name = '{}'", q));
}
"#;
        let findings = scan_ast_str(ScanLang::Rust, "src/db.rs", vuln);
        let ids: Vec<&str> = findings.iter().map(|f| f.rule_id.as_str()).collect();
        assert!(ids.contains(&"rust.unsafe-block"), "got {ids:?}");
        assert!(ids.contains(&"rust.transmute"), "got {ids:?}");
        assert!(ids.contains(&"rust.command-shell"), "got {ids:?}");
        assert!(ids.contains(&"rust.sql-format"), "got {ids:?}");

        let safe = r#"
fn safe_fn() {
    let _ = std::process::Command::new("git");
    let x = 42_u32.to_le_bytes();
    println!("{x:?}");
}
"#;
        assert!(scan_ast_str(ScanLang::Rust, "src/safe.rs", safe).is_empty());
    }

    #[test]
    fn ast_scan_detects_python_and_js_findings() {
        let py = "import os\nos.system('rm -rf /')\neval(user_input)\n";
        let py_ids: Vec<_> = scan_ast_str(ScanLang::Python, "app.py", py)
            .into_iter()
            .map(|f| f.rule_id)
            .collect();
        assert!(py_ids.contains(&"python.subprocess-shell".to_string()));
        assert!(py_ids.contains(&"python.eval-exec".to_string()));

        let js = "el.innerHTML = userHtml;\nnew Function('return 1')();\n";
        let js_ids: Vec<_> = scan_ast_str(ScanLang::JavaScript, "app.js", js)
            .into_iter()
            .map(|f| f.rule_id)
            .collect();
        assert!(js_ids.contains(&"js.dom-xss".to_string()));
        assert!(js_ids.contains(&"js.eval-function".to_string()));
    }

    #[test]
    fn diff_secret_scan_detects_regex_and_entropy_and_redacts() {
        let diff = "\
diff --git a/config.env b/config.env
+++ b/config.env
@@ -1,0 +1,4 @@
+AWS_KEY=AKIA1234567890ABCDEF
+api_key = \"super_secret_prod_password_9876\"
+ENTROPY_VAL=\"aB9$kL2!mN7@pQ4#rS8&tV5*wX1\"
+PLACEHOLDER=\"your_api_key_placeholder_here\"
";
        let findings = scan_diff_secrets(diff, DEFAULT_MIN_ENTROPY);
        let ids: Vec<&str> = findings.iter().map(|f| f.rule_id.as_str()).collect();
        assert!(ids.contains(&"secret.aws-access-key"), "got {ids:?}");
        assert!(ids.contains(&"secret.generic-assignment"), "got {ids:?}");
        assert!(ids.contains(&"secret.high-entropy"), "got {ids:?}");
        assert!(!findings.iter().any(|f| f.line == 4), "placeholder should be ignored");
        for f in &findings {
            let snip = f.snippet.as_deref().unwrap_or("");
            assert!(snip.contains("***"), "secret snippet must be redacted: {snip}");
        }
    }

    #[test]
    fn parses_opengrep_json_output() {
        let json = r#"{
            "results": [{
                "check_id": "rust.lang.security.audit.unsafe",
                "path": "server\\src\\main.rs",
                "start": { "line": 12, "col": 5 },
                "end": { "line": 12, "col": 20 },
                "extra": { "message": "Avoid unsafe", "severity": "WARNING", "lines": "unsafe { foo() }" }
            }]
        }"#;
        let findings = parse_opengrep_json(json);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].source, FindingSource::Opengrep);
        assert_eq!(findings[0].file, "server/src/main.rs");
        assert_eq!(findings[0].line, 12);
        assert_eq!(findings[0].severity, FindingSeverity::Warning);
    }

    #[tokio::test]
    async fn run_security_scan_end_to_end_on_temp_repo() {
        let tmp = std::env::temp_dir().join(format!("relie-sec-scan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("src")).unwrap();

        let init = std::process::Command::new("git")
            .arg("init")
            .current_dir(&tmp)
            .output()
            .unwrap();
        assert!(init.status.success());

        std::fs::write(tmp.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
        std::process::Command::new("git")
            .args(["add", "."])
            .current_dir(&tmp)
            .output()
            .unwrap();
        std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-m", "init"])
            .current_dir(&tmp)
            .output()
            .unwrap();

        std::fs::write(
            tmp.join("src/lib.rs"),
            "pub fn bad() { unsafe { let _ = std::mem::transmute::<u8, i8>(1); } }\n",
        )
        .unwrap();
        std::fs::write(tmp.join("src/keys.txt"), "TOKEN=AKIA1234567890ABCDEF\n").unwrap();

        let opts = SecurityScanOptions {
            enable_opengrep: false,
            ..Default::default()
        };
        let findings = run_security_scan(&tmp, &opts).await.unwrap();
        let ids: Vec<&str> = findings.iter().map(|f| f.rule_id.as_str()).collect();
        assert!(ids.contains(&"rust.unsafe-block"), "got {ids:?}");
        assert!(ids.contains(&"rust.transmute"), "got {ids:?}");
        assert!(ids.contains(&"secret.aws-access-key"), "got {ids:?}");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
