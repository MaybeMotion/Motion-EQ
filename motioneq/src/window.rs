//! Showing and hiding the window directly with Win32 (it lives in the tray
//! while hidden), one MotionEQ at a time, and the command pipe a second
//! launch (or MotionLaunch) uses to talk to the running copy. Same approach
//! as MotionHub.

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use eframe::egui;
use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::Storage::FileSystem::{ReadFile, PIPE_ACCESS_INBOUND};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsIconic, IsWindowVisible, SetForegroundWindow, SetWindowPos, ShowWindow, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SW_HIDE, SW_RESTORE, SW_SHOW,
};

use crate::commands::Command;

static HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static HIDDEN_AT: AtomicU64 = AtomicU64::new(0);
static IN_TRAY: AtomicBool = AtomicBool::new(false);

pub fn set_hwnd(h: isize) {
    HWND_RAW.store(h, Ordering::SeqCst);
}

fn hwnd() -> Option<HWND> {
    match HWND_RAW.load(Ordering::SeqCst) {
        0 => None,
        v => Some(HWND(v as *mut _)),
    }
}

/// The window is on screen (not in the tray, not minimised).
pub fn is_visible() -> bool {
    !IN_TRAY.load(Ordering::SeqCst) && hwnd().is_some_and(|h| unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() })
}

/// Shows the window and brings it forward (centring it if it started
/// off-screen in the tray).
pub fn show(ctx: &egui::Context) {
    let Some(h) = hwnd() else { return };
    unsafe {
        let mut r = RECT::default();
        if GetWindowRect(h, &mut r).is_ok() && r.left < -10_000 {
            centre(h, &r);
        }
        let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
        let _ = SetForegroundWindow(h);
    }
    IN_TRAY.store(false, Ordering::SeqCst);
    HIDDEN_AT.fetch_add(1, Ordering::SeqCst); // cancels a pending memory trim
    ctx.request_repaint();
}

unsafe fn centre(h: HWND, r: &RECT) {
    unsafe {
        let mon = MonitorFromWindow(h, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            let w = info.rcWork;
            let (ww, wh) = (r.right - r.left, r.bottom - r.top);
            let x = w.left + ((w.right - w.left) - ww) / 2;
            let y = w.top + ((w.bottom - w.top) - wh) / 2;
            let _ = SetWindowPos(h, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

/// Hides the window to the tray, and frees memory a few seconds later
/// (most of it is the graphics driver; it comes back when the window opens).
pub fn hide() {
    let Some(h) = hwnd() else { return };
    unsafe {
        let _ = ShowWindow(h, SW_HIDE);
    }
    IN_TRAY.store(true, Ordering::SeqCst);
    let generation = HIDDEN_AT.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(4));
        let still_hidden = hwnd().is_some_and(|h| unsafe { !IsWindowVisible(h).as_bool() });
        if HIDDEN_AT.load(Ordering::SeqCst) == generation && still_hidden {
            unsafe {
                let _ = EmptyWorkingSet(GetCurrentProcess());
            }
        }
    });
}

/// The pipe a second launch writes commands to (one per Windows user).
fn pipe_name() -> String {
    let user: String = std::env::var("USERNAME")
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!(r"\\.\pipe\MotionEQ-{user}")
}

/// True if this is the only MotionEQ. Otherwise false (and the caller
/// should hand its commands to the running copy and exit).
pub fn claim_single_instance() -> bool {
    unsafe {
        // The handle is never closed: the mutex lives as long as the process.
        let _mutex = CreateMutexW(None, true, &HSTRING::from("Local\\MotionEQ.SingleInstance"));
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// Sends commands to the running MotionEQ. Retries briefly in case it is
/// still starting up.
pub fn send_to_running(commands: &[Command]) -> bool {
    let text: String = commands.iter().map(|c| c.to_line() + "\n").collect();
    for _ in 0..30 {
        if let Ok(mut pipe) = std::fs::OpenOptions::new().write(true).open(pipe_name()) {
            return pipe.write_all(text.as_bytes()).is_ok();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// In the running copy: receives commands from the pipe.
pub fn listen(ctx: &egui::Context) -> Receiver<Command> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let name = HSTRING::from(pipe_name());
        loop {
            let pipe = unsafe {
                CreateNamedPipeW(
                    &name,
                    PIPE_ACCESS_INBOUND,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                    PIPE_UNLIMITED_INSTANCES,
                    0,
                    8192,
                    0,
                    None,
                )
            };
            if pipe.is_invalid() {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            let connected = unsafe { ConnectNamedPipe(pipe, None) }.is_ok() || unsafe { GetLastError() }.0 == 535; // ERROR_PIPE_CONNECTED
            if connected {
                let mut data = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let mut read = 0u32;
                    let ok = unsafe { ReadFile(pipe, Some(&mut buf), Some(&mut read), None) }.is_ok();
                    if !ok || read == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..read as usize]);
                    if data.len() > 64 * 1024 {
                        break;
                    }
                }
                for line in String::from_utf8_lossy(&data).lines() {
                    if let Some(c) = Command::from_line(line) {
                        let _ = tx.send(c);
                    }
                }
                ctx.request_repaint();
            }
            unsafe {
                let _ = DisconnectNamedPipe(pipe);
                let _ = CloseHandle(pipe);
            }
        }
    });
    rx
}
