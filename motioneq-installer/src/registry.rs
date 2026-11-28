//! Registry work: device FX settings, the APO's COM registration, and
//! .reg files for manual recovery.
//!
//! Permissions: on this PC (Windows 11 25H2) Administrators already have
//! "Set Value" on every endpoint's FxProperties key, so MotionEQ never takes
//! ownership of, or changes permissions on, any system key.

use motioneq_ipc::{APO_CLSID, PKEY_COMPOSITE_FX_ENDPOINT, PKEY_DISABLE_SYSFX, PKEY_FX_ENDPOINT, RENDER_KEY};
use serde::{Deserialize, Serialize};
use std::io;
use winreg::enums::*;
use winreg::{RegKey, RegValue};

/// One registry value, stored exactly (type + raw bytes) so it can be put
/// back byte for byte.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RawValue {
    pub name: String,
    pub kind: u32,
    pub data_hex: String,
}

impl RawValue {
    fn from_reg(name: String, v: &RegValue) -> Self {
        RawValue { name, kind: v.vtype.clone() as u32, data_hex: to_hex(&v.bytes) }
    }

    pub fn bytes(&self) -> Vec<u8> {
        from_hex(&self.data_hex)
    }

    fn to_reg(&self) -> RegValue {
        RegValue { bytes: self.bytes().into(), vtype: reg_type(self.kind) }
    }

    /// Readable text for REG_SZ / REG_MULTI_SZ values.
    pub fn text(&self) -> Option<String> {
        match self.kind {
            1 | 2 | 7 => {
                let b = self.bytes();
                let words: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                let s = String::from_utf16_lossy(&words);
                Some(s.trim_end_matches('\0').replace('\0', " | "))
            }
            _ => None,
        }
    }
}

pub fn hklm() -> RegKey {
    RegKey::predef(HKEY_LOCAL_MACHINE)
}

pub fn fx_path(guid: &str) -> String {
    format!(r"{RENDER_KEY}\{guid}\FxProperties")
}

fn props_path(guid: &str) -> String {
    format!(r"{RENDER_KEY}\{guid}\Properties")
}

/// Every value of a device's FxProperties key (`None` if it has none).
pub fn read_fx(guid: &str) -> io::Result<Option<Vec<RawValue>>> {
    let key = match hklm().open_subkey_with_flags(fx_path(guid), KEY_READ) {
        Ok(k) => k,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut values = Vec::new();
    for item in key.enum_values() {
        let (name, v) = item?;
        values.push(RawValue::from_reg(name, &v));
    }
    values.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Some(values))
}

pub fn find<'a>(values: &'a [RawValue], name: &str) -> Option<&'a RawValue> {
    values.iter().find(|v| v.name.eq_ignore_ascii_case(name))
}

/// True when Windows' "Audio enhancements" switch is off for the device,
/// which stops every APO (MotionEQ included) from loading on it.
pub fn enhancements_disabled(guid: &str) -> bool {
    let Ok(key) = hklm().open_subkey_with_flags(props_path(guid), KEY_READ) else { return false };
    match key.get_raw_value(PKEY_DISABLE_SYSFX) {
        Ok(v) => v.bytes.iter().take(4).any(|b| *b != 0),
        Err(_) => false,
    }
}

/// `DisableProtectedAudioDG` under HKLM\...\CurrentVersion\Audio. Microsoft
/// documents it only as a test key; when it is 1, the audio engine runs
/// unprotected and loads unsigned effects. `None` = not set.
pub fn protected_audio_disabled() -> Option<bool> {
    let key = hklm()
        .open_subkey_with_flags(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Audio", KEY_READ)
        .ok()?;
    key.get_value::<u32, _>("DisableProtectedAudioDG").ok().map(|v| v != 0)
}

/// Install folder of Equalizer APO, if present (reported, never touched).
pub fn equalizer_apo_path() -> Option<String> {
    hklm()
        .open_subkey_with_flags(r"SOFTWARE\EqualizerAPO", KEY_READ)
        .ok()?
        .get_value::<String, _>("InstallPath")
        .ok()
}

/// What installing on a device would do.
#[derive(Clone, Debug, PartialEq)]
pub enum Plan {
    /// Write MotionEQ into the empty endpoint-effect slot.
    WriteEndpointSlot,
    /// Swap another endpoint effect out for MotionEQ (only with --replace).
    /// The original is backed up and put back on uninstall.
    ReplaceEndpointSlot { clsid: String, name: String },
    /// MotionEQ is already there.
    AlreadyInstalled,
    /// Not supported in Stage 2 (reason shown to the user).
    Blocked(String),
}

pub fn plan(values: Option<&[RawValue]>, allow_replace: bool) -> Plan {
    let Some(values) = values else {
        return Plan::Blocked("the device has no FxProperties key (no effect support); not supported yet".into());
    };
    let ours = APO_CLSID.to_ascii_lowercase();
    if let Some(v) = find(values, PKEY_COMPOSITE_FX_ENDPOINT) {
        let text = v.text().unwrap_or_default().to_ascii_lowercase();
        if text.contains(&ours) {
            return Plan::AlreadyInstalled;
        }
        return Plan::Blocked(format!(
            "its driver uses a composite endpoint-effect list ({}); chaining with it comes in a later stage",
            v.text().unwrap_or_default()
        ));
    }
    if let Some(v) = find(values, PKEY_FX_ENDPOINT) {
        let text = v.text().unwrap_or_default();
        if text.to_ascii_lowercase().contains(&ours) {
            return Plan::AlreadyInstalled;
        }
        let clsid = text.trim().to_string();
        let name = apo_name(&clsid).unwrap_or_else(|| "unknown effect".into());
        if allow_replace {
            return Plan::ReplaceEndpointSlot { clsid, name };
        }
        return Plan::Blocked(format!(
            "its endpoint-effect slot holds {name} ({clsid}). Add --replace to swap it for MotionEQ \
             (backed up, and put back when you uninstall MotionEQ)"
        ));
    }
    Plan::WriteEndpointSlot
}

/// Writes MotionEQ's CLSID into the endpoint-effect slot.
pub fn write_endpoint_slot(guid: &str) -> io::Result<()> {
    let key = hklm().open_subkey_with_flags(fx_path(guid), KEY_READ | KEY_SET_VALUE)?;
    key.set_value(PKEY_FX_ENDPOINT, &APO_CLSID.to_string())
}

/// Puts the values MotionEQ changed back the way they were: restores the
/// original, or deletes the value if there was none. Values MotionEQ never
/// touched are left alone, so later driver updates are kept.
pub fn restore_values(guid: &str, original: &[RawValue], changed: &[String]) -> io::Result<Vec<String>> {
    let key = hklm().open_subkey_with_flags(fx_path(guid), KEY_READ | KEY_SET_VALUE)?;
    let mut notes = Vec::new();
    let ours = APO_CLSID.to_ascii_lowercase();
    for name in changed {
        let current = key.get_raw_value(name).ok();
        if let Some(cur) = &current {
            let now = RawValue::from_reg(name.clone(), cur);
            let still_ours = now.text().map(|t| t.to_ascii_lowercase().contains(&ours)).unwrap_or(false);
            if !still_ours {
                notes.push(format!("{name} was changed by something else since install; left as it is"));
                continue;
            }
        }
        match find(original, name) {
            Some(orig) => key.set_raw_value(name, &orig.to_reg())?,
            None => {
                if current.is_some() {
                    key.delete_value(name)?;
                }
            }
        }
    }
    Ok(notes)
}

/// Friendly name of a registered APO, if Windows knows it.
pub fn apo_name(clsid: &str) -> Option<String> {
    let path = format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{clsid}");
    hklm().open_subkey_with_flags(path, KEY_READ).ok()?.get_value::<String, _>("FriendlyName").ok()
}

const CLSID_KEY: &str = r"SOFTWARE\Classes\CLSID";
const APO_KEY: &str = r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects";

/// Registers the DLL as a COM class and as an APO with the audio engine
/// (what Windows' RegisterAPO does).
pub fn register_apo(dll_path: &str, interface_iid: &str) -> io::Result<()> {
    let root = hklm();
    let (clsid, _) = root.create_subkey(format!(r"{CLSID_KEY}\{APO_CLSID}"))?;
    clsid.set_value("", &"MotionEQ APO")?;
    let (server, _) = clsid.create_subkey("InprocServer32")?;
    server.set_value("", &dll_path.to_string())?;
    server.set_value("ThreadingModel", &"Both")?;

    let (apo, _) = root.create_subkey(format!(r"{APO_KEY}\{APO_CLSID}"))?;
    apo.set_value("FriendlyName", &motioneq_ipc::APO_FRIENDLY_NAME)?;
    apo.set_value("Copyright", &motioneq_ipc::APO_COPYRIGHT)?;
    apo.set_value("MajorVersion", &motioneq_ipc::APO_MAJOR_VERSION)?;
    apo.set_value("MinorVersion", &motioneq_ipc::APO_MINOR_VERSION)?;
    apo.set_value("Flags", &0x0Eu32)?; // APO_FLAG_DEFAULT
    apo.set_value("MinInputConnections", &1u32)?;
    apo.set_value("MaxInputConnections", &1u32)?;
    apo.set_value("MinOutputConnections", &1u32)?;
    apo.set_value("MaxOutputConnections", &1u32)?;
    apo.set_value("MaxInstances", &u32::MAX)?;
    apo.set_value("NumAPOInterfaces", &1u32)?;
    apo.set_value("APOInterface0", &interface_iid.to_string())?;

    // Event Log source for the engine's diagnostics. EventCreate.exe's
    // messages are just "%1", so Event Viewer shows the engine's text as-is.
    let (source, _) = root.create_subkey(motioneq_ipc::EVENT_SOURCE_KEY)?;
    source.set_raw_value(
        "EventMessageFile",
        &RegValue { bytes: wide_z(r"%SystemRoot%\System32\EventCreate.exe").into(), vtype: REG_EXPAND_SZ },
    )?;
    source.set_value("TypesSupported", &7u32)?;
    Ok(())
}

fn wide_z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(|w| w.to_le_bytes()).collect()
}

pub fn unregister_apo() -> io::Result<()> {
    let root = hklm();
    for path in [
        format!(r"{CLSID_KEY}\{APO_CLSID}"),
        format!(r"{APO_KEY}\{APO_CLSID}"),
        motioneq_ipc::EVENT_SOURCE_KEY.to_string(),
    ] {
        match root.delete_subkey_all(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// The DLL path COM would load, if registered.
pub fn registered_dll() -> Option<String> {
    hklm()
        .open_subkey_with_flags(format!(r"{CLSID_KEY}\{APO_CLSID}\InprocServer32"), KEY_READ)
        .ok()?
        .get_value::<String, _>("")
        .ok()
}

/// .reg text that undoes MotionEQ's change on one device. Readable by
/// regedit (double-click), including in Safe Mode.
pub fn reg_restore_section(guid: &str, original: &[RawValue], changed: &[String]) -> String {
    let mut s = format!("[HKEY_LOCAL_MACHINE\\{}]\r\n", fx_path(guid));
    for name in changed {
        match find(original, name) {
            Some(v) => s.push_str(&format!("\"{}\"={}\r\n", escape(name), reg_data(v))),
            None => s.push_str(&format!("\"{}\"=-\r\n", escape(name))),
        }
    }
    s.push_str("\r\n");
    s
}

pub fn reg_unregister_section() -> String {
    format!(
        "[-HKEY_LOCAL_MACHINE\\{CLSID_KEY}\\{APO_CLSID}]\r\n\r\n[-HKEY_LOCAL_MACHINE\\{APO_KEY}\\{APO_CLSID}]\r\n\r\n\
         [-HKEY_LOCAL_MACHINE\\{}]\r\n\r\n",
        motioneq_ipc::EVENT_SOURCE_KEY
    )
}

/// Writes a .reg file (UTF-16 LE with BOM, as regedit expects).
pub fn write_reg_file(path: &std::path::Path, body: &str) -> io::Result<()> {
    let text = format!("Windows Registry Editor Version 5.00\r\n\r\n{body}");
    let mut bytes = vec![0xFF, 0xFE];
    for w in text.encode_utf16() {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    std::fs::write(path, bytes)
}

fn reg_data(v: &RawValue) -> String {
    let bytes = v.bytes();
    match v.kind {
        1 => format!("\"{}\"", escape(v.text().as_deref().unwrap_or(""))),
        4 if bytes.len() == 4 => format!("dword:{:08x}", u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
        3 => format!("hex:{}", comma_hex(&bytes)),
        k => format!("hex({k:x}):{}", comma_hex(&bytes)),
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn comma_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(",")
}

fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn from_hex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).filter_map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()).collect()
}

fn reg_type(kind: u32) -> RegType {
    match kind {
        0 => REG_NONE,
        1 => REG_SZ,
        2 => REG_EXPAND_SZ,
        3 => REG_BINARY,
        4 => REG_DWORD,
        5 => REG_DWORD_BIG_ENDIAN,
        6 => REG_LINK,
        7 => REG_MULTI_SZ,
        8 => REG_RESOURCE_LIST,
        9 => REG_FULL_RESOURCE_DESCRIPTOR,
        10 => REG_RESOURCE_REQUIREMENTS_LIST,
        11 => REG_QWORD,
        _ => REG_BINARY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sz(name: &str, text: &str) -> RawValue {
        let mut bytes = Vec::new();
        for w in text.encode_utf16().chain([0]) {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        RawValue { name: name.into(), kind: 1, data_hex: to_hex(&bytes) }
    }

    #[test]
    fn plans() {
        assert_eq!(plan(Some(&[sz("{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5", "{C9453E73}")]), false), Plan::WriteEndpointSlot);
        assert_eq!(plan(Some(&[sz(PKEY_FX_ENDPOINT, APO_CLSID)]), false), Plan::AlreadyInstalled);
        let other = [sz(PKEY_FX_ENDPOINT, "{EC1CC9CE-FAED-4822-828A-82A81A6F018F}")];
        assert!(matches!(plan(Some(&other), false), Plan::Blocked(_)));
        assert!(matches!(plan(Some(&other), true), Plan::ReplaceEndpointSlot { .. }));
        assert!(matches!(plan(None, true), Plan::Blocked(_)));

        // Uninstall after a replace puts the original effect back.
        let s = reg_restore_section("{g}", &other, &[PKEY_FX_ENDPOINT.into()]);
        assert!(s.contains("=\"{EC1CC9CE-FAED-4822-828A-82A81A6F018F}\""), "{s}");
    }

    #[test]
    fn reg_text() {
        let original = vec![sz(PKEY_FX_ENDPOINT, "{ABC}")];
        let s = reg_restore_section("{g}", &original, &[PKEY_FX_ENDPOINT.into()]);
        assert!(s.contains("\"{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7\"=\"{ABC}\""), "{s}");
        let s = reg_restore_section("{g}", &[], &[PKEY_FX_ENDPOINT.into()]);
        assert!(s.contains("},7\"=-"), "{s}");
        assert_eq!(from_hex(&to_hex(&[0, 1, 254, 255])), vec![0, 1, 254, 255]);
    }
}
