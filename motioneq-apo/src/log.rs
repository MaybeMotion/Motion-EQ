//! A tiny diagnostic log for the non-real-time APO calls (Initialize, Lock,
//! Unlock). Never called from `APOProcess`.
//!
//! Writes to C:\ProgramData\MotionEQ\logs\apo.log only if the installer
//! created that folder (it grants the audio engine's LOCAL SERVICE account
//! write access). The file is capped at 256 KB (the previous one is kept as
//! apo.old.log). `MOTIONEQ_APO_LOG` overrides the path for the self-test.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use windows::Win32::System::SystemInformation::GetLocalTime;

const MAX_BYTES: u64 = 256 * 1024;
static LOCK: Mutex<()> = Mutex::new(());

fn path() -> PathBuf {
    match std::env::var_os("MOTIONEQ_APO_LOG") {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from(motioneq_ipc::APO_LOG_FILE),
    }
}

/// Appends one line. Every failure is ignored: logging must never affect
/// audio.
pub fn line(message: &str) {
    crate::guard::value((), || {
        let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = path();
        let Some(dir) = path.parent() else { return };
        if !dir.is_dir() {
            return;
        }
        if std::fs::metadata(&path).map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
            let _ = std::fs::rename(&path, path.with_extension("old.log"));
        }
        let t = unsafe { GetLocalTime() };
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(
                f,
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} [pid {}] {message}",
                t.wYear,
                t.wMonth,
                t.wDay,
                t.wHour,
                t.wMinute,
                t.wSecond,
                t.wMilliseconds,
                std::process::id()
            );
        }
    })
}
