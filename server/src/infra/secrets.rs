//! The API's launch token: random per start, written with the port to workspace/secrets/api.json for the UI's proxy
//! and for tools run by hand. Agents and their tools get a separate, narrower agent token as RELIE_TOKEN (guard.rs).
use std::ffi::c_void;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Authorization::{
    SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W, NO_MULTIPLE_TRUSTEE, SET_ACCESS, SE_FILE_OBJECT,
    TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE,
    PROTECTED_DACL_SECURITY_INFORMATION, PSID, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct HandleGuard(HANDLE);
impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: `self.0` is an owned Win32 handle opened by `OpenProcessToken`.
            unsafe { CloseHandle(self.0) };
        }
    }
}

struct LocalAllocGuard(*mut c_void);
impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by Windows (e.g. `SetEntriesInAclW` / `GetNamedSecurityInfoW`).
            unsafe { LocalFree(self.0) };
        }
    }
}

fn current_user_token_buf() -> std::io::Result<Vec<usize>> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `GetCurrentProcess()` returns a pseudo-handle; `OpenProcessToken` writes an owned token handle.
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let _token_guard = HandleGuard(token);

    let mut len: u32 = 0;
    // SAFETY: Query required byte size for `TokenUser`.
    unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len) };
    if len == 0 {
        return Err(std::io::Error::last_os_error());
    }

    let word_size = std::mem::size_of::<usize>();
    let mut buf = vec![0usize; (len as usize).div_ceil(word_size)];
    // SAFETY: `buf` is pointer-aligned and has at least `len` bytes.
    let ok = unsafe {
        GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), (buf.len() * word_size) as u32, &mut len)
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(buf)
}

/// Restricts `path` to the current Windows user with full control and disables DACL inheritance.
fn restrict_file_to_current_user(path: &Path) -> std::io::Result<()> {
    let token_buf = current_user_token_buf()?;
    // SAFETY: `current_user_token_buf` populated `token_buf` with a valid `TOKEN_USER` struct.
    let user_sid: PSID = unsafe { (*token_buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };

    let ea = EXPLICIT_ACCESS_W {
        grfAccessPermissions: FILE_ALL_ACCESS,
        grfAccessMode: SET_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_USER,
            ptstrName: user_sid.cast(),
        },
    };

    let mut new_dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `ea` is valid for 1 entry; passing null `OldAcl` builds a DACL containing only this ACE.
    let err = unsafe { SetEntriesInAclW(1, &ea, std::ptr::null(), &mut new_dacl) };
    if err != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(err as i32));
    }
    let _dacl_guard = LocalAllocGuard(new_dacl.cast());

    let mut wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: `wide_path` is null-terminated and `new_dacl` is a valid ACL; `PROTECTED_DACL_SECURITY_INFORMATION`
    // disables inheritance from parent directories so only `new_dacl` applies.
    let err = unsafe {
        SetNamedSecurityInfoW(
            wide_path.as_mut_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            new_dacl,
            std::ptr::null_mut(),
        )
    };
    if err != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(err as i32));
    }
    Ok(())
}

/// 24 random bytes, hex: a launch token (master or agent).
pub fn random_token() -> String {
    let mut b = [0u8; 24];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).expect("system RNG");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn write_api_access(ws: &Path, port: u16) -> std::io::Result<String> {
    let token = std::env::var("RELIE_TOKEN").ok().filter(|t| t.len() >= 16).unwrap_or_else(random_token);
    let dir = ws.join("secrets");
    std::fs::create_dir_all(&dir)?;

    let payload = serde_json::json!({ "port": port, "token": token }).to_string();
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!("api.json.{}.{seq}.tmp", std::process::id()));
    let final_path = dir.join("api.json");

    let write_result = (|| -> std::io::Result<()> {
        {
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp_path)?;
            file.write_all(payload.as_bytes())?;
            file.sync_all()?;
        }
        // Apply restrictive NTFS ACLs before renaming so `api.json` is never exposed with inherited ACLs.
        restrict_file_to_current_user(&tmp_path)?;
        std::fs::rename(&tmp_path, &final_path)?;
        Ok(())
    })();

    if let Err(e) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use windows_sys::Win32::Security::Authorization::GetNamedSecurityInfoW;
    use windows_sys::Win32::Security::{
        AclSizeInformation, EqualSid, GetAce, GetAclInformation, GetSecurityDescriptorControl, ACCESS_ALLOWED_ACE,
        ACL_SIZE_INFORMATION, INHERITED_ACE, PSECURITY_DESCRIPTOR, SECURITY_DESCRIPTOR_CONTROL, SE_DACL_PROTECTED,
    };

    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;

    fn temp_workspace(name: &str) -> PathBuf {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("relie-secrets-test-{name}-{}-{seq}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp workspace");
        dir
    }

    fn assert_current_user_only_protected_dacl(path: &Path) {
        let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let err = unsafe {
            GetNamedSecurityInfoW(
                wide_path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut dacl,
                std::ptr::null_mut(),
                &mut sd,
            )
        };
        assert_eq!(err, ERROR_SUCCESS, "GetNamedSecurityInfoW failed: {err}");
        let _sd_guard = LocalAllocGuard(sd);
        assert!(!dacl.is_null(), "DACL must not be null");

        let mut control: SECURITY_DESCRIPTOR_CONTROL = 0;
        let mut revision: u32 = 0;
        let ok = unsafe { GetSecurityDescriptorControl(sd, &mut control, &mut revision) };
        assert_ne!(ok, 0, "GetSecurityDescriptorControl failed");
        assert_ne!(control & SE_DACL_PROTECTED, 0, "DACL inheritance must be disabled (SE_DACL_PROTECTED)");

        let mut size_info = ACL_SIZE_INFORMATION { AceCount: 0, AclBytesInUse: 0, AclBytesFree: 0 };
        let ok = unsafe {
            GetAclInformation(
                dacl,
                (&mut size_info as *mut ACL_SIZE_INFORMATION).cast(),
                std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
        };
        assert_ne!(ok, 0, "GetAclInformation failed");
        assert_eq!(size_info.AceCount, 1, "expected exactly 1 ACE in DACL, got {}", size_info.AceCount);

        let mut ace_ptr: *mut c_void = std::ptr::null_mut();
        let ok = unsafe { GetAce(dacl, 0, &mut ace_ptr) };
        assert_ne!(ok, 0, "GetAce failed");

        let ace = unsafe { &*ace_ptr.cast::<ACCESS_ALLOWED_ACE>() };
        assert_eq!(ace.Header.AceType, ACCESS_ALLOWED_ACE_TYPE, "expected ACCESS_ALLOWED_ACE");
        assert_eq!(ace.Header.AceFlags as u32 & INHERITED_ACE, 0, "ACE must not be inherited");
        assert_eq!(ace.Mask, FILE_ALL_ACCESS, "expected FILE_ALL_ACCESS for current user");

        let token_buf = current_user_token_buf().expect("current_user_token_buf");
        let expected_sid: PSID = unsafe { (*token_buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let ace_sid: PSID = (&ace.SidStart as *const u32).cast_mut().cast();
        let same_sid = unsafe { EqualSid(ace_sid, expected_sid) };
        assert_ne!(same_sid, 0, "ACE SID must match current user SID");
    }

    #[test]
    fn write_api_access_writes_json_atomically_with_restricted_acl() {
        let ws = temp_workspace("basic");
        let token = write_api_access(&ws, 43123).expect("write_api_access");
        assert!(token.len() >= 16);

        let secrets_dir = ws.join("secrets");
        let api_json = secrets_dir.join("api.json");
        let raw = std::fs::read_to_string(&api_json).expect("read api.json");
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("parse api.json");
        assert_eq!(parsed["port"], 43123);
        assert_eq!(parsed["token"], token);

        let entries: Vec<String> = std::fs::read_dir(&secrets_dir)
            .expect("read_dir secrets")
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["api.json".to_string()], "no temp files should remain");

        assert_current_user_only_protected_dacl(&api_json);
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn write_api_access_overwrites_existing_file_and_preserves_acl() {
        let ws = temp_workspace("overwrite");
        let _ = write_api_access(&ws, 40001).expect("first write");
        let token2 = write_api_access(&ws, 40002).expect("second write");

        let secrets_dir = ws.join("secrets");
        let api_json = secrets_dir.join("api.json");
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&api_json).expect("read api.json")).expect("parse");
        assert_eq!(parsed["port"], 40002);
        assert_eq!(parsed["token"], token2);

        let entries: Vec<String> = std::fs::read_dir(&secrets_dir)
            .expect("read_dir secrets")
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["api.json".to_string()]);

        assert_current_user_only_protected_dacl(&api_json);
        let _ = std::fs::remove_dir_all(&ws);
    }
}
