//! Windows shell: opening things for the user (never running what a request names).
use std::path::Path;

/// CREATE_NO_WINDOW: console programs Relie runs (agents, git, pandoc...) get no console window. The desktop app has
/// no console of its own, so without this each one would pop up a window; their children share the hidden one.
pub const NO_WINDOW: u32 = 0x0800_0000;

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
