//! Native blast-radius and gap engine built on top of `codemap`'s `tags.json` cache, `git diff -U0`, and
//! `git log -n 200`. Computes modified symbols, 1-2 hop untouched callers, historical co-change gaps, and test gaps
//! in-process without external graph tools.

use super::{build_cache_in_memory, extract_files_in_memory, Cache, Def, Lang, CACHE_FILE, CACHE_VERSION};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::process::Command;

const COCHANGE_LOG_LIMIT: usize = 200;
const MAX_COCHANGE_COMMIT_FILES: usize = 50;
const MIN_COCHANGE_COMMITS: usize = 2;
const MIN_COCHANGE_COUNT: usize = 2;
const MIN_COCHANGE_CONFIDENCE: f64 = 0.4;
/// Symbols defined in more than this many files (e.g. `new`, `default`, `fmt`) are too ambiguous for caller tracing.
const MAX_AMBIGUOUS_DEFINERS: usize = 15;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModifiedSymbol {
    pub file: String,
    pub name: String,
    /// 1-based line number of the definition.
    pub line: u32,
    /// Enclosing scope headers (e.g. `impl Foo {`), outermost first.
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UntouchedCaller {
    pub file: String,
    /// 1 = directly references a modified symbol; 2 = references a symbol defined in a hop-1 caller.
    pub hop: u8,
    pub via_symbols: Vec<String>,
    /// Representative definitions in `file`.
    pub defs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CochangeGap {
    pub changed_file: String,
    pub missing_file: String,
    pub cochange_count: usize,
    pub changed_file_commits: usize,
    pub confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TestGap {
    pub changed_file: String,
    pub candidate_tests: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RawImpactDelta {
    pub changed_files: Vec<String>,
    pub modified_symbols: Vec<ModifiedSymbol>,
    pub untouched_callers: Vec<UntouchedCaller>,
    pub cochange_gaps: Vec<CochangeGap>,
    pub test_gaps: Vec<TestGap>,
}

/// 1-based inclusive changed line ranges per repo-relative file (forward slashes).
type Hunks = BTreeMap<String, Vec<(usize, usize)>>;

#[derive(Default)]
struct ParsedDiff {
    hunks: Hunks,
    inline_test_files: HashSet<String>,
}

/// Computes the blast-radius and gap delta for `repo` against `base_ref` (or `HEAD` / working tree when `None`),
/// using `tags.json` in `map_dir` read-only when present (refreshing changed files in memory) or building an
/// in-memory tag cache when absent, plus `git log -n 200` for co-change coupling. Never mutates `map_dir`.
pub fn compute_impact_delta(repo: &Path, map_dir: &Path, base_ref: Option<&str>) -> Result<RawImpactDelta, String> {
    if !repo.is_dir() {
        return Err(format!("{} isn't a folder", repo.display()));
    }
    let diff_text = run_git_diff(repo, base_ref)?;
    let parsed = parse_unified_diff(&diff_text);
    let cache = load_cache_read_only(repo, map_dir, &parsed.hunks);
    let commits = read_cochange_commits(repo, COCHANGE_LOG_LIMIT);
    Ok(compute_impact_from_parsed(&cache, parsed, &commits, Some(repo)))
}

fn load_cache_read_only(repo: &Path, map_dir: &Path, hunks: &Hunks) -> Cache {
    let cache_file = map_dir.join(CACHE_FILE);
    let existing = std::fs::read_to_string(&cache_file)
        .ok()
        .and_then(|text| serde_json::from_str::<Cache>(&text).ok())
        .filter(|c| c.version == CACHE_VERSION);

    match existing {
        Some(mut cache) => {
            // Re-extract FileTags in memory for all changed files present in `repo` so shifted
            // line numbers and newly added files match the diff without mutating shared `map_dir`.
            let to_refresh: Vec<String> = hunks
                .keys()
                .filter(|rel| Lang::of(rel).is_some() && repo.join(rel).is_file())
                .cloned()
                .collect();
            if !to_refresh.is_empty() {
                for (rel, tags) in extract_files_in_memory(repo, &to_refresh) {
                    cache.files.insert(rel, tags);
                }
            }
            cache
        }
        None => build_cache_in_memory(repo),
    }
}

fn git_cmd(repo: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::infra::os::NO_WINDOW);
    }
    cmd
}

fn run_git_diff(repo: &Path, base_ref: Option<&str>) -> Result<String, String> {
    let target = match base_ref {
        Some(r) => Some(r.to_string()),
        None => {
            let has_head = git_cmd(repo)
                .args(["rev-parse", "--verify", "HEAD"])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            has_head.then(|| "HEAD".to_string())
        }
    };
    let mut cmd = git_cmd(repo);
    cmd.args(["diff", "-U0"]);
    if let Some(ref r) = target {
        cmd.arg(r);
    }
    let out = cmd.output().map_err(|e| format!("Failed to run git diff: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git diff failed: {}", stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn read_cochange_commits(repo: &Path, limit: usize) -> Vec<Vec<String>> {
    let Ok(out) = git_cmd(repo)
        .args(["log", "-n", &limit.to_string(), "--name-only", "--pretty=format:---COMMIT---"])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_cochange_log(&String::from_utf8_lossy(&out.stdout))
}

fn parse_cochange_log(log: &str) -> Vec<Vec<String>> {
    let mut commits = Vec::new();
    let mut current = BTreeSet::new();
    for raw in log.lines() {
        let line = raw.trim();
        if line == "---COMMIT---" {
            if !current.is_empty() {
                commits.push(current.into_iter().collect());
                current = BTreeSet::new();
            }
            continue;
        }
        if !line.is_empty() {
            current.insert(norm_path(line));
        }
    }
    if !current.is_empty() {
        commits.push(current.into_iter().collect());
    }
    commits
}

fn norm_path(p: &str) -> String {
    p.trim().replace('\\', "/")
}

fn parse_unified_diff(diff: &str) -> ParsedDiff {
    let mut parsed = ParsedDiff::default();
    let mut old_file: Option<String> = None;
    let mut cur: Option<String> = None;

    for line in diff.lines() {
        if let Some(p) = line.strip_prefix("--- ") {
            old_file = p.strip_prefix("a/").map(norm_path);
        } else if let Some(p) = line.strip_prefix("+++ ") {
            cur = match p.strip_prefix("b/") {
                Some(p) => Some(norm_path(p)),
                None => {
                    if let Some(f) = old_file.take() {
                        parsed.hunks.entry(f).or_default().push((1, usize::MAX));
                    }
                    None
                }
            };
        } else if let (Some(f), Some(h)) = (&cur, line.strip_prefix("@@ ")) {
            let Some(new_part) = h.split_whitespace().find_map(|t| t.strip_prefix('+')) else {
                continue;
            };
            let mut it = new_part.split(',');
            let start: usize = it.next().and_then(|n| n.parse().ok()).unwrap_or(1).max(1);
            let count: usize = it.next().and_then(|n| n.parse().ok()).unwrap_or(1);
            let end = if count == 0 { start + 1 } else { start + count - 1 };
            parsed.hunks.entry(f.clone()).or_default().push((start, end));
        } else if let (Some(f), Some(added)) = (&cur, line.strip_prefix('+')) {
            if !line.starts_with("+++ ") && has_inline_test_marker(added) {
                parsed.inline_test_files.insert(f.clone());
            }
        }
    }
    parsed
}

fn has_inline_test_marker(line: &str) -> bool {
    let t = line.trim();
    t.contains("#[test]")
        || t.contains("#[cfg(test)]")
        || t.starts_with("def test_")
        || t.starts_with("async def test_")
        || t.starts_with("func Test")
        || t.starts_with("it(")
        || t.starts_with("test(")
}

#[cfg(test)]
fn compute_impact_from_inputs(
    cache: &Cache,
    diff_text: &str,
    commits: &[Vec<String>],
    repo: Option<&Path>,
) -> RawImpactDelta {
    compute_impact_from_parsed(cache, parse_unified_diff(diff_text), commits, repo)
}

fn compute_impact_from_parsed(
    cache: &Cache,
    parsed: ParsedDiff,
    commits: &[Vec<String>],
    repo: Option<&Path>,
) -> RawImpactDelta {
    let changed_files: Vec<String> = parsed.hunks.keys().cloned().collect();
    let changed_set: HashSet<&str> = changed_files.iter().map(String::as_str).collect();

    let modified_symbols = find_modified_symbols(cache, &parsed.hunks);
    let untouched_callers = find_untouched_callers(cache, &changed_set, &modified_symbols);
    let cochange_gaps = find_cochange_gaps(&changed_files, &changed_set, commits, cache, repo);
    let test_gaps = find_test_gaps(
        cache,
        &changed_files,
        &changed_set,
        &modified_symbols,
        &parsed.inline_test_files,
    );

    RawImpactDelta {
        changed_files,
        modified_symbols,
        untouched_callers,
        cochange_gaps,
        test_gaps,
    }
}

fn find_modified_symbols(cache: &Cache, hunks: &Hunks) -> Vec<ModifiedSymbol> {
    let mut out = Vec::new();
    for (file, ranges) in hunks {
        let Some(tags) = cache.files.get(file) else { continue };
        let mut defs: Vec<&Def> = tags.defs.iter().collect();
        defs.sort_by_key(|d| d.line);

        for (i, d) in defs.iter().enumerate() {
            let start = d.line as usize + 1;
            // Each definition spans until the line before the next definition starts.
            let end = defs
                .iter()
                .skip(i + 1)
                .find(|next| next.line > d.line)
                .map(|next| next.line as usize)
                .unwrap_or(usize::MAX);
            if ranges.iter().any(|&(hs, he)| hs <= end && he >= start) {
                let scopes = d
                    .scopes
                    .iter()
                    .filter_map(|row| tags.lines.get(row).cloned())
                    .collect();
                out.push(ModifiedSymbol {
                    file: file.clone(),
                    name: d.name.clone(),
                    line: start as u32,
                    scopes,
                });
            }
        }
    }
    out
}

fn find_untouched_callers(
    cache: &Cache,
    changed_set: &HashSet<&str>,
    modified_symbols: &[ModifiedSymbol],
) -> Vec<UntouchedCaller> {
    if modified_symbols.is_empty() {
        return Vec::new();
    }

    let mut definer_counts: HashMap<&str, usize> = HashMap::new();
    for tags in cache.files.values() {
        let unique: HashSet<&str> = tags.defs.iter().map(|d| d.name.as_str()).collect();
        for sym in unique {
            *definer_counts.entry(sym).or_default() += 1;
        }
    }

    let is_specific = |sym: &str| definer_counts.get(sym).copied().unwrap_or(0) <= MAX_AMBIGUOUS_DEFINERS;

    let hop1_targets: BTreeSet<&str> = modified_symbols
        .iter()
        .map(|s| s.name.as_str())
        .filter(|s| is_specific(s))
        .collect();

    if hop1_targets.is_empty() {
        return Vec::new();
    }

    let mut hop1_files: HashSet<&str> = HashSet::new();
    let mut hop2_targets: BTreeSet<&str> = BTreeSet::new();
    let mut callers = Vec::new();

    for (file, tags) in &cache.files {
        let f = file.as_str();
        if changed_set.contains(f) || is_test_file(f) {
            continue;
        }
        let via: BTreeSet<String> = tags
            .refs
            .iter()
            .filter(|r| hop1_targets.contains(r.as_str()))
            .cloned()
            .collect();
        if !via.is_empty() {
            hop1_files.insert(f);
            for d in &tags.defs {
                if is_specific(&d.name) {
                    hop2_targets.insert(d.name.as_str());
                }
            }
            callers.push(UntouchedCaller {
                file: file.clone(),
                hop: 1,
                via_symbols: via.into_iter().collect(),
                defs: collect_def_names(&tags.defs),
            });
        }
    }

    if !hop2_targets.is_empty() {
        for (file, tags) in &cache.files {
            let f = file.as_str();
            if changed_set.contains(f) || hop1_files.contains(f) || is_test_file(f) {
                continue;
            }
            let via: BTreeSet<String> = tags
                .refs
                .iter()
                .filter(|r| hop2_targets.contains(r.as_str()))
                .cloned()
                .collect();
            if !via.is_empty() {
                callers.push(UntouchedCaller {
                    file: file.clone(),
                    hop: 2,
                    via_symbols: via.into_iter().collect(),
                    defs: collect_def_names(&tags.defs),
                });
            }
        }
    }

    callers.sort_by(|a, b| a.hop.cmp(&b.hop).then_with(|| a.file.cmp(&b.file)));
    callers
}

fn collect_def_names(defs: &[Def]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    for d in defs {
        seen.insert(d.name.clone());
    }
    seen.into_iter().collect()
}

fn find_cochange_gaps(
    changed_files: &[String],
    changed_set: &HashSet<&str>,
    commits: &[Vec<String>],
    cache: &Cache,
    repo: Option<&Path>,
) -> Vec<CochangeGap> {
    let mut file_commits: HashMap<&str, usize> = HashMap::new();
    let mut pair_counts: HashMap<(&str, &str), usize> = HashMap::new();

    for commit in commits {
        if commit.is_empty() || commit.len() > MAX_COCHANGE_COMMIT_FILES {
            continue;
        }
        for f in commit {
            if changed_set.contains(f.as_str()) {
                *file_commits.entry(f.as_str()).or_default() += 1;
            }
        }
        if commit.len() <= 1 {
            continue;
        }
        for a in commit {
            if !changed_set.contains(a.as_str()) {
                continue;
            }
            for b in commit {
                if a != b && !changed_set.contains(b.as_str()) {
                    *pair_counts.entry((a.as_str(), b.as_str())).or_default() += 1;
                }
            }
        }
    }

    let partner_exists = |path: &str| {
        cache.files.contains_key(path) || repo.is_some_and(|r| r.join(path).is_file())
    };

    let mut gaps = Vec::new();
    for changed in changed_files {
        let total = file_commits.get(changed.as_str()).copied().unwrap_or(0);
        if total < MIN_COCHANGE_COMMITS {
            continue;
        }
        for (&(a, b), &count) in &pair_counts {
            if a != changed.as_str() || count < MIN_COCHANGE_COUNT || !partner_exists(b) {
                continue;
            }
            let confidence = count as f64 / total as f64;
            if confidence >= MIN_COCHANGE_CONFIDENCE {
                gaps.push(CochangeGap {
                    changed_file: changed.clone(),
                    missing_file: b.to_string(),
                    cochange_count: count,
                    changed_file_commits: total,
                    confidence,
                });
            }
        }
    }

    gaps.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then_with(|| b.cochange_count.cmp(&a.cochange_count))
            .then_with(|| a.changed_file.cmp(&b.changed_file))
            .then_with(|| a.missing_file.cmp(&b.missing_file))
    });
    gaps
}

fn find_test_gaps(
    cache: &Cache,
    changed_files: &[String],
    changed_set: &HashSet<&str>,
    modified_symbols: &[ModifiedSymbol],
    inline_test_files: &HashSet<String>,
) -> Vec<TestGap> {
    let any_test_touched = changed_files.iter().any(|f| is_test_file(f));
    let test_files_in_cache: Vec<&str> = cache
        .files
        .keys()
        .map(String::as_str)
        .filter(|f| is_test_file(f))
        .collect();

    let mut modified_by_file: HashMap<&str, HashSet<&str>> = HashMap::new();
    for s in modified_symbols {
        modified_by_file.entry(s.file.as_str()).or_default().insert(s.name.as_str());
    }

    let mut gaps = Vec::new();
    for file in changed_files {
        if is_test_file(file) || Lang::of(file).is_none() || inline_test_files.contains(file) {
            continue;
        }
        let stem = file_stem_for_test_match(file);
        let mod_syms = modified_by_file.get(file.as_str());

        let mut candidates: BTreeSet<String> = BTreeSet::new();
        for &tf in &test_files_in_cache {
            let tf_lower = tf.to_ascii_lowercase();
            let stem_match = stem.as_ref().is_some_and(|s| tf_lower.contains(s.as_str()));
            let ref_match = mod_syms.is_some_and(|syms| {
                cache.files[tf]
                    .refs
                    .iter()
                    .any(|r| syms.contains(r.as_str()))
            });
            if stem_match || ref_match {
                candidates.insert(tf.to_string());
            }
        }

        if !candidates.is_empty() {
            let any_candidate_touched = candidates.iter().any(|c| changed_set.contains(c.as_str()));
            if !any_candidate_touched {
                gaps.push(TestGap {
                    changed_file: file.clone(),
                    candidate_tests: candidates.into_iter().collect(),
                    reason: "related_tests_not_modified".into(),
                });
            }
        } else if !any_test_touched && mod_syms.is_some_and(|s| !s.is_empty()) {
            gaps.push(TestGap {
                changed_file: file.clone(),
                candidate_tests: Vec::new(),
                reason: "no_test_files_in_diff".into(),
            });
        }
    }
    gaps
}

fn file_stem_for_test_match(path: &str) -> Option<String> {
    let norm = norm_path(path).to_ascii_lowercase();
    let file_name = norm.rsplit('/').next()?;
    let stem = file_name.rsplit_once('.').map(|(s, _)| s).unwrap_or(file_name);
    if stem == "mod" || stem == "lib" || stem == "index" || stem == "__init__" {
        // Use parent directory name for index/mod files (e.g. `codemap/mod.rs` -> `codemap`).
        let mut parts = norm.rsplit('/');
        let _ = parts.next();
        return parts.next().filter(|p| p.len() >= 3).map(str::to_string);
    }
    (stem.len() >= 3).then(|| stem.to_string())
}

pub fn is_test_file(path: &str) -> bool {
    let p = norm_path(path).to_ascii_lowercase();
    let name = p.rsplit('/').next().unwrap_or(&p);
    p.starts_with("test/")
        || p.starts_with("tests/")
        || p.contains("/test/")
        || p.contains("/tests/")
        || p.contains("/__tests__/")
        || p.contains("/spec/")
        || p.contains(".tests/")
        || p.contains(".unittests/")
        || p.contains(".integrationtests/")
        || name.starts_with("test_")
        || name.ends_with("_test.rs")
        || name.ends_with("_tests.rs")
        || name.ends_with("_test.py")
        || name.ends_with("_test.go")
        || name.ends_with("test.cs")
        || name.ends_with("tests.cs")
        || name.ends_with("test.java")
        || name.ends_with("tests.java")
        || name.ends_with(".test.ts")
        || name.ends_with(".spec.ts")
        || name.ends_with(".test.tsx")
        || name.ends_with(".spec.tsx")
        || name.ends_with(".test.js")
        || name.ends_with(".spec.js")
        || name.ends_with(".test.jsx")
        || name.ends_with(".spec.jsx")
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{build, FileTags, MAP_FILE};

    fn def(name: &str, line: u32) -> Def {
        Def { name: name.into(), line, scopes: vec![] }
    }

    #[test]
    fn parses_unified_diff_hunks_and_deletions() {
        let diff = "\
--- a/src/foo.rs
+++ b/src/foo.rs
@@ -10,0 +11,3 @@ fn bar
+line1
+line2
+line3
@@ -20,2 +23,0 @@ fn baz
--- a/src/old.rs
+++ /dev/null
@@ -1,5 +0,0 @@
";
        let parsed = parse_unified_diff(diff);
        assert_eq!(parsed.hunks["src/foo.rs"], vec![(11, 13), (23, 24)]);
        assert_eq!(parsed.hunks["src/old.rs"], vec![(1, usize::MAX)]);
    }

    #[test]
    fn identifies_modified_symbols_from_spans() {
        let mut cache = Cache { version: CACHE_VERSION, tokens: 1024, files: BTreeMap::new() };
        let mut lines = BTreeMap::new();
        lines.insert(4, "impl Foo {".into());
        cache.files.insert(
            "src/lib.rs".into(),
            FileTags {
                defs: vec![
                    Def { name: "alpha".into(), line: 5, scopes: vec![4] },
                    def("beta", 20),
                ],
                lines,
                ..Default::default()
            },
        );
        // Edit on 1-based line 12 falls inside `alpha` (lines 6..=20), not `beta` (21..=MAX).
        let diff = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -12 +12 @@\n+    x();\n";
        let delta = compute_impact_from_inputs(&cache, diff, &[], None);
        assert_eq!(delta.modified_symbols.len(), 1);
        assert_eq!(delta.modified_symbols[0].name, "alpha");
        assert_eq!(delta.modified_symbols[0].line, 6);
        assert_eq!(delta.modified_symbols[0].scopes, vec!["impl Foo {"]);
    }

    #[test]
    fn traces_one_and_two_hop_untouched_callers() {
        let mut cache = Cache { version: CACHE_VERSION, tokens: 1024, files: BTreeMap::new() };
        cache.files.insert(
            "src/core.rs".into(),
            FileTags { defs: vec![def("compute_price", 0)], ..Default::default() },
        );
        cache.files.insert(
            "src/service.rs".into(),
            FileTags {
                defs: vec![def("checkout", 0)],
                refs: vec!["compute_price".into()],
                ..Default::default()
            },
        );
        cache.files.insert(
            "src/api.rs".into(),
            FileTags {
                defs: vec![def("handle_order", 0)],
                refs: vec!["checkout".into()],
                ..Default::default()
            },
        );
        cache.files.insert(
            "src/unrelated.rs".into(),
            FileTags { defs: vec![def("ping", 0)], ..Default::default() },
        );

        let diff = "--- a/src/core.rs\n+++ b/src/core.rs\n@@ -1 +1 @@\n+pub fn compute_price() {}\n";
        let delta = compute_impact_from_inputs(&cache, diff, &[], None);
        assert_eq!(delta.untouched_callers.len(), 2);
        assert_eq!(delta.untouched_callers[0].file, "src/service.rs");
        assert_eq!(delta.untouched_callers[0].hop, 1);
        assert_eq!(delta.untouched_callers[0].via_symbols, vec!["compute_price"]);
        assert_eq!(delta.untouched_callers[1].file, "src/api.rs");
        assert_eq!(delta.untouched_callers[1].hop, 2);
        assert_eq!(delta.untouched_callers[1].via_symbols, vec!["checkout"]);
    }

    #[test]
    fn computes_cochange_gaps_with_confidence_threshold() {
        let mut cache = Cache { version: CACHE_VERSION, tokens: 1024, files: BTreeMap::new() };
        for f in ["src/a.rs", "src/b.rs", "src/c.rs"] {
            cache.files.insert(f.into(), FileTags { defs: vec![def("f", 0)], ..Default::default() });
        }
        let commits = vec![
            vec!["src/a.rs".into(), "src/b.rs".into()],
            vec!["src/a.rs".into(), "src/b.rs".into()],
            vec!["src/a.rs".into(), "src/c.rs".into()],
            vec!["src/a.rs".into()],
        ];
        let diff = "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n+pub fn f() {}\n";
        let delta = compute_impact_from_inputs(&cache, diff, &commits, None);
        // src/b.rs co-changed 2/4 = 0.5 (>= 0.4); src/c.rs co-changed 1/4 (< MIN_COCHANGE_COUNT).
        assert_eq!(delta.cochange_gaps.len(), 1);
        assert_eq!(delta.cochange_gaps[0].missing_file, "src/b.rs");
        assert_eq!(delta.cochange_gaps[0].cochange_count, 2);
        assert_eq!(delta.cochange_gaps[0].changed_file_commits, 4);
    }

    #[test]
    fn detects_test_gaps_and_respects_touched_or_inline_tests() {
        let mut cache = Cache { version: CACHE_VERSION, tokens: 1024, files: BTreeMap::new() };
        cache.files.insert(
            "src/billing.rs".into(),
            FileTags { defs: vec![def("charge", 0)], ..Default::default() },
        );
        cache.files.insert(
            "tests/billing_test.rs".into(),
            FileTags { refs: vec!["charge".into()], ..Default::default() },
        );

        let diff_without_test = "--- a/src/billing.rs\n+++ b/src/billing.rs\n@@ -1 +1 @@\n+pub fn charge() {}\n";
        let gap_delta = compute_impact_from_inputs(&cache, diff_without_test, &[], None);
        assert_eq!(gap_delta.test_gaps.len(), 1);
        assert_eq!(gap_delta.test_gaps[0].candidate_tests, vec!["tests/billing_test.rs"]);

        let diff_with_test = "\
--- a/src/billing.rs
+++ b/src/billing.rs
@@ -1 +1 @@
+pub fn charge() {}
--- a/tests/billing_test.rs
+++ b/tests/billing_test.rs
@@ -1 +1 @@
+fn test_charge() {}
";
        let ok_delta = compute_impact_from_inputs(&cache, diff_with_test, &[], None);
        assert!(ok_delta.test_gaps.is_empty());

        let diff_inline = "--- a/src/billing.rs\n+++ b/src/billing.rs\n@@ -1,2 +1,3 @@\n+pub fn charge() {}\n+#[test]\n+fn it_works() {}\n";
        let inline_delta = compute_impact_from_inputs(&cache, diff_inline, &[], None);
        assert!(inline_delta.test_gaps.is_empty());
    }

    #[test]
    fn end_to_end_compute_impact_delta_in_temp_git_repo() {
        let base = std::env::temp_dir().join(format!("relie-impact-e2e-{}", std::process::id()));
        let repo = base.join("repo");
        let map_dir = base.join("map");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::create_dir_all(repo.join("tests")).unwrap();

        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
        };

        git(&["init"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);

        std::fs::write(repo.join("src/engine.rs"), "pub fn run_engine() -> i32 {\n    1\n}\n").unwrap();
        std::fs::write(repo.join("src/partner.rs"), "pub fn sync_partner() {}\n").unwrap();
        std::fs::write(repo.join("src/caller.rs"), "use crate::engine::run_engine;\npub fn invoke() { run_engine(); }\n").unwrap();
        std::fs::write(repo.join("src/outer.rs"), "use crate::caller::invoke;\npub fn entry() { invoke(); }\n").unwrap();
        std::fs::write(repo.join("tests/engine_test.rs"), "fn test_it() { run_engine(); }\n").unwrap();

        git(&["add", "."]);
        git(&["commit", "-m", "init"]);

        // Build co-change history between src/engine.rs and src/partner.rs.
        for i in 0..2 {
            std::fs::write(repo.join("src/engine.rs"), format!("pub fn run_engine() -> i32 {{\n    {}\n}}\n", i + 2)).unwrap();
            std::fs::write(repo.join("src/partner.rs"), format!("pub fn sync_partner() {{ let _ = {i}; }}\n")).unwrap();
            git(&["add", "."]);
            git(&["commit", "-m", "cochange"]);
        }

        // Build codemap (creates tags.json).
        build(&repo, "e2e", &map_dir, 1024, false).unwrap();

        // Modify only src/engine.rs in working tree.
        std::fs::write(repo.join("src/engine.rs"), "pub fn run_engine() -> i32 {\n    42\n}\n").unwrap();

        let delta = compute_impact_delta(&repo, &map_dir, None).unwrap();
        assert_eq!(delta.changed_files, vec!["src/engine.rs"]);
        assert!(delta.modified_symbols.iter().any(|s| s.name == "run_engine"));
        assert!(delta.untouched_callers.iter().any(|c| c.file == "src/caller.rs" && c.hop == 1));
        assert!(delta.untouched_callers.iter().any(|c| c.file == "src/outer.rs" && c.hop == 2));
        assert!(delta.cochange_gaps.iter().any(|g| g.missing_file == "src/partner.rs"));
        assert!(delta.test_gaps.iter().any(|t| t.changed_file == "src/engine.rs"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn stale_cache_reextracts_changed_and_new_files_without_mutating_map_dir() {
        let base = std::env::temp_dir().join(format!("relie-impact-stale-{}", std::process::id()));
        let repo = base.join("repo");
        let map_dir = base.join("map");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(repo.join("src")).unwrap();

        let git = |args: &[&str]| {
            let out = Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
        };

        git(&["init", "-b", "main"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);

        // Initial file on main: alpha at line 1, beta at line 4.
        std::fs::write(
            repo.join("src/lib.rs"),
            "pub fn alpha() -> i32 {\n    1\n}\npub fn beta() -> i32 {\n    2\n}\n",
        )
        .unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);

        // Build shared map from main.
        build(&repo, "main-title", &map_dir, 1024, false).unwrap();
        let orig_map = std::fs::read_to_string(map_dir.join(MAP_FILE)).unwrap();
        let orig_tags = std::fs::read_to_string(map_dir.join(CACHE_FILE)).unwrap();

        // Branch shifts alpha down past old beta's line and adds a brand-new file.
        git(&["checkout", "-b", "feat"]);
        std::fs::write(
            repo.join("src/lib.rs"),
            "// pad1\n// pad2\n// pad3\n// pad4\n// pad5\npub fn alpha() -> i32 {\n    99\n}\npub fn beta() -> i32 {\n    2\n}\n",
        )
        .unwrap();
        std::fs::write(repo.join("src/added.rs"), "pub fn brand_new_fn() -> bool {\n    true\n}\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "feat"]);

        let delta = compute_impact_delta(&repo, &map_dir, Some("main..feat")).unwrap();
        let names: Vec<&str> = delta.modified_symbols.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"alpha"), "expected alpha at shifted line, got {names:?}");
        assert!(!names.contains(&"beta"), "beta was not modified, got {names:?}");
        assert!(names.contains(&"brand_new_fn"), "expected new-file symbol, got {names:?}");

        // Shared map_dir must remain completely untouched.
        assert_eq!(std::fs::read_to_string(map_dir.join(MAP_FILE)).unwrap(), orig_map);
        assert_eq!(std::fs::read_to_string(map_dir.join(CACHE_FILE)).unwrap(), orig_tags);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn missing_cache_builds_in_memory_without_writing_map_dir() {
        let base = std::env::temp_dir().join(format!("relie-impact-nocache-{}", std::process::id()));
        let repo = base.join("repo");
        let map_dir = base.join("map-does-not-exist");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(repo.join("src")).unwrap();

        let git = |args: &[&str]| {
            let out = Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
        };

        git(&["init", "-b", "main"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);

        std::fs::write(repo.join("src/core.rs"), "pub fn calc() -> i32 { 1 }\n").unwrap();
        std::fs::write(repo.join("src/use_core.rs"), "pub fn run() -> i32 { calc() }\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);

        std::fs::write(repo.join("src/core.rs"), "pub fn calc() -> i32 { 2 }\n").unwrap();

        let delta = compute_impact_delta(&repo, &map_dir, Some("HEAD")).unwrap();
        assert!(delta.modified_symbols.iter().any(|s| s.name == "calc"));
        assert!(delta.untouched_callers.iter().any(|c| c.file == "src/use_core.rs" && c.hop == 1));
        assert!(!map_dir.exists(), "compute_impact_delta must not create or write map_dir");

        let _ = std::fs::remove_dir_all(&base);
    }
}
