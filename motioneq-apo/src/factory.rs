//! COM class factory that creates MotionEQ APO instances (aggregatable;
//! see `com.rs`). The factory itself is never aggregated, so windows-rs's
//! `#[implement]` is fine here.

use crate::{com, guard};
use std::ffi::c_void;
use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_POINTER};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows_core::{implement, Interface, IUnknown, Ref, Result, BOOL, GUID};

#[implement(IClassFactory)]
pub struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, riid: *const GUID, ppv: *mut *mut c_void) -> Result<()> {
        let outer_raw = outer.as_ref().map(|u| u.as_raw()).unwrap_or(std::ptr::null_mut());
        let result = guard::result(|| unsafe {
            if ppv.is_null() || riid.is_null() {
                return Err(E_POINTER.into());
            }
            *ppv = std::ptr::null_mut();
            // COM rule: an aggregating caller must ask for IUnknown.
            if !outer_raw.is_null() && *riid != IUnknown::IID {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            com::create(outer_raw, riid, ppv).ok()
        });
        crate::log::debug(&format!(
            "CreateInstance(iid {:?}, {}) -> {:?}",
            unsafe { riid.as_ref() },
            if outer_raw.is_null() { "standalone" } else { "aggregated" },
            result.as_ref().err().map(|e| e.code())
        ));
        result
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        Ok(())
    }
}
