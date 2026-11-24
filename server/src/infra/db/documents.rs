//! The Library index: rebuilt from library/ on disk, with full-text search.
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::path::Path;

/// Where a PDF's extracted text lives: `<pdf dir>/.text/<stem>.txt` (tools/pdf_extractor.py writes it there), so it
/// moves and trashes with the PDF instead of piling up in a shared folder.
pub fn text_of(pdf: &Path) -> std::path::PathBuf {
    let stem = pdf.file_stem().unwrap_or_default().to_string_lossy().to_string();
    pdf.parent().unwrap_or(Path::new("")).join(TEXT_DIR).join(format!("{stem}.txt"))
}
pub const TEXT_DIR: &str = ".text";

/// Maximum text file size read into the FTS5 index (2 MiB) so huge stray JSON/CSV/log files never spike RAM.
const MAX_INDEX_TEXT_BYTES: u64 = 2 * 1024 * 1024;

/// What `rescan_library` reads, hashed cheaply: path, size and mtime of every library/ file (hidden ones,
/// symlinks/junctions, ignored build/dependency dirs like `node_modules`, and nested git worktrees skipped,
/// except the `.text/` folders holding PDFs' extracted text). Equal hashes mean a rescan would rebuild the
/// same index. Paths catch moves and renames, which keep a file's own mtime.
pub fn library_fingerprint(ws: &Path) -> u64 {
    use crate::domain::paths::{is_git_worktree, is_ignored_dir};
    use std::hash::{Hash, Hasher};
    fn walk(dir: &Path, h: &mut impl Hasher, recurse: bool) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            // Never follow symlinks or Windows directory junctions (e.g. node_modules junctions).
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') && name != TEXT_DIR {
                continue;
            }
            if ft.is_dir() {
                if name != TEXT_DIR && (is_ignored_dir(&name) || is_git_worktree(&e.path())) {
                    continue;
                }
                if recurse {
                    walk(&e.path(), h, true);
                }
                continue;
            }
            let Ok(m) = e.metadata() else { continue };
            e.path().hash(h);
            m.len().hash(h);
            m.modified().ok().hash(h);
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    walk(&ws.join("library"), &mut h, true);
    walk(&ws.join("downloads").join(TEXT_DIR), &mut h, false);
    h.finish()
}

/// Rebuild the documents index from library/ on disk (the files are the source of truth). Every file is listed,
/// except a .md next to a same-named PDF: that's the PDF's summary. Search text: a PDF's `.text/<stem>.txt`
/// (text_of) plus its summary; a .md/.txt/.csv note's own content.
/// ponytail: full rebuild each call, O(library size); diff by mtime if it gets slow.
pub fn rescan_library(c: &mut Connection, ws: &Path) -> rusqlite::Result<usize> {
    let lib = ws.join("library");
    let mut pdfs = Vec::new();
    collect_docs(&lib, &mut pdfs);

    let tx = c.transaction()?;
    tx.execute("DELETE FROM documents", [])?;
    tx.execute("DELETE FROM documents_fts", [])?;
    for p in &pdfs {
        let rel = p.strip_prefix(&lib).unwrap_or(p).to_string_lossy().replace('\\', "/");
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
        let category = rel.rsplit_once('/').map(|(dir, _)| dir.to_string()).unwrap_or_default();
        let meta = std::fs::metadata(p).ok();
        let size = meta.as_ref().map(|m| m.len() as i64).unwrap_or(0);
        let modified = meta
            .and_then(|m| m.modified().ok())
            .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339())
            .unwrap_or_default();
        let (body, summary) = if is_pdf(p) {
            // The summary the agent files next to the PDF: library/<category>/<stem>.md
            let txt = std::fs::read_to_string(adopt_text(ws, p)).unwrap_or_default();
            (txt, std::fs::read_to_string(p.with_extension("md")).ok())
        } else if is_text(p) && (size as u64) <= MAX_INDEX_TEXT_BYTES {
            (std::fs::read_to_string(p).unwrap_or_default(), None)
        } else {
            (String::new(), None)
        };
        let pages = parse_pages(&body);

        tx.execute(
            "INSERT INTO documents (path, name, category, size, modified, pages, summary) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![rel, name, category, size, modified, pages, summary],
        )?;
        tx.execute(
            "INSERT INTO documents_fts (path, name, category, body) VALUES (?1, ?2, ?3, ?4)",
            params![rel, name, category, format!("{}\n{body}", summary.as_deref().unwrap_or(""))],
        )?;
    }
    tx.commit()?;
    Ok(pdfs.len())
}

/// A PDF's text file. Extracted while the PDF was still in downloads/ and then filed into the library, its text
/// was left behind in downloads/.text/: it's moved next to the PDF the first time the PDF is indexed.
fn adopt_text(ws: &Path, pdf: &Path) -> std::path::PathBuf {
    let txt = text_of(pdf);
    if !txt.exists() {
        let stray = ws.join("downloads").join(TEXT_DIR).join(txt.file_name().unwrap_or_default());
        if stray.exists() && txt.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) {
            let _ = std::fs::rename(&stray, &txt);
        }
    }
    txt
}

pub fn has_ext(p: &Path, exts: &[&str]) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

pub fn is_pdf(p: &Path) -> bool {
    has_ext(p, &["pdf"])
}

/// Files whose own content is searchable text.
pub fn is_text(p: &Path) -> bool {
    has_ext(p, &["md", "txt", "csv", "json", "typ"])
}

/// Every file under `dir` (hidden ones, symlinks/junctions, ignored build/dependency dirs, and git worktrees
/// skipped), minus PDF summaries (<stem>.md next to <stem>.pdf).
pub fn collect_docs(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    use crate::domain::paths::{is_git_worktree, is_ignored_dir};
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let p = e.path();
        if ft.is_dir() {
            if is_ignored_dir(&name) || is_git_worktree(&p) {
                continue;
            }
            collect_docs(&p, out);
        } else if ft.is_file() && !(has_ext(&p, &["md"]) && (p.with_extension("pdf").exists() || p.with_extension("PDF").exists())) {
            out.push(p);
        }
    }
}

/// The extractor writes "--- PAGE 1 of N ---" headers.
pub fn parse_pages(body: &str) -> Option<i64> {
    let line = body.lines().find(|l| l.starts_with("--- PAGE "))?;
    line.split(" of ").nth(1)?.trim_end_matches(" ---").trim().parse().ok()
}

pub fn list_documents(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare("SELECT path, name, category, size, modified, pages, summary FROM documents ORDER BY category, name")?;
    let rows = st.query_map([], |r| {
        Ok(json!({
            "path": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "category": r.get::<_, String>(2)?,
            "size": r.get::<_, i64>(3)?, "modified": r.get::<_, String>(4)?, "pages": r.get::<_, Option<i64>>(5)?,
            "summary": r.get::<_, Option<String>>(6)?,
        }))
    })?;
    rows.collect()
}

/// Full-text search over name, category and extracted text. Each word is quoted so user input can't break FTS syntax.
pub fn search(c: &Connection, q: &str) -> rusqlite::Result<Vec<Value>> {
    let query = q
        .split_whitespace()
        .map(|t| format!("\"{}\"", t.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" ");
    if query.is_empty() {
        return Ok(vec![]);
    }
    let mut st = c.prepare(
        "SELECT path, name, category, snippet(documents_fts, 3, '[', ']', '…', 12)
         FROM documents_fts WHERE documents_fts MATCH ?1 ORDER BY rank LIMIT 50",
    )?;
    let rows = st.query_map([query], |r| {
        Ok(json!({
            "path": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?,
            "category": r.get::<_, String>(2)?, "snippet": r.get::<_, String>(3)?,
        }))
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn library_fingerprint_changes_only_with_the_library() {
        let ws = std::env::temp_dir().join(format!("relie-fp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("library/A")).unwrap();
        std::fs::create_dir_all(ws.join("library/B")).unwrap();
        std::fs::write(ws.join("library/A/note.md"), "hi").unwrap();
        let fp = || super::library_fingerprint(&ws);
        let a = fp();
        assert_eq!(a, fp(), "nothing changed");
        std::fs::write(ws.join("library/.hidden"), "x").unwrap();
        assert_eq!(a, fp(), "hidden files aren't indexed");
        std::fs::rename(ws.join("library/A/note.md"), ws.join("library/B/note.md")).unwrap();
        let b = fp();
        assert_ne!(a, b, "a move");
        std::fs::write(ws.join("library/B/note.md"), "hello").unwrap();
        let c = fp();
        assert_ne!(b, c, "an edit");
        std::fs::create_dir_all(ws.join("library/B/.text")).unwrap();
        std::fs::write(ws.join("library/B/.text/doc.txt"), "pdf text").unwrap();
        assert_ne!(c, fp(), "a PDF's extracted text");
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn library_scanners_skip_ignored_dirs_and_worktrees() {
        let ws = std::env::temp_dir().join(format!("relie-skip-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("library/Proj/node_modules/pkg")).unwrap();
        std::fs::create_dir_all(ws.join("library/Proj/target/debug")).unwrap();
        std::fs::create_dir_all(ws.join("library/Proj/dist")).unwrap();
        std::fs::create_dir_all(ws.join("library/wt-checkout/src")).unwrap();
        std::fs::write(ws.join("library/Proj/notes.md"), "real note").unwrap();
        std::fs::write(ws.join("library/Proj/node_modules/pkg/README.md"), "dep readme").unwrap();
        std::fs::write(ws.join("library/Proj/node_modules/pkg/package.json"), "{}").unwrap();
        std::fs::write(ws.join("library/Proj/target/debug/out.txt"), "build").unwrap();
        std::fs::write(ws.join("library/Proj/dist/bundle.json"), "{}").unwrap();
        std::fs::write(ws.join("library/wt-checkout/.git"), "gitdir: /some/repo/.git/worktrees/wt\n").unwrap();
        std::fs::write(ws.join("library/wt-checkout/src/app.md"), "worktree file").unwrap();

        let mut docs = Vec::new();
        super::collect_docs(&ws.join("library"), &mut docs);
        let names: Vec<String> = docs.iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(names, vec!["notes.md"]);

        // Fingerprint must ignore changes inside node_modules or a git worktree
        let fp1 = super::library_fingerprint(&ws);
        std::fs::write(ws.join("library/Proj/node_modules/pkg/extra.md"), "noise").unwrap();
        std::fs::write(ws.join("library/wt-checkout/src/extra.md"), "noise").unwrap();
        assert_eq!(fp1, super::library_fingerprint(&ws));

        let _ = std::fs::remove_dir_all(&ws);
    }
}
