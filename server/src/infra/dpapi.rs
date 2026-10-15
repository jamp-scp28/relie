//! Windows DPAPI: encrypts for the current Windows user; only that user on this PC can decrypt.
use std::io::{Error, Result};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB};

pub fn run(data: &[u8], protect: bool) -> Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    use std::ptr::{null, null_mut};
    // SAFETY: input points at `data` for the call; on success Windows allocates `out`, which we copy and free.
    let ok = unsafe {
        if protect {
            CryptProtectData(&input, null(), null(), null(), null(), 0, &mut out)
        } else {
            CryptUnprotectData(&input, null_mut(), null(), null(), null(), 0, &mut out)
        }
    };
    if ok == 0 {
        return Err(Error::last_os_error());
    }
    let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
    unsafe { LocalFree(out.pbData as _) };
    Ok(bytes)
}

pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
    run(data, true)
}

pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    run(data, false)
}
