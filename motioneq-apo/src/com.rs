//! Hand-written COM object for the APO, with support for COM aggregation.
//!
//! Why by hand: the Windows audio engine creates every APO *aggregated* (it
//! passes its own "outer" object to CreateInstance and asks for IUnknown).
//! windows-rs's `#[implement]` can't be aggregated, so the engine got
//! CLASS_E_NOAGGREGATION and silently skipped MotionEQ.
//!
//! COM aggregation rules implemented here:
//! - CreateInstance with an outer object must ask for IUnknown; it gets our
//!   *inner* (non-delegating) IUnknown, which owns the object's lifetime.
//! - Every other interface we hand out has QueryInterface / AddRef / Release
//!   that forward to the *controlling* unknown: the outer object when
//!   aggregated, our own inner IUnknown when not.
//! - We never hold a reference to the outer object.
//!
//! Layout: the object starts with five vtable pointers, one per interface;
//! an interface pointer is the address of its slot. `obj()` walks back from
//! a slot to the start of the object.

use crate::apo::Engine;
use crate::{guard, log};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use windows::Win32::Foundation::{E_NOINTERFACE, E_POINTER, S_OK};
use windows::Win32::Media::Audio::Apo::*;
use windows_core::{IUnknown, IUnknown_Vtbl, Interface, GUID, HRESULT};

const SLOT_INNER: usize = 0;
const SLOT_APO: usize = 1;
const SLOT_RT: usize = 2;
const SLOT_CONFIG: usize = 3;
const SLOT_SFX: usize = 4;

#[repr(C)]
struct Object {
    inner: &'static IUnknown_Vtbl,
    apo: &'static IAudioProcessingObject_Vtbl,
    rt: &'static IAudioProcessingObjectRT_Vtbl,
    config: &'static IAudioProcessingObjectConfiguration_Vtbl,
    sfx: &'static IAudioSystemEffects_Vtbl,
    refs: AtomicU32,
    /// The outer object when aggregated, otherwise our own inner IUnknown.
    controlling: *mut c_void,
    engine: Engine,
}

/// How many unknown interface requests to report (to see what Windows asks for).
static REPORT_UNKNOWN_IIDS: AtomicU32 = AtomicU32::new(8);

/// Creates an APO. `outer` is null or the aggregating object.
///
/// # Safety
/// `riid` and `ppv` must be valid pointers (checked for null).
pub unsafe fn create(outer: *mut c_void, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    let object = Box::new(Object {
        inner: &INNER_VTBL,
        apo: &APO_VTBL,
        rt: &RT_VTBL,
        config: &CONFIG_VTBL,
        sfx: &SFX_VTBL,
        refs: AtomicU32::new(1),
        controlling: std::ptr::null_mut(),
        engine: Engine::new(!outer.is_null()),
    });
    let raw = Box::into_raw(object);
    unsafe {
        (*raw).controlling = if outer.is_null() { raw as *mut c_void } else { outer };
        let this = raw as *mut c_void; // == address of the inner slot
        let hr = inner_query_interface(this, riid, ppv);
        inner_release(this); // drop the creation reference; frees on failure
        hr
    }
}

/// The object an interface pointer belongs to.
#[inline(always)]
unsafe fn obj<'a>(this: *mut c_void, slot: usize) -> &'a Object {
    unsafe { &*((this as *mut *const c_void).sub(slot) as *const Object) }
}

#[inline(always)]
unsafe fn slot_ptr(object: *const Object, slot: usize) -> *mut c_void {
    unsafe { (object as *mut *const c_void).add(slot) as *mut c_void }
}

unsafe fn unknown_vtbl<'a>(unknown: *mut c_void) -> &'a IUnknown_Vtbl {
    unsafe { &**(unknown as *const *const IUnknown_Vtbl) }
}

// ---- Inner (non-delegating) IUnknown ------------------------------------------

unsafe extern "system" fn inner_query_interface(this: *mut c_void, iid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    guard::hresult(|| unsafe {
        if ppv.is_null() || iid.is_null() {
            return E_POINTER;
        }
        *ppv = std::ptr::null_mut();
        let object = this as *const Object;
        let iid = &*iid;
        let slot = if *iid == IUnknown::IID {
            SLOT_INNER
        } else if *iid == IAudioProcessingObject::IID {
            SLOT_APO
        } else if *iid == IAudioProcessingObjectRT::IID {
            SLOT_RT
        } else if *iid == IAudioProcessingObjectConfiguration::IID {
            SLOT_CONFIG
        } else if *iid == IAudioSystemEffects::IID {
            SLOT_SFX
        } else {
            if log::take_one(&REPORT_UNKNOWN_IIDS) {
                log::debug(&format!("QueryInterface for unsupported {iid:?}: E_NOINTERFACE"));
            }
            return E_NOINTERFACE;
        };
        let p = slot_ptr(object, slot);
        // AddRef through the interface itself: the inner unknown counts
        // locally, every other interface forwards to the controlling unknown.
        (unknown_vtbl(p).AddRef)(p);
        *ppv = p;
        S_OK
    })
}

unsafe extern "system" fn inner_add_ref(this: *mut c_void) -> u32 {
    unsafe { obj(this, SLOT_INNER).refs.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn inner_release(this: *mut c_void) -> u32 {
    unsafe {
        let left = obj(this, SLOT_INNER).refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            drop(Box::from_raw(this as *mut Object));
        }
        left
    }
}

static INNER_VTBL: IUnknown_Vtbl =
    IUnknown_Vtbl { QueryInterface: inner_query_interface, AddRef: inner_add_ref, Release: inner_release };

// ---- Delegating IUnknown (shared by every other interface) ---------------------

unsafe extern "system" fn delegate_query_interface<const SLOT: usize>(
    this: *mut c_void,
    iid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe {
        let c = obj(this, SLOT).controlling;
        (unknown_vtbl(c).QueryInterface)(c, iid, ppv)
    }
}

unsafe extern "system" fn delegate_add_ref<const SLOT: usize>(this: *mut c_void) -> u32 {
    unsafe {
        let c = obj(this, SLOT).controlling;
        (unknown_vtbl(c).AddRef)(c)
    }
}

unsafe extern "system" fn delegate_release<const SLOT: usize>(this: *mut c_void) -> u32 {
    unsafe {
        let c = obj(this, SLOT).controlling;
        (unknown_vtbl(c).Release)(c)
    }
}

const fn delegating<const SLOT: usize>() -> IUnknown_Vtbl {
    IUnknown_Vtbl {
        QueryInterface: delegate_query_interface::<SLOT>,
        AddRef: delegate_add_ref::<SLOT>,
        Release: delegate_release::<SLOT>,
    }
}

fn hr(r: windows_core::Result<()>) -> HRESULT {
    match r {
        Ok(()) => S_OK,
        Err(e) => e.code(),
    }
}

// ---- IAudioProcessingObject ------------------------------------------------------

unsafe extern "system" fn apo_reset(_this: *mut c_void) -> HRESULT {
    S_OK
}

unsafe extern "system" fn apo_get_latency(_this: *mut c_void, latency: *mut i64) -> HRESULT {
    if latency.is_null() {
        return E_POINTER;
    }
    unsafe { *latency = 0 };
    S_OK
}

unsafe extern "system" fn apo_get_registration_properties(this: *mut c_void, out: *mut *mut APO_REG_PROPERTIES) -> HRESULT {
    guard::hresult(|| unsafe {
        if out.is_null() {
            return E_POINTER;
        }
        *out = std::ptr::null_mut();
        match obj(this, SLOT_APO).engine.registration_properties() {
            Ok(p) => {
                *out = p;
                S_OK
            }
            Err(e) => e.code(),
        }
    })
}

unsafe extern "system" fn apo_initialize(this: *mut c_void, size: u32, data: *const u8) -> HRESULT {
    guard::hresult(|| unsafe { hr(obj(this, SLOT_APO).engine.initialize(size, data)) })
}

unsafe fn format_query(this: *mut c_void, opposite: *mut c_void, requested: *mut c_void, out: *mut *mut c_void) -> HRESULT {
    guard::hresult(|| unsafe {
        if out.is_null() {
            return E_POINTER;
        }
        *out = std::ptr::null_mut();
        let opposite = IAudioMediaType::from_raw_borrowed(&opposite);
        let requested = IAudioMediaType::from_raw_borrowed(&requested);
        match obj(this, SLOT_APO).engine.format_supported(opposite, requested) {
            Ok(t) => {
                *out = t.into_raw();
                S_OK
            }
            Err(e) => e.code(),
        }
    })
}

unsafe extern "system" fn apo_is_input_format_supported(
    this: *mut c_void,
    opposite: *mut c_void,
    requested: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe { format_query(this, opposite, requested, out) }
}

unsafe extern "system" fn apo_is_output_format_supported(
    this: *mut c_void,
    opposite: *mut c_void,
    requested: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe { format_query(this, opposite, requested, out) }
}

unsafe extern "system" fn apo_get_input_channel_count(this: *mut c_void, count: *mut u32) -> HRESULT {
    if count.is_null() {
        return E_POINTER;
    }
    unsafe { *count = obj(this, SLOT_APO).engine.channel_count() };
    S_OK
}

static APO_VTBL: IAudioProcessingObject_Vtbl = IAudioProcessingObject_Vtbl {
    base__: delegating::<SLOT_APO>(),
    Reset: apo_reset,
    GetLatency: apo_get_latency,
    GetRegistrationProperties: apo_get_registration_properties,
    Initialize: apo_initialize,
    IsInputFormatSupported: apo_is_input_format_supported,
    IsOutputFormatSupported: apo_is_output_format_supported,
    GetInputChannelCount: apo_get_input_channel_count,
};

// ---- IAudioProcessingObjectRT (real-time) ----------------------------------------

unsafe extern "system" fn rt_process(
    this: *mut c_void,
    num_in: u32,
    inputs: *const *const APO_CONNECTION_PROPERTY,
    num_out: u32,
    outputs: *mut *mut APO_CONNECTION_PROPERTY,
) {
    guard::value((), || unsafe { obj(this, SLOT_RT).engine.process(num_in, inputs, num_out, outputs) });
}

unsafe extern "system" fn rt_calc_input_frames(_this: *mut c_void, output_frames: u32) -> u32 {
    output_frames
}

unsafe extern "system" fn rt_calc_output_frames(_this: *mut c_void, input_frames: u32) -> u32 {
    input_frames
}

static RT_VTBL: IAudioProcessingObjectRT_Vtbl = IAudioProcessingObjectRT_Vtbl {
    base__: delegating::<SLOT_RT>(),
    APOProcess: rt_process,
    CalcInputFrames: rt_calc_input_frames,
    CalcOutputFrames: rt_calc_output_frames,
};

// ---- IAudioProcessingObjectConfiguration ------------------------------------------

unsafe extern "system" fn config_lock(
    this: *mut c_void,
    num_in: u32,
    inputs: *const *const APO_CONNECTION_DESCRIPTOR,
    num_out: u32,
    outputs: *const *const APO_CONNECTION_DESCRIPTOR,
) -> HRESULT {
    guard::hresult(|| unsafe { hr(obj(this, SLOT_CONFIG).engine.lock(num_in, inputs, num_out, outputs)) })
}

unsafe extern "system" fn config_unlock(this: *mut c_void) -> HRESULT {
    guard::hresult(|| unsafe { hr(obj(this, SLOT_CONFIG).engine.unlock()) })
}

static CONFIG_VTBL: IAudioProcessingObjectConfiguration_Vtbl = IAudioProcessingObjectConfiguration_Vtbl {
    base__: delegating::<SLOT_CONFIG>(),
    LockForProcess: config_lock,
    UnlockForProcess: config_unlock,
};

// ---- IAudioSystemEffects (marker interface, no methods) ------------------------------

static SFX_VTBL: IAudioSystemEffects_Vtbl = IAudioSystemEffects_Vtbl { base__: delegating::<SLOT_SFX>() };
