//! Windows shell: opening things for the user (never running what a request names).
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

/// CREATE_NO_WINDOW: console programs Relie runs (agents, git, pandoc...) get no console window. The desktop app has
/// no console of its own, so without this each one would pop up a window; their children share the hidden one.
pub const NO_WINDOW: u32 = 0x0800_0000;

/// Normalizes a path into a clean Win32 path string (`\` separators, no `\\?\` verbatim prefix)
/// that `explorer.exe` accepts without silently falling back to Quick Access / This PC.
fn normalize_explorer_path(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = resolved.to_string_lossy();
    let stripped = if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.into_owned()
    };
    stripped.replace('/', r"\")
}

/// Builds the exact raw command-line argument string for `explorer.exe`.
/// `explorer.exe` rejects forward slashes, verbatim `\\?\` prefixes, and whole-arg quoting around
/// `/select,...` (which `Command::arg` inserts whenever the path contains spaces).
fn explorer_raw_arg(win_path: &str, is_dir: bool) -> String {
    let escaped = win_path.replace('"', "");
    if is_dir {
        format!("\"{escaped}\"")
    } else {
        format!("/select,\"{escaped}\"")
    }
}

/// Shows a folder in Explorer, or a file selected in its folder.
pub fn reveal(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;

    let win_path = normalize_explorer_path(path);
    let mut cmd = std::process::Command::new("explorer.exe");
    cmd.raw_arg(explorer_raw_arg(&win_path, path.is_dir()));
    cmd.spawn().map(drop)
}

/// Hands a link to its registered app (default browser, mail, music) via ShellExecuteW.
/// Uses the system's configured default browser instead of hardcoding explorer.exe (which often falls back to Edge).
pub fn open_url(url: &str) -> std::io::Result<()> {
    let wide_url: Vec<u16> = OsStr::new(url).encode_wide().chain(std::iter::once(0)).collect();
    let wide_op: Vec<u16> = OsStr::new("open").encode_wide().chain(std::iter::once(0)).collect();
    let res = unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            std::ptr::null_mut(),
            wide_op.as_ptr(),
            wide_url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1, // SW_SHOWNORMAL
        )
    };
    if (res as isize) > 32 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_mixed_slashes_and_verbatim_prefixes() {
        assert_eq!(
            normalize_explorer_path(Path::new(r"C:\ws\library/Relie/wiki/notes.md")),
            r"C:\ws\library\Relie\wiki\notes.md"
        );
        assert_eq!(
            normalize_explorer_path(Path::new(r"\\?\C:\ws\library\Italian A1")),
            r"C:\ws\library\Italian A1"
        );
        assert_eq!(
            normalize_explorer_path(Path::new(r"\\?\UNC\nas\share\docs/a.pdf")),
            r"\\nas\share\docs\a.pdf"
        );
    }

    #[test]
    fn formats_explorer_raw_arg_with_quotes_after_select_comma() {
        assert_eq!(
            explorer_raw_arg(r"C:\ws\library\Learn\Italian A1", true),
            r#""C:\ws\library\Learn\Italian A1""#
        );
        assert_eq!(
            explorer_raw_arg(r"C:\ws\library\Learn\Italian A1\unit 1, notes.pdf", false),
            r#"/select,"C:\ws\library\Learn\Italian A1\unit 1, notes.pdf""#
        );
    }
}
