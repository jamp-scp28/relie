//! Document conversion on this PC with pandoc. Typst goes through Typst's own HTML export first, so templates,
//! citations and bibliographies are computed by Typst (pandoc's typst reader can't run real templates).
use crate::app::{e500, Error, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tokio::process::Command;

pub const TARGETS: &[&str] = &["docx", "odt", "md", "html"];
pub const PANDOC_INPUTS: &[&str] = &["md", "markdown", "html", "htm", "docx", "odt", "tex", "rst", "org", "epub"];

pub fn pandoc_bin() -> String {
    std::env::var("RELIE_PANDOC").unwrap_or_else(|_| {
        let p = Path::new(&std::env::var("LOCALAPPDATA").unwrap_or_default()).join(r"Pandoc\pandoc.exe");
        if p.is_file() { p.display().to_string() } else { "pandoc".into() } // winget's per-user install, else PATH
    })
}

/// Runs a converter; its stderr becomes the error message.
pub async fn run(bin: &str, args: &[&std::ffi::OsStr], cwd: &Path) -> Result<String> {
    let out = Command::new(bin).args(args).creation_flags(crate::infra::os::NO_WINDOW).current_dir(cwd).kill_on_drop(true).output().await
        .map_err(|e| Error::Internal(format!("couldn't run {bin}: {e}")))?;
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    if out.status.success() { Ok(err) } else { Err(Error::Unprocessable(err.trim().to_string())) }
}

/// Converts `src` to `to` (docx, odt, md or html), saved next to it. Your own file of that name is only replaced
/// with `overwrite`.
pub async fn convert(src: &Path, to: &str, overwrite: bool) -> Result<Value> {
    let to = to.trim_start_matches('.').to_ascii_lowercase();
    if !TARGETS.contains(&to.as_str()) {
        return Err(Error::Bad(format!("Can convert to {} only", TARGETS.join(", "))));
    }
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let out = src.with_extension(&to);
    if out == src {
        return Err(Error::Bad("The file is already in that format".into()));
    }
    // Your own files beside it (a hand-made .docx) are never replaced unless asked.
    if out.exists() && !overwrite {
        return Err(Error::Conflict(format!("{} already exists; ask again with overwrite to replace it", out.display())));
    }
    let dir = src.parent().unwrap().to_path_buf();
    let mut notes: Vec<String> = Vec::new();

    let input: PathBuf = if ext == "typ" {
        // Typst lays out pages, Word reflows text: headers, margins and page breaks don't carry over.
        let html = std::env::temp_dir().join(format!("relie-convert-{}.html", chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()));
        let warn = run("typst", &["compile".as_ref(), "--features".as_ref(), "html".as_ref(), "--format".as_ref(), "html".as_ref(), src.as_os_str(), html.as_os_str()], &dir).await?;
        if warn.contains("warning") {
            notes.push("Page layout (header/footer, margins, page breaks) isn't kept; text, headings, tables, images and references are.".into());
        }
        html
    } else if PANDOC_INPUTS.contains(&ext.as_str()) {
        src.to_path_buf()
    } else {
        return Err(Error::Bad(format!("Can't convert .{ext} files (Typst, Markdown, HTML, DOCX, ODT, LaTeX...)")));
    };

    let mut args: Vec<std::ffi::OsString> = vec![input.clone().into(), "-o".into(), out.clone().into(), "--resource-path".into(), dir.clone().into()];
    if ext == "typ" {
        args.push("--shift-heading-level-by=-1".into()); // Typst's HTML uses <h2> for level-1 headings
    }
    if to == "md" || to == "html" {
        args.push("--standalone".into());
    }
    let res = run(&pandoc_bin(), &args.iter().map(|a| a.as_os_str()).collect::<Vec<_>>(), &dir).await;
    if input != src {
        let _ = std::fs::remove_file(&input);
    }
    res?;
    let bytes = std::fs::metadata(&out).map_err(e500)?.len();
    Ok(json!({ "ok": true, "output": out.display().to_string(), "bytes": bytes, "notes": notes }))
}

/// Office-style documents pandoc can turn into HTML.
pub const PANDOC_HTML: &[&str] = &["docx", "odt", "pptx", "epub", "rtf"];

/// Word/ODT/PowerPoint/EPUB → one self-contained HTML page (for the file viewer).
pub async fn to_html(file: &Path) -> Result<Vec<u8>> {
    let name = file.file_name().unwrap_or_default().to_string_lossy().replace('"', "");
    let out = Command::new(pandoc_bin())
        .creation_flags(crate::infra::os::NO_WINDOW)
        .arg(file)
        .args(["-t", "html", "--standalone", "--embed-resources", "--metadata", &format!("title={name}")])
        .current_dir(file.parent().unwrap())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| Error::Internal(format!("couldn't run pandoc: {e}")))?;
    if !out.status.success() {
        return Err(Error::Unprocessable(String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    Ok(out.stdout)
}
