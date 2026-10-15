//! Windows shell: opening things for the user (never running what a request names).
use std::path::Path;

/// Shows a folder in Explorer, or a file selected in its folder.
pub fn reveal(path: &Path) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new("explorer.exe");
    if path.is_dir() {
        cmd.arg(path);
    } else {
        cmd.arg(format!("/select,{}", path.display()));
    }
    cmd.spawn().map(drop)
}

/// Hands a link to its registered app (browser, mail, music) without a shell.
pub fn open_url(url: &str) -> std::io::Result<()> {
    std::process::Command::new("explorer.exe").arg(url).spawn().map(drop)
}
