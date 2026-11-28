//! MotionEQ Audio Processing Object.
//!
//! The Windows audio engine (audiodg.exe) loads this DLL through COM and
//! calls it for every block of audio on the endpoints MotionEQ is installed
//! on. Stage 2: audio passes through untouched. Stage 3 runs motioneq-dsp.
//!
//! Safety rules for this crate:
//! - Every exported function and COM method catches panics; a bug returns an
//!   error (or passes audio through) instead of crashing audiodg.
//! - `APOProcess` (the real-time path) never allocates, locks, blocks, logs
//!   or does I/O. It only reads atomics set in `LockForProcess`.
//! - No manifest is embedded (Microsoft: an APO with a manifest fails to load
//!   in a protected audio graph).

#![allow(non_snake_case)]
// The MSVC linker notes that COM exports "should be PRIVATE"; harmless for
// a DLL that is only ever loaded through COM.
#![allow(linker_messages)]

mod apo;
mod com;
mod factory;
mod guard;
mod log;

use std::ffi::c_void;
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, E_POINTER, S_FALSE};
use windows::Win32::System::Com::IClassFactory;
use windows_core::{Interface, GUID, HRESULT};

pub use apo::CLSID;

/// Called by Windows when the DLL is loaded or unloaded. Only sends a
/// fixed debug string: nothing that allocates or takes locks.
#[no_mangle]
pub extern "system" fn DllMain(_module: *mut c_void, reason: u32, _reserved: *mut c_void) -> i32 {
    const DLL_PROCESS_ATTACH: u32 = 1;
    if reason == DLL_PROCESS_ATTACH {
        unsafe {
            windows::Win32::System::Diagnostics::Debug::OutputDebugStringW(windows_core::w!(
                "MotionEQ: engine DLL loaded\n"
            ));
        }
    }
    1
}

/// COM entry point: hands out the class factory for the MotionEQ APO.
///
/// # Safety
/// Called by COM with valid (or null) pointers.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(rclsid: *const GUID, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    let hr = unsafe { get_class_object(rclsid, riid, ppv) };
    guard::value((), || unsafe {
        log::debug(&format!(
            "DllGetClassObject(clsid {:?}, iid {:?}) -> {hr:?}",
            rclsid.as_ref(),
            riid.as_ref()
        ))
    });
    hr
}

unsafe fn get_class_object(rclsid: *const GUID, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    guard::hresult(|| unsafe {
        if ppv.is_null() {
            return E_POINTER;
        }
        *ppv = std::ptr::null_mut();
        if rclsid.is_null() || riid.is_null() {
            return E_POINTER;
        }
        if *rclsid != CLSID {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IClassFactory = factory::Factory.into();
        factory.query(riid, ppv)
    })
}

/// Never unload: the audio engine keeps the DLL for the life of audiodg,
/// which avoids any race between unloading and a late call.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
