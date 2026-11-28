//! "Start with Windows": a value under
//! HKCU\Software\Microsoft\Windows\CurrentVersion\Run (no admin rights
//! needed), as MotionHub does. At sign-in MotionEQ starts quietly in the
//! tray (`--background`), so per-device switching and hotkeys keep working.

use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE: PCWSTR = w!("MotionEQ");

fn command() -> String {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    format!("\"{exe}\" --background")
}

fn registered_command() -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size))
            .ok()
            .ok()?;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

pub fn is_enabled() -> bool {
    registered_command().is_some()
}

/// True if Windows starts a different copy (e.g. the exe moved): toggling fixes it.
pub fn points_elsewhere() -> bool {
    registered_command().is_some_and(|c| !c.eq_ignore_ascii_case(&command()))
}

pub fn set_enabled(enabled: bool) -> Result<(), String> {
    unsafe {
        if enabled {
            let data: Vec<u16> = command().encode_utf16().chain(std::iter::once(0)).collect();
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE, REG_SZ.0, Some(data.as_ptr() as *const _), (data.len() * 2) as u32)
                .ok()
                .map_err(|e| format!("Couldn't turn on start with Windows: {e}"))
        } else {
            let result = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE);
            if result.is_ok() || !is_enabled() {
                Ok(())
            } else {
                Err(format!("Couldn't turn off start with Windows: {}", result.to_hresult()))
            }
        }
    }
}
