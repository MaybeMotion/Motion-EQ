//! Global keyboard shortcuts with Windows' RegisterHotKey, on their own
//! thread (hotkeys are delivered to the thread that registered them).
//! Changing them: `set` posts the new list to that thread, which
//! re-registers and reports which ones Windows refused (already used by
//! another app).

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use eframe::egui;
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, PostThreadMessageW, MSG, WM_APP, WM_HOTKEY};

use crate::commands::Command;
use crate::settings::Shortcut;

const WM_REREGISTER: u32 = WM_APP + 1;

pub struct Hotkeys {
    thread_id: u32,
    wanted: Arc<Mutex<Vec<(Command, Shortcut)>>>,
    /// For each wanted hotkey: None = working, Some(why) = refused.
    pub problems: Arc<Mutex<Vec<(Command, Option<String>)>>>,
    pub fired: Receiver<Command>,
}

impl Hotkeys {
    pub fn start(ctx: &egui::Context) -> Self {
        let wanted: Arc<Mutex<Vec<(Command, Shortcut)>>> = Arc::default();
        let problems: Arc<Mutex<Vec<(Command, Option<String>)>>> = Arc::default();
        let (tx, rx) = channel();
        let (id_tx, id_rx) = channel();
        {
            let wanted = wanted.clone();
            let problems = problems.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || run(wanted, problems, tx, id_tx, ctx));
        }
        let thread_id = id_rx.recv().unwrap_or(0);
        Hotkeys { thread_id, wanted, problems, fired: rx }
    }

    /// Replaces the registered shortcuts.
    pub fn set(&self, list: Vec<(Command, Shortcut)>) {
        *self.wanted.lock().unwrap_or_else(|e| e.into_inner()) = list;
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_REREGISTER, Default::default(), Default::default());
        }
    }

    /// Why a command's shortcut isn't working, if it isn't.
    pub fn problem(&self, c: &Command) -> Option<String> {
        self.problems
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(x, _)| x == c)
            .and_then(|(_, p)| p.clone())
    }
}

fn run(
    wanted: Arc<Mutex<Vec<(Command, Shortcut)>>>,
    problems: Arc<Mutex<Vec<(Command, Option<String>)>>>,
    fired: Sender<Command>,
    id_tx: Sender<u32>,
    ctx: egui::Context,
) {
    // Make sure this thread has a message queue before anyone posts to it.
    let mut peek = MSG::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::PeekMessageW(&mut peek, None, 0, 0, windows::Win32::UI::WindowsAndMessaging::PM_NOREMOVE);
    }
    let _ = id_tx.send(unsafe { windows::Win32::System::Threading::GetCurrentThreadId() });
    let mut registered: Vec<(i32, Command)> = Vec::new();
    let mut msg = MSG::default();
    loop {
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if r.0 <= 0 {
            break;
        }
        if msg.message == WM_REREGISTER {
            for (id, _) in registered.drain(..) {
                unsafe {
                    let _ = UnregisterHotKey(None, id);
                }
            }
            let list = wanted.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let mut report = Vec::new();
            for (n, (cmd, sc)) in list.into_iter().enumerate() {
                let id = 1 + n as i32;
                let Some(vk) = vk_for(&sc.key) else {
                    report.push((cmd, Some(format!("{} isn't a key MotionEQ can use", sc.key))));
                    continue;
                };
                let mut mods = MOD_NOREPEAT;
                if sc.ctrl {
                    mods |= MOD_CONTROL;
                }
                if sc.alt {
                    mods |= MOD_ALT;
                }
                if sc.shift {
                    mods |= MOD_SHIFT;
                }
                if sc.win {
                    mods |= MOD_WIN;
                }
                match unsafe { RegisterHotKey(None, id, HOT_KEY_MODIFIERS(mods.0), vk) } {
                    Ok(()) => {
                        registered.push((id, cmd.clone()));
                        report.push((cmd, None));
                    }
                    Err(_) => report.push((cmd, Some(format!("{} is already used by another app", sc.label())))),
                }
            }
            *problems.lock().unwrap_or_else(|e| e.into_inner()) = report;
            ctx.request_repaint();
        } else if msg.message == WM_HOTKEY {
            let id = msg.wParam.0 as i32;
            if let Some((_, cmd)) = registered.iter().find(|(i, _)| *i == id) {
                let _ = fired.send(cmd.clone());
                ctx.request_repaint();
            }
        }
    }
}

/// Windows virtual-key code for one of egui's key names.
pub fn vk_for(key: &str) -> Option<u32> {
    let k = key.trim();
    if k.len() == 1 {
        let c = k.chars().next()?.to_ascii_uppercase();
        if c.is_ascii_alphanumeric() {
            return Some(c as u32);
        }
    }
    if let Some(n) = k.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    if let Some(n) = k.strip_prefix("Num").and_then(|n| n.parse::<u32>().ok()) {
        if n <= 9 {
            return Some(0x30 + n);
        }
    }
    Some(match k {
        "Space" => 0x20,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "End" => 0x23,
        "Home" => 0x24,
        "ArrowLeft" => 0x25,
        "ArrowUp" => 0x26,
        "ArrowRight" => 0x27,
        "ArrowDown" => 0x28,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Semicolon" => 0xBA,
        "Equals" | "Plus" => 0xBB,
        "Comma" => 0xBC,
        "Minus" => 0xBD,
        "Period" => 0xBE,
        "Slash" => 0xBF,
        "Backtick" => 0xC0,
        "OpenBracket" => 0xDB,
        "Backslash" => 0xDC,
        "CloseBracket" => 0xDD,
        "Quote" => 0xDE,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::vk_for;

    #[test]
    fn key_codes() {
        assert_eq!(vk_for("E"), Some(0x45));
        assert_eq!(vk_for("7"), Some(0x37));
        assert_eq!(vk_for("Num7"), Some(0x37));
        assert_eq!(vk_for("F9"), Some(0x78));
        assert_eq!(vk_for("PageDown"), Some(0x22));
        assert_eq!(vk_for("OpenBracket"), Some(0xDB));
        assert_eq!(vk_for("Escape"), None);
    }
}
