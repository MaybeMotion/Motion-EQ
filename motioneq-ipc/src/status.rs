//! Device and engine status for the app (no administrator rights needed:
//! everything here only reads).

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED};
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ};
use windows::Win32::System::Threading::{OpenEventW, SYNCHRONIZATION_SYNCHRONIZE};
use windows_core::{HSTRING, PCWSTR};

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// "{guid}", lowercase.
    pub guid: String,
    pub name: String,
}

/// Where MotionEQ stands on a device.
#[derive(Clone, Debug, PartialEq)]
pub enum DeviceEngine {
    /// MotionEQ is in the device's effect slot.
    Installed,
    /// Not installed (the slot is free, or held by another effect).
    NotInstalled,
}

/// The current default playback device. Call from any thread; COM is set up
/// for it as needed.
pub fn default_device() -> Option<Device> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED).ok();
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let dev = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let id = device_id(&dev)?;
        Some(Device { guid: crate::endpoint_guid(&id)?, name: friendly_name(&dev).unwrap_or_else(|| "Playback device".into()) })
    }
}

/// A playback device with its full Windows ID (needed to make it the default).
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackDevice {
    /// e.g. `{0.0.0.00000000}.{guid}`.
    pub id: String,
    pub guid: String,
    pub name: String,
    pub is_default: bool,
}

/// Active playback devices, by name.
pub fn playback_devices() -> Vec<PlaybackDevice> {
    use windows::Win32::Media::Audio::DEVICE_STATE_ACTIVE;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED).ok();
        let Ok(enumerator) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return Vec::new();
        };
        let default_id = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok().and_then(|d| device_id(&d));
        let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else { return Vec::new() };
        let count = collection.GetCount().unwrap_or(0);
        let mut out = Vec::new();
        for i in 0..count {
            let Ok(dev) = collection.Item(i) else { continue };
            let Some(id) = device_id(&dev) else { continue };
            let Some(guid) = crate::endpoint_guid(&id) else { continue };
            out.push(PlaybackDevice {
                is_default: default_id.as_deref() == Some(id.as_str()),
                name: friendly_name(&dev).unwrap_or_else(|| "Playback device".into()),
                id,
                guid,
            });
        }
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        out
    }
}

/// The friendly name of whatever other effect holds a device's endpoint
/// slot (e.g. "EqualizerAPO"), if any.
pub fn slot_holder(guid: &str) -> Option<String> {
    let key = format!(r"{}\{guid}\FxProperties", crate::RENDER_KEY);
    let ours = crate::APO_CLSID.to_ascii_lowercase();
    let clsid = reg_string(&key, crate::PKEY_FX_ENDPOINT)?.trim().to_string();
    if clsid.is_empty() || clsid.to_ascii_lowercase().contains(&ours) {
        return None;
    }
    let name = reg_string(&format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{clsid}"), "FriendlyName");
    Some(name.unwrap_or(clsid))
}

/// The engine DLL is registered with Windows.
pub fn engine_registered() -> bool {
    reg_string(&format!(r"SOFTWARE\Classes\CLSID\{}\InprocServer32", crate::APO_CLSID), "").is_some()
}

/// Whether MotionEQ is in this device's effect slot.
pub fn device_engine(guid: &str) -> DeviceEngine {
    let key = format!(r"{}\{guid}\FxProperties", crate::RENDER_KEY);
    let ours = crate::APO_CLSID.to_ascii_lowercase();
    let has = |name: &str| reg_string(&key, name).map(|v| v.to_ascii_lowercase().contains(&ours)).unwrap_or(false);
    if has(crate::PKEY_FX_ENDPOINT) || has(crate::PKEY_COMPOSITE_FX_ENDPOINT) {
        DeviceEngine::Installed
    } else {
        DeviceEngine::NotInstalled
    }
}

/// Windows' "Audio enhancements" switch is off for the device (no effects run).
pub fn enhancements_disabled(guid: &str) -> bool {
    let key = HSTRING::from(format!(r"{}\{guid}\Properties", crate::RENDER_KEY));
    let name = HSTRING::from(crate::PKEY_DISABLE_SYSFX);
    let mut value = 0u32;
    let mut size = 4u32;
    let ok = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, &key, &name, RRF_RT_REG_DWORD, None, Some(&mut value as *mut u32 as *mut _), Some(&mut size))
    };
    ok.is_ok() && value != 0
}

/// The engine is processing audio on the device right now.
pub fn engine_active(guid: &str) -> bool {
    [true, false].iter().any(|&global| {
        let name = HSTRING::from(crate::active_marker_name(global, guid));
        match unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, &name) } {
            Ok(h) => {
                unsafe {
                    let _ = CloseHandle(h);
                }
                true
            }
            Err(e) => e.code() == ERROR_ACCESS_DENIED.to_hresult(),
        }
    })
}

fn reg_string(key: &str, name: &str) -> Option<String> {
    let key = HSTRING::from(key);
    let name_h = HSTRING::from(name);
    let value_name = if name.is_empty() { PCWSTR::null() } else { PCWSTR(name_h.as_ptr()) };
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_MULTI_SZ;
    let ok = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &key, value_name, flags, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)) };
    if ok.is_err() {
        return None;
    }
    let len = (size as usize / 2).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]).trim_end_matches('\0').replace('\0', " "))
}

fn device_id(dev: &IMMDevice) -> Option<String> {
    unsafe {
        let p = dev.GetId().ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn friendly_name(dev: &IMMDevice) -> Option<String> {
    unsafe {
        let store = dev.OpenPropertyStore(STGM_READ).ok()?;
        let mut v = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let p = PropVariantToStringAlloc(&v).ok();
        let _ = PropVariantClear(&mut v);
        let p = p?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}
