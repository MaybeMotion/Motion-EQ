//! Runs motioneq-installer (next to MotionEQ.exe) with administrator rights:
//! the one step that needs them. Windows shows its permission prompt; the
//! installer runs with no window, its output goes to a temporary file, and
//! the result arrives over a channel.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

#[derive(Clone, Debug)]
pub struct Outcome {
    pub ok: bool,
    /// The installer's output (or why it couldn't run).
    pub output: String,
    /// The permission prompt was declined: nothing changed.
    pub declined: bool,
}

pub fn installer_path() -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?.with_file_name("motioneq-installer.exe");
    p.is_file().then_some(p)
}

/// Starts `motioneq-installer <args>` elevated. The answer arrives once it
/// has finished.
pub fn run_installer(args: Vec<String>) -> Receiver<Outcome> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(run(&args));
    });
    rx
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', ""))
}

fn run(args: &[String]) -> Outcome {
    let Some(installer) = installer_path() else {
        return Outcome { ok: false, output: "motioneq-installer.exe isn't next to MotionEQ.exe.".into(), declined: false };
    };
    let report = std::env::temp_dir().join(format!("motioneq-install-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&report);
    // cmd /c ""installer" args > "report" 2>&1": the outer quotes are cmd's.
    let line = format!(
        "/c \"{} {} > {} 2>&1\"",
        quote(&installer.display().to_string()),
        args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" "),
        quote(&report.display().to_string())
    );
    let params = HSTRING::from(line);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: w!("cmd.exe"),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            let declined = e.code() == ERROR_CANCELLED.to_hresult();
            let output = if declined {
                "Windows didn't get permission, so nothing was changed.".to_string()
            } else {
                format!("Couldn't start the installer: {e}")
            };
            return Outcome { ok: false, output, declined };
        }
        let mut code = 1u32;
        if !info.hProcess.is_invalid() {
            WaitForSingleObject(info.hProcess, INFINITE);
            let _ = GetExitCodeProcess(info.hProcess, &mut code);
            let _ = CloseHandle(info.hProcess);
        }
        let output = std::fs::read(&report).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let _ = std::fs::remove_file(&report);
        Outcome { ok: code == 0, output, declined: false }
    }
}

/// The last meaningful line of installer output (its result or error).
pub fn summary(output: &str) -> String {
    output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("[ok]") && !l.starts_with("[..]"))
        .last()
        .unwrap_or("")
        .trim_start_matches("error: ")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::summary;

    #[test]
    fn picks_the_last_real_line() {
        assert_eq!(summary("Self-test\n  [ok] a\nPut MotionEQ on X\nWindows Audio restarted\n"), "Windows Audio restarted");
        assert_eq!(summary("\nerror: it broke\n"), "it broke");
    }
}
