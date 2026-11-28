//! `watch`: receives the engine's debug output from inside the audio engine.
//!
//! Windows' OutputDebugString hands text to whoever owns the DBWIN_BUFFER
//! shared-memory block. Services such as the audio engine run in session 0,
//! so we create the block in the Global namespace (needs administrator
//! rights) with permissions that let any process write to it. This is the
//! same mechanism Sysinternals DebugView uses for "Capture Global Win32".

use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ, PAGE_READWRITE};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows_core::HSTRING;

const BUFFER_SIZE: usize = 4096;

/// `local` listens in this session only (no admin; used to test the
/// listener with `selftest`), otherwise in the Global namespace where the
/// audio engine's output arrives.
pub fn run(seconds: u64, show_all: bool, restart_audio: bool, local: bool) -> Result<(), String> {
    let prefix = if local { "" } else { "Global\\" };
    unsafe {
        // Everyone may write; the audio engine runs as LOCAL SERVICE.
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from("D:(A;;GA;;;WD)(A;;GA;;;SY)(A;;GA;;;LS)(A;;GA;;;BA)S:(ML;;NW;;;LW)"),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(|e| format!("security descriptor: {e}"))?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };

        let mapping = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            Some(&sa),
            PAGE_READWRITE,
            0,
            BUFFER_SIZE as u32,
            &HSTRING::from(format!("{prefix}DBWIN_BUFFER")),
        )
        .map_err(|e| format!("can't create the debug buffer (needs an administrator window): {e}"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(mapping);
            return Err("another debug listener (e.g. DebugView) is running; close it and try again".into());
        }
        let ready = CreateEventW(Some(&sa), false, false, &HSTRING::from(format!("{prefix}DBWIN_BUFFER_READY")))
            .map_err(|e| format!("debug event: {e}"))?;
        let data = CreateEventW(Some(&sa), false, false, &HSTRING::from(format!("{prefix}DBWIN_DATA_READY")))
            .map_err(|e| format!("debug event: {e}"))?;
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, BUFFER_SIZE);
        if view.Value.is_null() {
            return Err("can't map the debug buffer".into());
        }

        if restart_audio {
            println!("Restarting Windows Audio so the engine loads while we listen...");
            crate::system::restart_audio()?;
        }
        println!(
            "Listening for {seconds} s{}. Start playing something on the device now.\n",
            if show_all { " (all audio-engine output)" } else { "" }
        );

        let started = Instant::now();
        let deadline = started + Duration::from_secs(seconds);
        let audiodg = audiodg_pids();
        let mut seen = 0usize;
        let _ = SetEvent(ready);
        while Instant::now() < deadline {
            if WaitForSingleObject(data, 250) == WAIT_OBJECT_0 {
                let base = view.Value as *const u8;
                let pid = u32::from_le_bytes([*base, *base.add(1), *base.add(2), *base.add(3)]);
                let bytes = std::slice::from_raw_parts(base.add(4), BUFFER_SIZE - 4);
                let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
                let text = String::from_utf8_lossy(&bytes[..end]).trim_end().to_string();
                let ours = text.contains("MotionEQ");
                if ours || (show_all && audiodg.contains(&pid)) {
                    seen += 1;
                    println!("{:>7.2}s  pid {pid:<6} {text}", started.elapsed().as_secs_f64());
                }
                let _ = SetEvent(ready);
            }
        }

        let _ = UnmapViewOfFile(view);
        for h in [data, ready, mapping] {
            let _ = CloseHandle(h);
        }
        println!("\nDone: {seen} message(s).");
        if seen == 0 {
            println!("No messages at all: the engine DLL was not loaded while listening, or debug output is blocked.");
        }
        Ok(())
    }
}

/// Process IDs of audiodg.exe, via the built-in tasklist (no window).
fn audiodg_pids() -> Vec<u32> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq audiodg.exe", "/FO", "CSV", "/NH"])
        .creation_flags(0x0800_0000)
        .output();
    let Ok(out) = out else { return Vec::new() };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split(',').nth(1))
        .filter_map(|p| p.trim_matches('"').parse().ok())
        .collect()
}
