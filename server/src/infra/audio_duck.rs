//! Windows Core Audio session ducker.
//!
//! Lowers non-Relie render audio sessions while Relie is speaking or recording,
//! and restores their snapshotted volumes when done (or after a safety timeout).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const DEFAULT_DUCK_FACTOR: f32 = 0.10;
const SAFETY_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Default)]
struct DuckState {
    active_count: usize,
    saved_volumes: HashMap<String, f32>,
    deadline: Option<Instant>,
}

static STATE: LazyLock<Mutex<DuckState>> = LazyLock::new(|| Mutex::new(DuckState::default()));

/// Sets audio ducking on or off. Runs Core Audio COM calls on a blocking thread
/// so the async runtime is never stalled.
pub async fn set_ducked(active: bool, factor: Option<f32>) -> Result<(), String> {
    let factor = factor.unwrap_or(DEFAULT_DUCK_FACTOR).clamp(0.05, 1.0);
    tokio::task::spawn_blocking(move || set_ducked_sync(active, factor))
        .await
        .map_err(|e| format!("audio_duck task join error: {e}"))?
}

fn set_ducked_sync(active: bool, factor: f32) -> Result<(), String> {
    let mut state = STATE.lock().map_err(|_| "audio_duck mutex poisoned".to_string())?;
    if active {
        state.active_count += 1;
        state.deadline = Some(Instant::now() + SAFETY_TIMEOUT);
        if state.active_count == 1 {
            #[cfg(windows)]
            {
                let saved = win::duck_sessions(factor)?;
                state.saved_volumes = saved;
            }
            spawn_safety_watchdog();
        }
    } else {
        state.active_count = state.active_count.saturating_sub(1);
        if state.active_count == 0 && !state.saved_volumes.is_empty() {
            state.deadline = None;
            let to_restore = std::mem::take(&mut state.saved_volumes);
            drop(state);
            #[cfg(windows)]
            win::restore_sessions(&to_restore)?;
        }
    }
    Ok(())
}

fn spawn_safety_watchdog() {
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(5));
        let to_restore = {
            let Ok(mut state) = STATE.lock() else {
                return;
            };
            if state.active_count == 0 {
                return;
            }
            if let Some(deadline) = state.deadline {
                if Instant::now() >= deadline {
                    state.active_count = 0;
                    state.deadline = None;
                    Some(std::mem::take(&mut state.saved_volumes))
                } else {
                    None
                }
            } else {
                return;
            }
        };
        if let Some(volumes) = to_restore {
            #[cfg(windows)]
            let _ = win::restore_sessions(&volumes);
            return;
        }
    });
}

#[cfg(windows)]
mod win {
    use std::collections::HashMap;
    use windows::core::Interface;
    use windows::Win32::Foundation::{CloseHandle, MAX_PATH};
    use windows::Win32::Media::Audio::{
        eMultimedia, eRender, IAudioSessionControl2, IAudioSessionEnumerator,
        IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    struct ComGuard(bool);
    impl ComGuard {
        fn init() -> Self {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            Self(hr.is_ok())
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn with_session_enumerator<F, R>(f: F) -> Result<R, String>
    where
        F: FnOnce(&IAudioSessionEnumerator) -> Result<R, String>,
    {
        let _com = ComGuard::init();
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("MMDeviceEnumerator: {e}"))?;
            let device = enumerator
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .map_err(|e| format!("GetDefaultAudioEndpoint: {e}"))?;
            let manager: IAudioSessionManager2 = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| format!("Activate IAudioSessionManager2: {e}"))?;
            let sessions = manager
                .GetSessionEnumerator()
                .map_err(|e| format!("GetSessionEnumerator: {e}"))?;
            f(&sessions)
        }
    }

    fn is_relie_process(pid: u32, current_pid: u32) -> bool {
        if pid == 0 || pid == current_pid {
            return true;
        }
        unsafe {
            let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return false;
            };
            let mut buf = [0u16; MAX_PATH as usize];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                windows::core::PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok();
            let _ = CloseHandle(handle);
            if !ok {
                return false;
            }
            let path = String::from_utf16_lossy(&buf[..len as usize]).to_lowercase();
            let exe = path.rsplit('\\').next().unwrap_or("");
            matches!(
                exe,
                "relie.exe" | "relie-desktop.exe" | "relie-server.exe" | "msedgewebview2.exe"
            )
        }
    }

    pub fn duck_sessions(factor: f32) -> Result<HashMap<String, f32>, String> {
        let current_pid = std::process::id();
        with_session_enumerator(|sessions| unsafe {
            let count = sessions
                .GetCount()
                .map_err(|e| format!("GetCount: {e}"))?;
            let mut saved = HashMap::new();
            for i in 0..count {
                let Ok(ctrl) = sessions.GetSession(i) else {
                    continue;
                };
                let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let pid = ctrl2.GetProcessId().unwrap_or(0);
                if is_relie_process(pid, current_pid) {
                    continue;
                }
                let id = ctrl2
                    .GetSessionInstanceIdentifier()
                    .ok()
                    .and_then(|p| p.to_string().ok())
                    .unwrap_or_else(|| format!("pid:{pid}:{i}"));
                let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() else {
                    continue;
                };
                let Ok(current_vol) = vol.GetMasterVolume() else {
                    continue;
                };
                if current_vol <= 0.01 {
                    continue;
                }
                let target = (current_vol * factor).clamp(0.0, 1.0);
                if vol.SetMasterVolume(target, std::ptr::null()).is_ok() {
                    saved.insert(id, current_vol);
                }
            }
            Ok(saved)
        })
    }

    pub fn restore_sessions(saved: &HashMap<String, f32>) -> Result<(), String> {
        if saved.is_empty() {
            return Ok(());
        }
        with_session_enumerator(|sessions| unsafe {
            let count = sessions
                .GetCount()
                .map_err(|e| format!("GetCount: {e}"))?;
            for i in 0..count {
                let Ok(ctrl) = sessions.GetSession(i) else {
                    continue;
                };
                let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let pid = ctrl2.GetProcessId().unwrap_or(0);
                let id = ctrl2
                    .GetSessionInstanceIdentifier()
                    .ok()
                    .and_then(|p| p.to_string().ok())
                    .unwrap_or_else(|| format!("pid:{pid}:{i}"));
                if let Some(&orig_vol) = saved.get(&id) {
                    if let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() {
                        let _ = vol.SetMasterVolume(orig_vol.clamp(0.0, 1.0), std::ptr::null());
                    }
                }
            }
            Ok(())
        })
    }
}
