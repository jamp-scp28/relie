//! The Library, linked folders, and serving their files to the UI's viewer.
//! What reaches the browser can't run code on Relie's page:
//! - text-like files (including .html/.svg) go out as text/plain, and everything except PDFs carries
//!   `Content-Security-Policy: sandbox` (no scripts, opaque origin);
//! - `?as=html` turns Word/ODT/PowerPoint/EPUB into a readable page with pandoc (scripts still sandboxed).
use super::{done, Answer};
use crate::app::{e500, files, library, links, AppState, Error};
use crate::infra::pandoc::{self, PANDOC_HTML};
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use std::path::PathBuf;

pub async fn documents(State(s): State<AppState>) -> Answer {
    library::documents(&s).map(Json)
}

#[derive(Deserialize)]
pub struct SearchQ {
    q: Option<String>,
}

pub async fn search(State(s): State<AppState>, Query(q): Query<SearchQ>) -> Answer {
    library::search(&s, q.q.as_deref().unwrap_or("")).map(Json)
}

pub async fn stats(State(s): State<AppState>) -> Answer {
    library::stats(&s).map(Json)
}

pub async fn gaps(State(s): State<AppState>) -> Answer {
    Ok(Json(library::gaps(&s)))
}

#[derive(Deserialize)]
pub struct MoveReq {
    from: String,
    to: String,
}

/// POST /library/move {from, to}: both relative to library/.
pub async fn move_doc(State(s): State<AppState>, Json(r): Json<MoveReq>) -> Answer {
    library::move_doc(&s, &r.from, &r.to).map(Json)
}

#[derive(Deserialize)]
pub struct PathReq {
    path: String,
}

/// POST /library/trash {path}
pub async fn trash_doc(State(s): State<AppState>, Json(r): Json<PathReq>) -> Answer {
    library::trash_doc(&s, &r.path).map(Json)
}

#[derive(Deserialize)]
pub struct UploadQ {
    #[serde(default)]
    dir: String,
    name: String,
}

/// POST /library/upload?dir=guides/rust&name=guide.pdf with the file as the raw body.
pub async fn upload(State(s): State<AppState>, Query(q): Query<UploadQ>, body: Bytes) -> Answer {
    library::upload(&s, &q.dir, &q.name, &body).map(Json)
}

/// POST /attachments?name=…: an image pasted into a prompt (raw body) → {path} in the workspace.
pub async fn attach(State(s): State<AppState>, Query(q): Query<UploadQ>, body: Bytes) -> Answer {
    library::attach(&s, &q.name, &body).map(Json)
}

/// POST /library/folder {path}
pub async fn new_folder(State(s): State<AppState>, Json(r): Json<PathReq>) -> Answer {
    library::new_folder(&s, &r.path).map(Json)
}

/// POST /library/reveal {path}: show it in Explorer ("" = the library).
pub async fn reveal(State(s): State<AppState>, Json(r): Json<PathReq>) -> Answer {
    library::reveal(&s, &r.path).map(Json)
}

pub async fn links(State(s): State<AppState>) -> Answer {
    links::list(&s).map(Json)
}

#[derive(Deserialize)]
pub struct NewLink {
    name: String,
    path: String,
}

pub async fn add_link(State(s): State<AppState>, Json(r): Json<NewLink>) -> Answer {
    links::add(&s, &r.name, &r.path).map(Json)
}

#[derive(Deserialize)]
pub struct ParentReq {
    path: String,
}

/// POST /links/each {path}: every subfolder of path becomes its own link.
pub async fn add_each_link(State(s): State<AppState>, Json(r): Json<ParentReq>) -> Answer {
    links::add_each(&s, &r.path).map(Json)
}

pub async fn delete_link(State(s): State<AppState>, Path(name): Path<String>) -> StatusCode {
    done(links::delete(&s, &name))
}

#[derive(Deserialize, Default)]
pub struct MapReq {
    #[serde(default)]
    force: bool,
    tokens: Option<usize>,
}

/// GET /links/{name}/map: the code map's text (404 if the repo was never mapped).
pub async fn link_map(State(s): State<AppState>, Path(name): Path<String>) -> Answer {
    links::read_map(&s, &name).map(Json)
}

/// POST /links/{name}/map {force?, tokens?}: builds or refreshes the code map in workspace/maps/<name>/.
pub async fn build_link_map(State(s): State<AppState>, Path(name): Path<String>, body: Option<Json<MapReq>>) -> Answer {
    let r = body.map(|Json(r)| r).unwrap_or_default();
    links::build_map(&s, &name, r.force, r.tokens).await.map(Json)
}

pub async fn link_files(State(s): State<AppState>, Path(name): Path<String>) -> Answer {
    links::files(&s, &name).map(Json)
}

pub async fn move_link_file(State(s): State<AppState>, Path(name): Path<String>, Json(r): Json<MoveReq>) -> Answer {
    links::move_file(&s, &name, &r.from, &r.to).map(Json)
}

pub async fn trash_link_file(State(s): State<AppState>, Path(name): Path<String>, Json(r): Json<PathReq>) -> Answer {
    links::trash_file(&s, &name, &r.path).map(Json)
}

// ---------- the viewer ----------

#[derive(Deserialize)]
pub struct FileQ {
    path: String,
    #[serde(rename = "as")]
    as_: Option<String>,
}

const TEXT: &[&str] = &[
    "md", "markdown", "txt", "csv", "tsv", "json", "typ", "log", "yml", "yaml", "toml", "xml", "html", "htm", "svg", "rs", "py", "js",
    "jsx", "ts", "tsx", "ps1", "sh", "bash", "zsh", "bib", "tex", "ini", "css", "scss", "sass", "less", "sql", "c", "cpp", "cc",
    "cxx", "h", "hpp", "cs", "go", "java", "kt", "kts", "swift", "rb", "php", "lua", "r", "dart", "vue", "svelte", "astro", "bat", "cmd",
];

fn media_type(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        e if TEXT.contains(&e) => "text/plain; charset=utf-8",
        _ => return None,
    })
}

/// Strip characters that could inject headers or break `Content-Disposition` parameters.
fn sanitize_disposition_filename(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !matches!(c, '\r' | '\n' | '\0' | '"' | ';' | '/' | '\\')).collect();
    if clean.is_empty() { "download".into() } else { clean }
}

async fn serve(file: PathBuf, as_html: bool) -> Result<Response, Error> {
    if !file.is_file() {
        return Err(Error::NotFound("File not found".into()));
    }
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let name = sanitize_disposition_filename(&file.file_name().unwrap_or_default().to_string_lossy());
    let sandbox = (header::CONTENT_SECURITY_POLICY, "sandbox");
    let nosniff = (header::X_CONTENT_TYPE_OPTIONS, "nosniff");

    if as_html && PANDOC_HTML.contains(&ext.as_str()) {
        let html = pandoc::to_html(&file).await?;
        return Ok(([(header::CONTENT_TYPE, "text/html; charset=utf-8"), sandbox, nosniff], html).into_response());
    }

    // ponytail: whole file in memory; stream it if multi-GB videos ever land in the library
    let bytes = tokio::fs::read(&file).await.map_err(e500)?;
    let disposition = format!("inline; filename=\"{name}\"");
    Ok(match media_type(&ext) {
        // Chrome's PDF viewer doesn't load under a sandbox CSP
        Some(t) if ext == "pdf" => ([(header::CONTENT_TYPE, t), nosniff], [(header::CONTENT_DISPOSITION, disposition)], bytes).into_response(),
        Some(t) => ([(header::CONTENT_TYPE, t), sandbox, nosniff], [(header::CONTENT_DISPOSITION, disposition)], bytes).into_response(),
        None => {
            let attach = format!("attachment; filename=\"{name}\"");
            ([(header::CONTENT_TYPE, "application/octet-stream"), sandbox, nosniff], [(header::CONTENT_DISPOSITION, attach)], bytes).into_response()
        }
    })
}

/// GET /library/file?path=guides/rust/guide.pdf[&as=html]
pub async fn library_file(State(s): State<AppState>, Query(q): Query<FileQ>) -> Result<Response, Error> {
    serve(files::library_path(&s, &q.path)?, q.as_.as_deref() == Some("html")).await
}

/// GET /file?path=output/report.md (or an absolute path)[&as=html]: a file an agent's reply points at, in the
/// workspace or a linked folder. Only kinds the viewer shows: nothing else in the workspace (like relie.db) leaves this way.
pub async fn any_file(State(s): State<AppState>, Query(q): Query<FileQ>) -> Result<Response, Error> {
    let file = files::viewable_path(&s, &q.path)?;
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if media_type(&ext).is_none() && !PANDOC_HTML.contains(&ext.as_str()) {
        return Err(Error::Bad("No preview for this kind of file".into()));
    }
    serve(file, q.as_.as_deref() == Some("html")).await
}

/// GET /links/{name}/file?path=docs/notes/task.md[&as=html]
pub async fn link_file(State(s): State<AppState>, Path(name): Path<String>, Query(q): Query<FileQ>) -> Result<Response, Error> {
    serve(files::link_path(&s, &name, &q.path)?, q.as_.as_deref() == Some("html")).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_content_is_never_served_as_html() {
        assert_eq!(media_type("html"), Some("text/plain; charset=utf-8"));
        assert_eq!(media_type("svg"), Some("text/plain; charset=utf-8"));
        assert_eq!(media_type("pdf"), Some("application/pdf"));
        assert_eq!(media_type("exe"), None);
        assert_eq!(media_type("env"), None);
    }

    #[test]
    fn sanitize_disposition_filename_strips_unsafe_chars_and_defaults_empty() {
        assert_eq!(sanitize_disposition_filename("report.pdf"), "report.pdf");
        assert_eq!(sanitize_disposition_filename("bad\r\n\0\";/\\name.txt"), "badname.txt");
        assert_eq!(sanitize_disposition_filename(""), "download");
        assert_eq!(sanitize_disposition_filename("\r\n\0\";/\\"), "download");
    }
}
