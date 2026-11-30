//! Code map of a linked repo (CODEMAP.md): the definitions the rest of the repo uses most, with line numbers, cut to
//! a token budget. Agents read it before working in the repo instead of grepping around to find their way.
//!
//! Ported from Aider's repo map (aider/repomap.py, Apache-2.0): tree-sitter tag queries (queries/*.scm, from Aider,
//! see queries/NOTICE.md) find each file's definitions and references, PageRank over the "file uses a symbol defined
//! in file" graph ranks the definitions, and the map keeps the top ones that fit the budget. What differs: line
//! numbers on every line, the enclosing impl/class line above methods, a per-file cache keyed by mtime + size (a
//! rebuild only parses the files that changed), and it runs in-process: no Python, nothing to install.
//!
//! Everything lives in workspace/maps/<link>/ (CODEMAP.md + tags.json); nothing is ever written inside the repo.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use parking_lot::Mutex;
use std::time::{Instant, UNIX_EPOCH};
use tree_sitter::{Language, Node, Parser, Query, QueryCursor, StreamingIterator};

pub mod impact;
#[allow(unused_imports)]
pub use impact::{compute_impact_delta, CochangeGap, ModifiedSymbol, RawImpactDelta, TestGap, UntouchedCaller};

pub const MAP_FILE: &str = "CODEMAP.md";
pub const DEFAULT_TOKENS: usize = 4096;
pub(super) const CACHE_FILE: &str = "tags.json";
/// Bump when extraction changes, so old caches are parsed again instead of trusted.
const CACHE_VERSION: u32 = 1;
const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_FILES: usize = 8000;
const MAX_LINE: usize = 100;

/// workspace/maps/<link>/
pub fn map_dir(ws: &Path, link: &str) -> PathBuf {
    ws.join("maps").join(link)
}

/// The map of @link, if it was ever built (the "Map" button opts a repo in; from then on it's kept fresh).
pub fn map_path(ws: &Path, link: &str) -> Option<PathBuf> {
    Some(map_dir(ws, link).join(MAP_FILE)).filter(|p| p.is_file())
}

/// The budget the map in `dir` was last built with (the button or the tool can set another), so refreshes keep it.
pub fn last_tokens(dir: &Path) -> usize {
    #[derive(Deserialize)]
    struct Head {
        tokens: usize,
    }
    std::fs::read_to_string(dir.join(CACHE_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<Head>(&t).ok())
        .map_or(DEFAULT_TOKENS, |h| h.tokens)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Lang {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    CSharp,
    Go,
    Java,
}

impl Lang {
    pub(super) fn of(path: &str) -> Option<Lang> {
        let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
        if name.ends_with(".min.js") {
            return None;
        }
        Some(match name.rsplit_once('.')?.1 {
            "rs" => Lang::Rust,
            "py" | "pyi" => Lang::Python,
            "js" | "jsx" | "mjs" | "cjs" => Lang::JavaScript,
            "ts" | "mts" | "cts" => Lang::TypeScript,
            "tsx" => Lang::Tsx,
            "cs" => Lang::CSharp,
            "go" => Lang::Go,
            "java" => Lang::Java,
            _ => return None,
        })
    }

    fn language(self) -> Language {
        match self {
            Lang::Rust => tree_sitter_rust::LANGUAGE.into(),
            Lang::Python => tree_sitter_python::LANGUAGE.into(),
            Lang::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Lang::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Lang::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
            Lang::Go => tree_sitter_go::LANGUAGE.into(),
            Lang::Java => tree_sitter_java::LANGUAGE.into(),
        }
    }

    fn query_src(self) -> String {
        const JS: &str = include_str!("queries/javascript.scm");
        match self {
            Lang::Rust => include_str!("queries/rust.scm").into(),
            Lang::Python => include_str!("queries/python.scm").into(),
            Lang::JavaScript => JS.into(),
            // TypeScript's grammar extends JavaScript's; its own tags file has no call references.
            Lang::TypeScript | Lang::Tsx => format!("{}\n{JS}", include_str!("queries/typescript.scm")),
            Lang::CSharp => include_str!("queries/csharp.scm").into(),
            Lang::Go => include_str!("queries/go.scm").into(),
            Lang::Java => include_str!("queries/java.scm").into(),
        }
    }
}

/// A pattern naming a node this grammar version doesn't have fails the whole query, so on error keep only the
/// top-level patterns that compile on their own: one stale pattern costs that pattern, not the language.
fn compile(lang: &Language, src: &str) -> Option<Query> {
    if let Ok(q) = Query::new(lang, src) {
        return Some(q);
    }
    let kept: Vec<&str> = top_level_forms(src).into_iter().filter(|f| Query::new(lang, f).is_ok()).collect();
    Query::new(lang, &kept.join("\n")).ok().filter(|q| q.pattern_count() > 0)
}

/// Splits a query into its top-level patterns: each runs from an opening ( or [ at depth 0 to the next one, so
/// trailing captures (`@definition.x`) and quantifiers stay with their pattern. Skips strings and ; comments.
fn top_level_forms(src: &str) -> Vec<&str> {
    let b = src.as_bytes();
    let (mut forms, mut depth, mut start, mut i) = (Vec::new(), 0usize, None::<usize>, 0);
    while i < b.len() {
        match b[i] {
            b';' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'(' | b'[' => {
                if depth == 0 {
                    if let Some(s) = start.replace(i) {
                        forms.push(&src[s..i]);
                    }
                }
                depth += 1;
            }
            b')' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    if let Some(s) = start {
        forms.push(&src[s..]);
    }
    forms
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub(super) struct FileTags {
    pub(super) mtime: u64,
    pub(super) size: u64,
    pub(super) defs: Vec<Def>,
    pub(super) refs: Vec<String>,
    /// Text of every line the map can show for this file (definitions and their enclosing scopes), by 0-based row.
    pub(super) lines: BTreeMap<u32, String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Def {
    pub(super) name: String,
    pub(super) line: u32,
    /// Rows of the enclosing impl / class / trait / module lines, outermost first.
    pub(super) scopes: Vec<u32>,
}

#[derive(Serialize, Deserialize, Default)]
pub(super) struct Cache {
    pub(super) version: u32,
    pub(super) tokens: usize,
    pub(super) files: BTreeMap<String, FileTags>,
}

/// Is this ancestor worth showing above a nested definition (`impl Foo {`, `class Bar:`)? Bodies and lists start at
/// the brace, not the header, so they're out.
fn is_scope(kind: &str) -> bool {
    const HEADS: [&str; 9] = ["impl", "class", "trait", "interface", "mod_item", "namespace", "struct", "enum", "module"];
    const NOT: [&str; 5] = ["_body", "_list", "_expression", "_identifier", "_type"];
    HEADS.iter().any(|h| kind.contains(h)) && !NOT.iter().any(|n| kind.ends_with(n))
}

/// A definition inside a function body (a closure or helper local to a React component, a nested def) can't be
/// reached from elsewhere, so it's left out of the map. `name` is the captured name; its parent is the definition
/// itself, so the search starts above that.
fn is_local(name: Node) -> bool {
    let mut cur = name.parent().and_then(|d| d.parent());
    while let Some(p) = cur {
        let k = p.kind();
        if k.contains("function") || k.contains("method") || k.contains("lambda") || k == "closure_expression" || k == "func_literal"
            || k == "constructor_declaration"
        {
            return true;
        }
        cur = p.parent();
    }
    false
}

fn scopes_of(node: Node) -> Vec<u32> {
    let row = node.start_position().row;
    let mut out = Vec::new();
    let mut cur = node.parent();
    while let Some(p) = cur {
        if p.parent().is_none() {
            break; // the file itself
        }
        if p.start_position().row < row && is_scope(p.kind()) {
            out.push(p.start_position().row as u32);
        }
        cur = p.parent();
    }
    out.reverse();
    out.dedup();
    out
}

/// One source line as the map shows it: tabs as 4 spaces, no trailing space, at most MAX_LINE chars.
fn show_line(line: &str) -> String {
    let line = line.replace('\t', "    ");
    let line = line.trim_end();
    match line.char_indices().nth(MAX_LINE) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line.to_string(),
    }
}

fn extract(parser: &mut Parser, query: &Query, src: &str) -> FileTags {
    let mut tags = FileTags::default();
    let Some(tree) = parser.parse(src, None) else { return tags };
    let names = query.capture_names();
    let mut seen = HashSet::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), src.as_bytes());
    while let Some(m) = matches.next() {
        for c in m.captures() {
            let tag = names[c.index as usize];
            let Ok(text) = c.node.utf8_text(src.as_bytes()) else { continue };
            if text.is_empty() || text.len() > 80 || text.contains('\n') {
                continue;
            }
            if tag.starts_with("name.definition.") {
                if is_local(c.node) {
                    continue;
                }
                let line = c.node.start_position().row as u32;
                if seen.insert((text.to_string(), line)) {
                    tags.defs.push(Def { name: text.to_string(), line, scopes: scopes_of(c.node) });
                }
            } else if tag.starts_with("name.reference.") {
                tags.refs.push(text.to_string());
            }
        }
    }
    let wanted: BTreeSet<u32> = tags.defs.iter().flat_map(|d| d.scopes.iter().copied().chain([d.line])).collect();
    for (row, line) in src.lines().enumerate() {
        if wanted.contains(&(row as u32)) {
            tags.lines.insert(row as u32, show_line(line));
        }
    }
    tags
}

/// Source files of the repo, relative with forward slashes: git's view (tracked + untracked, minus .gitignore'd);
/// outside git, a walk that skips hidden folders and the usual build/dependency output.
fn list_files(repo: &Path) -> Vec<String> {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(repo).args(["ls-files", "-co", "--exclude-standard", "-z"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::infra::os::NO_WINDOW);
    }
    let mut files: Vec<String> = match cmd.output() {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .split('\0')
            .filter(|f| !f.is_empty())
            .map(|f| f.to_string())
            .collect(),
        _ => walk(repo),
    };
    files.retain(|f| Lang::of(f).is_some() && !f.split('/').any(crate::domain::paths::is_ignored_dir));
    files.sort();
    files.dedup();
    files.truncate(MAX_FILES);
    files
}

fn walk(repo: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(repo.join(&rel)) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(t) = e.file_type() else { continue };
            if name.starts_with('.') || t.is_symlink() {
                continue;
            }
            let path = rel.join(&name);
            if t.is_dir() && !crate::domain::paths::is_ignored_dir(&name) {
                stack.push(path);
            } else if t.is_file() {
                out.push(path.to_string_lossy().replace('\\', "/"));
                if out.len() >= MAX_FILES * 4 {
                    return out;
                }
            }
        }
    }
    out
}

fn stat(path: &Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
    Some((mtime, m.len()))
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Built {
    pub path: String,
    /// Source files mapped.
    pub files: usize,
    /// Files parsed this time (the rest came from the cache).
    pub parsed: usize,
    pub symbols: usize,
    /// Approximate size of the map (chars / 4).
    pub tokens: usize,
    /// false: nothing changed since the last build, the map was left as it was.
    pub changed: bool,
    pub ms: u128,
}

/// One build at a time: two agents starting on the same repo would otherwise both write the same files.
static BUILDING: Mutex<()> = Mutex::new(());

/// Builds (or refreshes) the map of `repo` into `out_dir`. Without `force` a repo whose source files all have the
/// same mtime and size as last time is left alone (a stat per file: milliseconds). Otherwise only the changed files
/// are parsed again.
pub fn build(repo: &Path, title: &str, out_dir: &Path, tokens: usize, force: bool) -> Result<Built, String> {
    let _one = BUILDING.lock();
    let started = Instant::now();
    if !repo.is_dir() {
        return Err(format!("{} isn't a folder", repo.display()));
    }
    let tokens = tokens.clamp(256, 64_000);
    let map_file = out_dir.join(MAP_FILE);
    let cache_file = out_dir.join(CACHE_FILE);
    let mut cache: Cache = std::fs::read_to_string(&cache_file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(|c: &Cache| c.version == CACHE_VERSION)
        .unwrap_or_default();

    let files = list_files(repo);
    let stats: Vec<Option<(u64, u64)>> = files.iter().map(|f| stat(&repo.join(f))).collect();
    let stale: Vec<usize> = (0..files.len())
        .filter(|&i| match (stats[i], cache.files.get(&files[i])) {
            (Some((m, s)), Some(t)) => force || t.mtime != m || t.size != s,
            (Some(_), None) => true,
            (None, _) => false,
        })
        .collect();
    let live: Vec<&String> = files.iter().zip(&stats).filter(|(_, s)| s.is_some()).map(|(f, _)| f).collect();
    let same_set = cache.files.len() == live.len() && live.iter().all(|f| cache.files.contains_key(*f));
    if !force && stale.is_empty() && same_set && cache.tokens == tokens && map_file.is_file() {
        let text = std::fs::read_to_string(&map_file).unwrap_or_default();
        return Ok(Built {
            path: map_file.display().to_string(),
            files: cache.files.len(),
            parsed: 0,
            symbols: cache.files.values().map(|t| t.defs.len()).sum(),
            tokens: text.len() / 4,
            changed: false,
            ms: started.elapsed().as_millis(),
        });
    }

    // Parse the stale files, a thread per core; each thread has its own parser and compiled queries.
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
    let chunk = stale.len().div_ceil(threads).max(1);
    let parsed: Vec<(String, FileTags)> = std::thread::scope(|sc| {
        let handles: Vec<_> = stale
            .chunks(chunk)
            .map(|idx| {
                let (files, stats) = (&files, &stats);
                sc.spawn(move || {
                    let mut parser = Parser::new();
                    let mut queries: HashMap<Lang, Option<Query>> = HashMap::new();
                    let mut out = Vec::new();
                    for &i in idx {
                        let (rel, (mtime, size)) = (&files[i], stats[i].unwrap_or_default());
                        let mut tags = FileTags { mtime, size, ..Default::default() };
                        let lang = Lang::of(rel).expect("listed files have a language");
                        let query = queries.entry(lang).or_insert_with(|| compile(&lang.language(), &lang.query_src()));
                        if let Some(query) = query {
                            if size <= MAX_FILE_BYTES && parser.set_language(&lang.language()).is_ok() {
                                if let Ok(bytes) = std::fs::read(repo.join(rel)) {
                                    let src = String::from_utf8_lossy(&bytes);
                                    tags = FileTags { mtime, size, ..extract(&mut parser, query, &src) };
                                }
                            }
                        }
                        out.push((rel.clone(), tags));
                    }
                    out
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    let n_parsed = parsed.len();
    let keep: HashSet<&String> = live.into_iter().collect();
    cache.files.retain(|f, _| keep.contains(f));
    cache.files.extend(parsed);
    cache.version = CACHE_VERSION;
    cache.tokens = tokens;

    let ranked = rank(&cache.files);
    let body = fit(&ranked, &cache.files, tokens);
    let langs: BTreeSet<&str> = cache.files.keys().filter_map(|f| Lang::of(f)).map(lang_name).collect();
    let text = format!(
        "# Code map: {title}\n\
         Built by Relie {} from {} source files ({}). The definitions the rest of the repo uses most, ranked like \
         Aider's repo map (PageRank over who-uses-what), cut to ~{tokens} tokens. `N│` is the line number at build \
         time: open the file and read the real code before editing. Rebuilt automatically before each agent starts \
         when files changed.\n\n```text\n{body}```\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M"),
        cache.files.len(),
        langs.into_iter().collect::<Vec<_>>().join(", "),
    );
    std::fs::create_dir_all(out_dir).map_err(|e| format!("Can't create {}: {e}", out_dir.display()))?;
    std::fs::write(&map_file, &text).map_err(|e| format!("Can't write {}: {e}", map_file.display()))?;
    let json = serde_json::to_string(&cache).map_err(|e| e.to_string())?;
    std::fs::write(&cache_file, json).map_err(|e| format!("Can't write {}: {e}", cache_file.display()))?;
    Ok(Built {
        path: map_file.display().to_string(),
        files: cache.files.len(),
        parsed: n_parsed,
        symbols: cache.files.values().map(|t| t.defs.len()).sum(),
        tokens: text.len() / 4,
        changed: true,
        ms: started.elapsed().as_millis(),
    })
}

/// Extracts `FileTags` in memory for the given repo-relative `files` without touching any on-disk cache.
pub(super) fn extract_files_in_memory(repo: &Path, files: &[String]) -> Vec<(String, FileTags)> {
    let work: Vec<(&str, Lang, (u64, u64))> = files
        .iter()
        .filter_map(|rel| {
            let lang = Lang::of(rel)?;
            let st = stat(&repo.join(rel))?;
            Some((rel.as_str(), lang, st))
        })
        .collect();
    if work.is_empty() {
        return Vec::new();
    }
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(8)
        .min(work.len());
    let chunk = work.len().div_ceil(threads).max(1);
    std::thread::scope(|sc| {
        let handles: Vec<_> = work
            .chunks(chunk)
            .map(|slice| {
                sc.spawn(move || {
                    let mut parser = Parser::new();
                    let mut queries: HashMap<Lang, Option<Query>> = HashMap::new();
                    let mut out = Vec::with_capacity(slice.len());
                    for &(rel, lang, (mtime, size)) in slice {
                        let mut tags = FileTags { mtime, size, ..Default::default() };
                        let query = queries
                            .entry(lang)
                            .or_insert_with(|| compile(&lang.language(), &lang.query_src()));
                        if let Some(query) = query {
                            if size <= MAX_FILE_BYTES && parser.set_language(&lang.language()).is_ok() {
                                if let Ok(bytes) = std::fs::read(repo.join(rel)) {
                                    let src = String::from_utf8_lossy(&bytes);
                                    tags = FileTags { mtime, size, ..extract(&mut parser, query, &src) };
                                }
                            }
                        }
                        out.push((rel.to_string(), tags));
                    }
                    out
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    })
}

/// Builds a full `Cache` for `repo` completely in memory without writing `CODEMAP.md` or `tags.json`.
pub(super) fn build_cache_in_memory(repo: &Path) -> Cache {
    let files = list_files(repo);
    let parsed = extract_files_in_memory(repo, &files);
    Cache {
        version: CACHE_VERSION,
        tokens: DEFAULT_TOKENS,
        files: parsed.into_iter().collect(),
    }
}

fn lang_name(l: Lang) -> &'static str {
    match l {
        Lang::Rust => "Rust",
        Lang::Python => "Python",
        Lang::JavaScript => "JavaScript",
        Lang::TypeScript | Lang::Tsx => "TypeScript",
        Lang::CSharp => "C#",
        Lang::Go => "Go",
        Lang::Java => "Java",
    }
}

/// What the map can show, best first: a definition (file, index into its defs) or a file name alone.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Entry<'a> {
    Def(&'a str, usize),
    File(&'a str),
}

/// Aider's get_ranked_tags: an edge from each file that references a symbol to each file that defines it, weighted
/// (long snake/camel names x10, _private x0.1, names defined in >5 files x0.1, sqrt of the reference count);
/// PageRank over files; each file's rank is then shared out along its edges to the (file, symbol) they point to.
fn rank(files: &BTreeMap<String, FileTags>) -> Vec<Entry<'_>> {
    let names: Vec<&str> = files.keys().map(|k| k.as_str()).collect();
    let index: HashMap<&str, usize> = names.iter().enumerate().map(|(i, n)| (*n, i)).collect();
    let mut defines: HashMap<&str, BTreeSet<usize>> = HashMap::new();
    let mut references: HashMap<&str, HashMap<usize, usize>> = HashMap::new();
    for (f, t) in files {
        let i = index[f.as_str()];
        for d in &t.defs {
            defines.entry(d.name.as_str()).or_default().insert(i);
        }
        for r in &t.refs {
            *references.entry(r.as_str()).or_default().entry(i).or_default() += 1;
        }
    }

    let mut edges: Vec<(usize, usize, f64, &str)> = Vec::new();
    for (&ident, definers) in &defines {
        let Some(refs) = references.get(ident) else {
            // A small self-edge so a definition nobody references still ranks a little.
            edges.extend(definers.iter().map(|&d| (d, d, 0.1, ident)));
            continue;
        };
        let alpha = ident.chars().any(|c| c.is_alphabetic());
        let snake = ident.contains('_') && alpha;
        let kebab = ident.contains('-') && alpha;
        let camel = ident.chars().any(|c| c.is_uppercase()) && ident.chars().any(|c| c.is_lowercase());
        let mut mul = 1.0;
        if (snake || kebab || camel) && ident.chars().count() >= 8 {
            mul *= 10.0;
        }
        if ident.starts_with('_') {
            mul *= 0.1;
        }
        if definers.len() > 5 {
            mul *= 0.1;
        }
        for (&referencer, &n) in refs {
            for &definer in definers {
                edges.push((referencer, definer, mul * (n as f64).sqrt(), ident));
            }
        }
    }

    let ranks = pagerank(names.len(), &edges);
    let mut out_weight = vec![0.0; names.len()];
    for &(s, _, w, _) in &edges {
        out_weight[s] += w;
    }
    let mut by_def: HashMap<(usize, &str), f64> = HashMap::new();
    for &(s, d, w, ident) in &edges {
        *by_def.entry((d, ident)).or_default() += ranks[s] * w / out_weight[s];
    }
    let mut ranked_defs: Vec<((usize, &str), f64)> = by_def.into_iter().collect();
    ranked_defs.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut out = Vec::new();
    let mut shown: HashSet<usize> = HashSet::new();
    for ((f, ident), _) in ranked_defs {
        let t = &files[names[f]];
        for (k, d) in t.defs.iter().enumerate() {
            if d.name == ident {
                out.push(Entry::Def(names[f], k));
                shown.insert(f);
            }
        }
    }
    let mut by_rank: Vec<usize> = (0..names.len()).collect();
    by_rank.sort_by(|&a, &b| ranks[b].total_cmp(&ranks[a]).then(a.cmp(&b)));
    out.extend(by_rank.into_iter().filter(|f| !shown.contains(f)).map(|f| Entry::File(names[f])));
    out
}

/// Weighted PageRank (damping 0.85, uniform teleport; a file with no out-edges spreads its rank evenly), as
/// networkx.pagerank does it.
fn pagerank(n: usize, edges: &[(usize, usize, f64, &str)]) -> Vec<f64> {
    if n == 0 {
        return Vec::new();
    }
    let mut out_weight = vec![0.0; n];
    for &(s, _, w, _) in edges {
        out_weight[s] += w;
    }
    let mut r = vec![1.0 / n as f64; n];
    for _ in 0..100 {
        let dangling: f64 = (0..n).filter(|&i| out_weight[i] == 0.0).map(|i| r[i]).sum();
        let mut next = vec![(1.0 - 0.85) / n as f64 + 0.85 * dangling / n as f64; n];
        for &(s, d, w, _) in edges {
            next[d] += 0.85 * r[s] * w / out_weight[s];
        }
        let err: f64 = next.iter().zip(&r).map(|(a, b)| (a - b).abs()).sum();
        r = next;
        if err < n as f64 * 1e-6 {
            break;
        }
    }
    r
}

/// The map text for these entries: files in path order, each with its definition lines (and the
/// impl/class lines they sit in) numbered; files whose definitions didn't make it appear as a bare path.
fn render(entries: &[Entry], files: &BTreeMap<String, FileTags>) -> String {
    let mut by_file: BTreeMap<&str, BTreeSet<u32>> = BTreeMap::new();
    for e in entries {
        match *e {
            Entry::Def(f, k) => {
                let d = &files[f].defs[k];
                by_file.entry(f).or_default().extend(d.scopes.iter().copied().chain([d.line]));
            }
            Entry::File(f) => {
                by_file.entry(f).or_default();
            }
        }
    }
    let mut out = String::new();
    for (f, rows) in by_file {
        if rows.is_empty() {
            out += &format!("{f}\n");
            continue;
        }
        out += &format!("{f}:\n");
        // No "⋮" between non-adjacent lines (Aider has them): the line numbers already show the gaps, and they'd
        // take about half the budget.
        let lines = &files[f].lines;
        for row in rows {
            out += &format!("{:>5}│{}\n", row + 1, lines.get(&row).map(String::as_str).unwrap_or(""));
        }
        out += "\n";
    }
    out
}

/// Aider's budget search: binary search on how many ranked entries to show, keeping the largest map under the budget
/// (or within 15% of it). Tokens are estimated as chars / 4.
fn fit(ranked: &[Entry], files: &BTreeMap<String, FileTags>, tokens: usize) -> String {
    let count = |s: &str| s.chars().count() / 4;
    let (mut lo, mut hi) = (0usize, ranked.len());
    let mut mid = (tokens / 25).min(ranked.len());
    let (mut best, mut best_tokens) = (String::new(), 0usize);
    while lo <= hi {
        let text = render(&ranked[..mid], files);
        let n = count(&text);
        let err = n.abs_diff(tokens) as f64 / tokens as f64;
        if (n <= tokens && n > best_tokens) || err < 0.15 {
            best_tokens = n;
            best = text;
            if err < 0.15 {
                break;
            }
        }
        if n < tokens {
            lo = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
        mid = (lo + hi) / 2;
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_top_level_patterns() {
        let src = "; c (x)\n(a (b) @n) @d\n[\n (c) (d)\n] @e\n(f \"(\" @g)";
        let forms = top_level_forms(src);
        assert_eq!(forms.len(), 3);
        assert!(forms[0].starts_with("(a") && forms[0].contains("@d"));
        assert!(forms[2].contains("\"(\""));
    }

    #[test]
    fn every_query_compiles() {
        for l in [Lang::Rust, Lang::Python, Lang::JavaScript, Lang::TypeScript, Lang::Tsx, Lang::CSharp, Lang::Go, Lang::Java] {
            let q = compile(&l.language(), &l.query_src()).unwrap_or_else(|| panic!("{l:?} query"));
            assert!(q.pattern_count() > 2, "{l:?}");
        }
    }

    #[test]
    fn rust_defs_refs_and_scopes() {
        let src = "struct Foo;\nimpl Foo {\n    pub fn bar_baz(&self) {}\n}\nfn main() { Foo.bar_baz(); helper(); }\n";
        let mut p = Parser::new();
        p.set_language(&Lang::Rust.language()).unwrap();
        let q = compile(&Lang::Rust.language(), &Lang::Rust.query_src()).unwrap();
        let t = extract(&mut p, &q, src);
        let bar = t.defs.iter().find(|d| d.name == "bar_baz").expect("method found");
        assert_eq!((bar.line, bar.scopes.clone()), (2, vec![1]));
        assert!(t.refs.iter().any(|r| r == "bar_baz") && t.refs.iter().any(|r| r == "helper"));
        assert_eq!(t.lines[&1], "impl Foo {");
    }

    #[test]
    fn component_locals_stay_out() {
        let src = "export function Bar() {\n  const act = async () => {};\n  return act;\n}\nclass K { run() {} }\n";
        let mut p = Parser::new();
        p.set_language(&Lang::Tsx.language()).unwrap();
        let q = compile(&Lang::Tsx.language(), &Lang::Tsx.query_src()).unwrap();
        let names: Vec<String> = extract(&mut p, &q, src).defs.into_iter().map(|d| d.name).collect();
        assert!(names.contains(&"Bar".into()) && names.contains(&"run".into()), "{names:?}");
        assert!(!names.contains(&"act".into()), "{names:?}");
    }

    #[test]
    fn used_definitions_rank_first() {
        let def = |name: &str, line| Def { name: name.into(), line, scopes: vec![] };
        let mut files = BTreeMap::new();
        // Like a real file, a.rs uses code from elsewhere too (alone, its 0.1 self-edge would keep all its rank).
        let a = FileTags { defs: vec![def("lonely_helper", 0)], refs: vec!["shared_thing".into()], ..Default::default() };
        files.insert("a.rs".to_string(), a);
        files.insert("b.rs".to_string(), FileTags { defs: vec![def("shared_thing", 0)], ..Default::default() });
        for c in ["c.rs", "d.rs"] {
            files.insert(c.to_string(), FileTags { refs: vec!["shared_thing".into()], ..Default::default() });
        }
        let ranked = rank(&files);
        assert_eq!(ranked[0], Entry::Def("b.rs", 0));
    }

    #[test]
    fn rebuild_skips_unchanged_and_reparses_edits() {
        let repo = std::env::temp_dir().join(format!("relie-codemap-{}", std::process::id()));
        let out = repo.join("..").join(format!("relie-codemap-out-{}", std::process::id()));
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("lib.rs"), "pub fn alpha_one() {}\npub fn beta_two() { alpha_one(); }\n").unwrap();
        let first = build(&repo, "t", &out, 1024, false).unwrap();
        assert!(first.changed && first.parsed == 1 && first.symbols == 2);
        let again = build(&repo, "t", &out, 1024, false).unwrap();
        assert!(!again.changed && again.parsed == 0);
        let forced = build(&repo, "t", &out, 1024, true).unwrap();
        assert!(forced.changed && forced.parsed == 1);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(repo.join("lib.rs"), "pub fn alpha_one() {}\n").unwrap();
        let edited = build(&repo, "t", &out, 1024, false).unwrap();
        assert!(edited.changed && edited.parsed == 1 && edited.symbols == 1);
        let map = std::fs::read_to_string(out.join(MAP_FILE)).unwrap();
        assert!(map.contains("lib.rs:") && map.contains("    1│pub fn alpha_one() {}"));
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&out);
    }
}
