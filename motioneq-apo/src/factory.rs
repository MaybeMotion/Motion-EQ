//! COM class factory that creates MotionEQ APO instances.

use crate::apo::Apo;
use crate::guard;
use std::ffi::c_void;
use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_POINTER};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows_core::{implement, Interface, IUnknown, Ref, Result, BOOL, GUID};

#[implement(IClassFactory)]
pub struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, riid: *const GUID, ppv: *mut *mut c_void) -> Result<()> {
        let result = self.create(outer, riid, ppv);
        crate::log::debug(&format!(
            "CreateInstance(iid {:?}) -> {:?}",
            unsafe { riid.as_ref() },
            result.as_ref().err().map(|e| e.code())
        ));
        result
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        Ok(())
    }
}

impl Factory_Impl {
    fn create(&self, outer: Ref<IUnknown>, riid: *const GUID, ppv: *mut *mut c_void) -> Result<()> {
        guard::result(|| unsafe {
            if ppv.is_null() || riid.is_null() {
                return Err(E_POINTER.into());
            }
            *ppv = std::ptr::null_mut();
            if !outer.is_null() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let unknown: IUnknown = Apo::new().into();
            unknown.query(riid, ppv).ok()
        })
    }
}
