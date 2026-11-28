//! Windows plumbing: elevation, restarting the audio services, the engine
//! marker, file copying and folder permissions.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenEventW, OpenProcessToken, SYNCHRONIZATION_SYNCHRONIZE};
use windows_core::{HSTRING, PCWSTR};

/// Child processes never show a window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// Engine marker: present while MotionEQ is processing audio on the device.
/// "Access denied" also proves it exists.
pub fn engine_active(endpoint_guid: &str) -> bool {
    [true, false].iter().any(|&global| {
        let name = HSTRING::from(motioneq_ipc::active_marker_name(global, endpoint_guid));
        match unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, &name) } {
            Ok(h) => {
                unsafe {
                    let _ = CloseHandle(h);
                }
                true
            }
            Err(e) => e.code() == ERROR_ACCESS_DENIED.to_hresult(),
        }
    })
}

/// Restarts Windows Audio and its endpoint builder so the audio engine
/// reloads every device's effects. All sound stops for a second or two.
pub fn restart_audio() -> Result<(), String> {
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT)
            .map_err(|e| format!("can't reach the service manager: {e}"))?;
        let access = SERVICE_STOP | SERVICE_START | SERVICE_QUERY_STATUS;
        let audio = OpenServiceW(scm, &HSTRING::from("Audiosrv"), access).map_err(|e| format!("Audiosrv: {e}"))?;
        let builder =
            OpenServiceW(scm, &HSTRING::from("AudioEndpointBuilder"), access).map_err(|e| format!("AudioEndpointBuilder: {e}"))?;

        let result = (|| {
            stop(audio, "Windows Audio")?;
            stop(builder, "Windows Audio Endpoint Builder")?;
            start(builder, "Windows Audio Endpoint Builder")?;
            start(audio, "Windows Audio")
        })();

        let _ = CloseServiceHandle(audio);
        let _ = CloseServiceHandle(builder);
        let _ = CloseServiceHandle(scm);
        result
    }
}

unsafe fn state(svc: SC_HANDLE) -> SERVICE_STATUS_CURRENT_STATE {
    let mut status = SERVICE_STATUS::default();
    match unsafe { QueryServiceStatus(svc, &mut status) } {
        Ok(()) => status.dwCurrentState,
        Err(_) => SERVICE_STATUS_CURRENT_STATE(0),
    }
}

unsafe fn wait_for(svc: SC_HANDLE, want: SERVICE_STATUS_CURRENT_STATE, what: &str) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while unsafe { state(svc) } != want {
        if Instant::now() > deadline {
            return Err(format!("{what} did not respond in 20 s; restart Windows to finish"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

unsafe fn stop(svc: SC_HANDLE, what: &str) -> Result<(), String> {
    if unsafe { state(svc) } == SERVICE_STOPPED {
        return Ok(());
    }
    let mut status = SERVICE_STATUS::default();
    unsafe {
        if let Err(e) = ControlService(svc, SERVICE_CONTROL_STOP, &mut status) {
            // Already stopping, or stopped as a dependent: wait below.
            if state(svc) == SERVICE_STOPPED {
                return Ok(());
            }
            if state(svc) != SERVICE_STOP_PENDING {
                return Err(format!("couldn't stop {what}: {e}"));
            }
        }
        wait_for(svc, SERVICE_STOPPED, what)
    }
}

unsafe fn start(svc: SC_HANDLE, what: &str) -> Result<(), String> {
    unsafe {
        if state(svc) == SERVICE_RUNNING {
            return Ok(());
        }
        if let Err(e) = StartServiceW(svc, None) {
            if state(svc) != SERVICE_START_PENDING && state(svc) != SERVICE_RUNNING {
                return Err(format!("couldn't start {what}: {e}"));
            }
        }
        wait_for(svc, SERVICE_RUNNING, what)
    }
}

/// Copies the APO DLL into Program Files. If the audio engine has the old
/// copy loaded, that copy is renamed out of the way first (Windows allows
/// renaming a loaded DLL) and removed later.
pub fn install_dll(source: &Path) -> Result<PathBuf, String> {
    let dir = PathBuf::from(motioneq_ipc::PROGRAM_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    cleanup_old_dlls(&dir);
    let target = dir.join(motioneq_ipc::APO_DLL_NAME);
    let new = std::fs::read(source).map_err(|e| format!("can't read {}: {e}", source.display()))?;
    if std::fs::read(&target).map(|old| old == new).unwrap_or(false) {
        return Ok(target);
    }
    if target.exists() && std::fs::write(&target, &new).is_ok() {
        return Ok(target);
    }
    if target.exists() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let aside = dir.join(format!("MotionEQ.Apo.{stamp}.old"));
        std::fs::rename(&target, &aside).map_err(|e| format!("can't replace the DLL in use: {e}"))?;
    }
    std::fs::write(&target, &new).map_err(|e| format!("can't write {}: {e}", target.display()))?;
    Ok(target)
}

fn cleanup_old_dlls(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().ends_with(".old") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// Removes Program Files\MotionEQ. Anything still loaded is deleted at the
/// next restart instead.
pub fn remove_program_dir() -> Vec<String> {
    let dir = PathBuf::from(motioneq_ipc::PROGRAM_DIR);
    let mut later = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            if std::fs::remove_file(&p).is_err() {
                let w = HSTRING::from(p.as_os_str());
                if unsafe { MoveFileExW(&w, PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT) }.is_ok() {
                    later.push(p.display().to_string());
                }
            }
        }
    }
    if std::fs::remove_dir(&dir).is_err() && dir.exists() {
        let w = HSTRING::from(dir.as_os_str());
        let _ = unsafe { MoveFileExW(&w, PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
    }
    later
}

/// Creates C:\ProgramData\MotionEQ and lets the audio engine write its log
/// there: LOCAL SERVICE (S-1-5-19), plus the "write restricted" group
/// (S-1-5-33) in case the engine runs with a write-restricted token.
pub fn prepare_data_dirs() -> Result<(), String> {
    for d in [motioneq_ipc::DATA_DIR, motioneq_ipc::BACKUP_DIR, motioneq_ipc::LOG_DIR] {
        std::fs::create_dir_all(d).map_err(|e| format!("can't create {d}: {e}"))?;
    }
    let out = std::process::Command::new("icacls")
        .args([motioneq_ipc::LOG_DIR, "/grant", "*S-1-5-19:(OI)(CI)M", "*S-1-5-33:(OI)(CI)M", "/Q"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("icacls: {e}"))?;
    if !out.status.success() {
        return Err(format!("couldn't let the audio engine write its log: {}", String::from_utf8_lossy(&out.stdout)));
    }

    // Engine settings: signed-in users (the MotionEQ app, without admin
    // rights) write them; the audio engine reads them and writes feedback.
    std::fs::create_dir_all(motioneq_ipc::ENGINE_DIR).map_err(|e| format!("can't create {}: {e}", motioneq_ipc::ENGINE_DIR))?;
    let out = std::process::Command::new("icacls")
        .args([motioneq_ipc::ENGINE_DIR, "/grant", "*S-1-5-19:(OI)(CI)M", "*S-1-5-32-545:(OI)(CI)M", "/Q"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("icacls: {e}"))?;
    if !out.status.success() {
        return Err(format!("couldn't set up {}: {}", motioneq_ipc::ENGINE_DIR, String::from_utf8_lossy(&out.stdout)));
    }
    // The live settings file, so the engine finds it even before the app
    // first runs. An existing one keeps its settings.
    motioneq_ipc::live::LiveFile::open(true).map(|_| ())
}

/// Local date-time for file names and records.
pub fn now_stamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}
