//! Making a playback device Windows' default (tray > Output device).
//!
//! Windows has no documented API for this. Every app that does it (the Sound
//! control panel itself, EarTrumpet, SoundSwitch) uses the long-standing
//! `IPolicyConfig` COM interface, which is what this does. If a future
//! Windows ever changes it, the call simply fails and nothing else is
//! affected.

use std::ffi::c_void;

use windows::core::{Interface, GUID, HRESULT, HSTRING, IUnknown, PCWSTR};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
/// SetDefaultEndpoint's slot in the vtable (3 IUnknown methods + 10 before it).
const SET_DEFAULT_ENDPOINT: usize = 13;

type SetDefaultEndpointFn = unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT;

/// Makes `device_id` (e.g. `{0.0.0.00000000}.{guid}`) the default for
/// everything: console, multimedia and communications.
pub fn set_default_device(device_id: &str) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED).ok();
        let unknown: IUnknown =
            CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL).map_err(|e| format!("Windows' device switcher isn't available: {e}"))?;
        let mut raw: *mut c_void = std::ptr::null_mut();
        unknown.query(&IID_IPOLICY_CONFIG, &mut raw).ok().map_err(|e| format!("Windows' device switcher isn't available: {e}"))?;
        let vtable = *(raw as *const *const usize);
        let set: SetDefaultEndpointFn = std::mem::transmute(*vtable.add(SET_DEFAULT_ENDPOINT));
        let id = HSTRING::from(device_id);
        let mut result = Ok(());
        for role in 0..3 {
            let hr = set(raw, PCWSTR(id.as_ptr()), role);
            if hr.is_err() {
                result = Err(format!("Windows didn't switch the device ({hr:?})"));
            }
        }
        // Release the extra reference from query.
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vtable.add(2));
        release(raw);
        result
    }
}
