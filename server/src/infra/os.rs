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

/// Extensions blocked from being handed to `ShellExecuteW` on local paths.
const BLOCKED_EXTENSIONS: &[&str] = &["exe", "bat", "cmd", "ps1", "vbs", "msi", "lnk", "hta", "js"];

/// Returns `true` if `s` begins with a URI scheme (other than a single-letter Windows drive prefix like `C:`).
fn has_non_drive_scheme(s: &str) -> bool {
    let Some(colon) = s.find(':') else {
        return false;
    };
    let prefix = &s[..colon];
    if prefix.is_empty() || prefix.contains(['/', '\\']) {
        return false;
    }
    !(prefix.len() == 1 && prefix.as_bytes()[0].is_ascii_alphabetic())
}

fn validate_reveal_path(path: &Path) -> std::io::Result<()> {
    if path.to_string_lossy().contains(['\0', '\r', '\n']) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Path contains forbidden control characters",
        ));
    }
    Ok(())
}

fn validate_open_target(url: &str) -> std::io::Result<()> {
    if url.contains(['\0', '\r', '\n']) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "URL or path contains forbidden control characters",
        ));
    }
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "URL or path is empty",
        ));
    }
    if has_non_drive_scheme(trimmed) {
        if !crate::domain::shortcuts::openable(trimmed) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Disallowed URI scheme or characters",
            ));
        }
        return Ok(());
    }
    let clean = trimmed.trim_end_matches(|c: char| c == '.' || c.is_ascii_whitespace());
    if let Some(ext) = Path::new(clean).extension().and_then(|e| e.to_str()) {
        let base_ext = ext.split(':').next().unwrap_or(ext);
        if BLOCKED_EXTENSIONS.iter().any(|b| base_ext.eq_ignore_ascii_case(b)) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("Refusing to open blocked file extension: .{base_ext}"),
            ));
        }
    }
    Ok(())
}

/// Shows a folder in Explorer, or a file selected in its folder.
pub fn reveal(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;

    validate_reveal_path(path)?;
    let win_path = normalize_explorer_path(path);
    if win_path.contains(['\0', '\r', '\n']) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Path contains forbidden control characters",
        ));
    }
    let mut cmd = std::process::Command::new("explorer.exe");
    cmd.raw_arg(explorer_raw_arg(&win_path, path.is_dir()));
    cmd.spawn().map(drop)
}

/// Hands a link to its registered app (default browser, mail, music) via ShellExecuteW.
/// Uses the system's configured default browser instead of hardcoding explorer.exe (which often falls back to Edge).
pub fn open_url(url: &str) -> std::io::Result<()> {
    validate_open_target(url)?;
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

    #[test]
    fn rejects_control_characters_in_reveal_and_open_url() {
        for bad in [
            "C:\\docs\\a\0b.txt",
            "C:\\docs\\a\rb.txt",
            "C:\\docs\\a\nb.txt",
            "https://example.com/\0",
            "https://example.com/\r\n",
        ] {
            let err = reveal(Path::new(bad)).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "reveal({bad:?})");
            let err = open_url(bad).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "open_url({bad:?})");
        }
        assert_eq!(open_url("").unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(open_url("   ").unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn validates_non_drive_uri_schemes_via_openable() {
        for ok in [
            "https://example.com/path?a=1",
            "HTTP://example.com",
            "mailto:user@example.com",
            "music://music.apple.com/album/1",
            "musics://example.com",
            "itmss://example.com",
        ] {
            assert!(validate_open_target(ok).is_ok(), "expected ok for {ok}");
        }

        for bad in [
            "file:///C:/Windows/System32/calc.exe",
            "javascript:alert(1)",
            "vbscript:msgbox(1)",
            "ms-msdt:/id PCWDiagnostic",
            "search-ms:query=secret",
            "shell:AppsFolder",
            "ftp://example.com/file",
            "https://example.com/\"&calc",
        ] {
            let err = open_url(bad).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "expected InvalidInput for {bad}");
        }
    }

    #[test]
    fn blocks_executable_script_and_shortcut_extensions_on_local_paths() {
        let blocked_exts = ["exe", "bat", "cmd", "ps1", "vbs", "msi", "lnk", "hta", "js"];
        for ext in blocked_exts {
            let candidates = [
                format!(r"C:\Users\jorge\evil.{ext}"),
                format!(r"C:/Users/jorge/evil.{}", ext.to_ascii_uppercase()),
                format!(r"\\?\C:\Users\jorge\evil.{ext}"),
                format!(r"\\nas\share\evil.{ext}"),
                format!(r"relative\evil.{ext}"),
                format!(r"C:\Users\jorge\evil.{ext}."),
                format!(r"C:\Users\jorge\evil.{ext}:zone"),
            ];
            for path in candidates {
                let err = open_url(&path).unwrap_err();
                assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "expected block for {path}");
            }
        }

        for ok in [
            r"C:\Users\jorge\notes.pdf",
            r"\\?\C:\Users\jorge\readme.md",
            r"\\nas\share\report.docx",
            r"library/Relie/wiki/notes.txt",
        ] {
            assert!(validate_open_target(ok).is_ok(), "expected ok for {ok}");
        }
    }
}
