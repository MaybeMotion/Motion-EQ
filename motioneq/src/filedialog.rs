//! Windows' own Open dialog, run on its own thread so MotionEQ's window keeps
//! drawing while it's open. The result arrives over a channel.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};

/// Asks for an EQ file. `None` arrives if the dialog was cancelled.
pub fn open_eq_file(owner_hwnd: isize) -> Receiver<Option<PathBuf>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(run(owner_hwnd));
    });
    rx
}

fn run(owner: isize) -> Option<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok();
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let types = [
            COMDLG_FILTERSPEC { pszName: w!("EQ files (*.txt)"), pszSpec: w!("*.txt") },
            COMDLG_FILTERSPEC { pszName: w!("All files"), pszSpec: w!("*.*") },
        ];
        dialog.SetFileTypes(&types).ok()?;
        dialog.SetTitle(w!("Import an EQ file (AutoEQ, Equalizer APO, Peace)")).ok()?;
        let owner = (owner != 0).then(|| HWND(owner as *mut _));
        dialog.Show(owner).ok()?; // cancelled = error
        let item = dialog.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as *const _));
        path
    }
}
