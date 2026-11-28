//! Diagnostics for the non-real-time APO calls (DLL load, CreateInstance,
//! Initialize, Lock, Unlock). Never called from `APOProcess`.
//!
//! Two channels, because the audio engine's account may not be allowed to
//! write where we expect:
//! - a text log: C:\ProgramData\MotionEQ\logs\apo.log, or, if that can't be
//!   written, the audio engine's own temp folder
//!   (C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp\MotionEQ.apo.log).
//!   The first time a location fails, the reason is recorded.
//! - the Windows Event Log (Application, source "MotionEQ"), for the
//!   important lines, capped at 40 events per audio-engine run.
//!
//! `MOTIONEQ_APO_LOG` overrides the text log path (self-test). Every failure
//! is swallowed: diagnostics must never affect audio.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use windows::Win32::System::EventLog::{
    DeregisterEventSource, RegisterEventSourceW, ReportEventW, EVENTLOG_INFORMATION_TYPE, EVENTLOG_WARNING_TYPE,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows_core::{HSTRING, PCWSTR};

const MAX_BYTES: u64 = 256 * 1024;
const EVENT_SOURCE: &str = motioneq_ipc::EVENT_SOURCE;

struct State {
    /// Which file worked last (None = try from the top).
    chosen: Option<PathBuf>,
    /// Problems to report once.
    reported_failure: bool,
}

static STATE: Mutex<State> = Mutex::new(State { chosen: None, reported_failure: false });
static EVENTS_LEFT: AtomicU32 = AtomicU32::new(40);

fn candidates() -> Vec<PathBuf> {
    if let Some(p) = std::env::var_os("MOTIONEQ_APO_LOG") {
        return vec![PathBuf::from(p)];
    }
    vec![PathBuf::from(motioneq_ipc::APO_LOG_FILE), std::env::temp_dir().join("MotionEQ.apo.log")]
}

fn stamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

fn append(path: &PathBuf, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.is_dir() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "folder missing"));
        }
    }
    if std::fs::metadata(path).map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
        let _ = std::fs::rename(path, path.with_extension("old.log"));
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(text.as_bytes())
}

/// Sends a line to the Windows debug output, which `motioneq-installer
/// watch` (or Sysinternals DebugView with "Capture Global Win32") receives.
/// This channel needs no file or Event Log permissions.
pub fn debug(message: &str) {
    crate::guard::value((), || {
        let text = HSTRING::from(format!("MotionEQ[{}]: {message}\n", std::process::id()));
        unsafe { windows::Win32::System::Diagnostics::Debug::OutputDebugStringW(&text) };
    })
}

/// Appends one line to the text log (and the debug output).
pub fn line(message: &str) {
    debug(message);
    crate::guard::value((), || {
        let text = format!("{} [pid {}] {message}\r\n", stamp(), std::process::id());
        let note = {
            let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(p) = st.chosen.clone() {
                if append(&p, &text).is_ok() {
                    return;
                }
                st.chosen = None;
            }
            let mut failures = Vec::new();
            let mut used = None;
            for p in candidates() {
                match append(&p, &text) {
                    Ok(()) => {
                        used = Some(p);
                        break;
                    }
                    Err(e) => {
                        debug(&format!("can't write {}: {e}", p.display()));
                        failures.push(format!("{} ({e})", p.display()))
                    }
                }
            }
            st.chosen = used.clone();
            if failures.is_empty() || st.reported_failure {
                None
            } else {
                st.reported_failure = true;
                Some(match &used {
                    Some(p) => {
                        let n = format!("log file fallback to {}; failed: {}", p.display(), failures.join("; "));
                        let _ = append(p, &format!("{} [pid {}] {n}\r\n", stamp(), std::process::id()));
                        n
                    }
                    None => format!("no log file could be written: {}", failures.join("; ")),
                })
            }
        };
        if let Some(n) = note {
            debug(&n);
            report(&n, true);
        }
    })
}

/// Text log plus the Windows Event Log.
pub fn event(message: &str) {
    line(message);
    report(message, false);
}

/// A warning: text log plus the Event Log.
pub fn warn(message: &str) {
    line(message);
    report(message, true);
}

fn report(message: &str, warning: bool) {
    crate::guard::value((), || {
        // The self-test redirects the log and keeps the Event Log clean.
        if std::env::var_os("MOTIONEQ_APO_LOG").is_some() {
            return;
        }
        if !take_one(&EVENTS_LEFT) {
            return;
        }
        unsafe {
            let source = match RegisterEventSourceW(PCWSTR::null(), &HSTRING::from(EVENT_SOURCE)) {
                Ok(s) => s,
                Err(e) => {
                    debug(&format!("Event Log unavailable: {e}"));
                    return;
                }
            };
            let text = HSTRING::from(format!("[pid {}] {message}", std::process::id()));
            let strings = [PCWSTR(text.as_ptr())];
            let kind = if warning { EVENTLOG_WARNING_TYPE } else { EVENTLOG_INFORMATION_TYPE };
            // Event ID 1: with EventCreate.exe as the message file (set up by
            // the installer) Event Viewer shows the text as-is.
            if let Err(e) = ReportEventW(source, kind, 0, 1, None, 0, Some(&strings), None) {
                debug(&format!("Event Log write failed: {e}"));
            }
            let _ = DeregisterEventSource(source);
        }
    })
}

/// Decrements `counter` unless it is already zero; true if it did.
pub fn take_one(counter: &AtomicU32) -> bool {
    let mut n = counter.load(Ordering::Relaxed);
    while n > 0 {
        match counter.compare_exchange_weak(n, n - 1, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return true,
            Err(actual) => n = actual,
        }
    }
    false
}

/// The account this process runs as, e.g. "LOCAL SERVICE".
pub fn account() -> String {
    use windows::Win32::System::WindowsProgramming::GetUserNameW;
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    match unsafe { GetUserNameW(Some(windows_core::PWSTR(buf.as_mut_ptr())), &mut len) } {
        Ok(()) => String::from_utf16_lossy(&buf[..len.saturating_sub(1) as usize]),
        Err(e) => format!("unknown ({e})"),
    }
}
