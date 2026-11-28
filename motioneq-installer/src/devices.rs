//! Playback devices, as Windows' audio device API reports them.

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE, DEVICE_STATE_ACTIVE,
    DEVICE_STATE_DISABLED, DEVICE_STATE_UNPLUGGED,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};

#[derive(Clone, Debug)]
pub struct Device {
    /// Full MMDevice ID, e.g. `{0.0.0.00000000}.{guid}` (used by the app
    /// from Stage 4 to match devices).
    #[allow(dead_code)]
    pub id: String,
    /// The `{guid}` part (lowercase): the device's registry key name.
    pub guid: String,
    pub name: String,
    pub state: &'static str,
    pub is_default: bool,
}

pub fn init_com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED).ok();
    }
}

/// Active, disabled and unplugged playback devices: active ones first, then
/// by name. "Not present" ghosts are skipped.
pub fn list() -> Result<Vec<Device>, String> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| format!("audio device API: {e}"))?;
        let default_id = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()
            .and_then(|d| device_id(&d));
        let collection = enumerator
            .EnumAudioEndpoints(
                eRender,
                DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0 | DEVICE_STATE_UNPLUGGED.0),
            )
            .map_err(|e| format!("listing devices: {e}"))?;
        let count = collection.GetCount().map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for i in 0..count {
            let Ok(dev) = collection.Item(i) else { continue };
            let Some(id) = device_id(&dev) else { continue };
            let Some(guid) = motioneq_ipc::endpoint_guid(&id) else { continue };
            let state = dev.GetState().unwrap_or(DEVICE_STATE(0));
            out.push(Device {
                is_default: default_id.as_deref() == Some(id.as_str()),
                name: friendly_name(&dev).unwrap_or_else(|| "(unnamed device)".into()),
                state: state_name(state),
                id,
                guid,
            });
        }
        out.sort_by(|a, b| (a.state != "active").cmp(&(b.state != "active")).then(a.name.cmp(&b.name)));
        Ok(out)
    }
}

/// Finds a device by list number (1-based), "default", or (part of) its GUID.
pub fn pick<'a>(devices: &'a [Device], which: &str) -> Result<&'a Device, String> {
    if which.eq_ignore_ascii_case("default") {
        return devices.iter().find(|d| d.is_default).ok_or_else(|| "no default playback device".into());
    }
    if let Ok(n) = which.parse::<usize>() {
        return devices
            .get(n.wrapping_sub(1))
            .ok_or_else(|| format!("there is no device {n} (run `list` to see the numbers)"));
    }
    let needle = which.trim_matches(|c| c == '{' || c == '}').to_ascii_lowercase();
    let hits: Vec<&Device> = devices.iter().filter(|d| d.guid.contains(&needle)).collect();
    match hits.len() {
        1 => Ok(hits[0]),
        0 => Err(format!("no playback device matches '{which}'")),
        _ => Err(format!("'{which}' matches more than one device; use its number")),
    }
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

fn state_name(state: DEVICE_STATE) -> &'static str {
    match state {
        DEVICE_STATE_ACTIVE => "active",
        DEVICE_STATE_DISABLED => "disabled",
        DEVICE_STATE_UNPLUGGED => "unplugged",
        _ => "not present",
    }
}
