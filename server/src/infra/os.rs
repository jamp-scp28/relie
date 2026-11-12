//! Windows shell: opening things for the user (never running what a request names).
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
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
