//! Shared between the MotionEQ app, the APO DLL and the installer:
//! identifiers and paths, the live settings block ([`live`]), and (with the
//! `status` feature) device and engine status for the app.

pub mod live;
#[cfg(feature = "status")]
pub mod status;

/// The engine's settings type (from motioneq-dsp).
pub use motioneq_dsp::EqSettings as Settings;

/// COM class ID of the MotionEQ APO. Never change it: registry entries on
/// every device point at this value.
pub const APO_CLSID: &str = "{A79D7325-26C8-4EE9-9055-41A977AF1180}";
/// The same value as a number, for code that needs a GUID.
pub const APO_CLSID_U128: u128 = 0xA79D7325_26C8_4EE9_9055_41A977AF1180;

/// Name shown in Windows' APO registration.
pub const APO_FRIENDLY_NAME: &str = "MotionEQ";
pub const APO_COPYRIGHT: &str = "MotionEQ, part of the Motion suite";

/// The APO's version as registered with the audio engine.
pub const APO_MAJOR_VERSION: u32 = 0;
pub const APO_MINOR_VERSION: u32 = 7;

/// Windows Event Log source the APO reports under (Application log).
pub const EVENT_SOURCE: &str = "MotionEQ";
/// Registry key that registers that source.
pub const EVENT_SOURCE_KEY: &str = r"SYSTEM\CurrentControlSet\Services\EventLog\Application\MotionEQ";

/// Where the elevated installer puts the APO DLL. It must be outside the
/// user profile, because the audio engine (LOCAL SERVICE) cannot read
/// anything under C:\Users.
pub const PROGRAM_DIR: &str = r"C:\Program Files\MotionEQ";
pub const APO_DLL_NAME: &str = "MotionEQ.Apo.dll";
/// What `cargo build` calls the DLL.
pub const BUILT_DLL_NAME: &str = "motioneq_apo.dll";

/// Machine-wide data readable by the audio engine: backups, install state,
/// logs (and in Stage 4 the saved engine presets).
pub const DATA_DIR: &str = r"C:\ProgramData\MotionEQ";
pub const BACKUP_DIR: &str = r"C:\ProgramData\MotionEQ\backup";
pub const LOG_DIR: &str = r"C:\ProgramData\MotionEQ\logs";
pub const STATE_FILE: &str = r"C:\ProgramData\MotionEQ\installed.json";
/// Engine settings the audio engine reads when a stream starts. Readable by
/// the audio engine (LOCAL SERVICE) and writable by signed-in users, so the
/// app can change it without administrator rights.
pub const ENGINE_DIR: &str = r"C:\ProgramData\MotionEQ\engine";
/// Stage 3: the name of a built-in preset ("Bass Boost", "Flat", ...) or
/// "off". Read at the start of every stream; missing = `DEFAULT_PRESET`.
/// Stage 4 replaces this with live shared memory plus a saved snapshot.
pub const PRESET_FILE: &str = r"C:\ProgramData\MotionEQ\engine\preset.txt";
/// What the engine uses when there's neither a live file nor a preset file.
pub const DEFAULT_PRESET: &str = "Flat";
/// The live settings block (see [`live`]).
pub const LIVE_FILE: &str = r"C:\ProgramData\MotionEQ\engine\live.bin";
pub const APO_LOG_FILE: &str = r"C:\ProgramData\MotionEQ\logs\apo.log";
/// Double-click in an emergency (works in Safe Mode) to take MotionEQ off
/// every device and unregister it.
pub const EMERGENCY_REG_FILE: &str = r"C:\ProgramData\MotionEQ\backup\MotionEQ-Emergency-Restore.reg";

/// Registry path of the playback endpoints (under HKLM).
pub const RENDER_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render";

/// Endpoint-effect (EFX) slot: `PKEY_FX_EndpointEffectClsid`, single CLSID
/// string. Windows 8.1 and later (Microsoft Learn).
pub const PKEY_FX_ENDPOINT: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7";
/// Composite EFX slot: `PKEY_CompositeFX_EndpointEffectClsid`, a multi-string
/// of CLSIDs. Windows 10 1803 and later (Microsoft Learn).
pub const PKEY_COMPOSITE_FX_ENDPOINT: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},15";
/// "Audio enhancements" switch in the endpoint's `Properties` key
/// (`PKEY_AudioEndpoint_Disable_SysFx`): 1 = enhancements off, so no APO runs.
pub const PKEY_DISABLE_SYSFX: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";

/// Name of the "engine running on this device" marker the APO holds open
/// while audio flows. `endpoint` is the device GUID with braces, lowercase.
pub fn active_marker_name(global: bool, endpoint: &str) -> String {
    format!(
        "{}\\MotionEQ.Active.{}",
        if global { "Global" } else { "Local" },
        endpoint.to_ascii_lowercase()
    )
}

/// Extracts the `{guid}` part of an MMDevice ID such as
/// `{0.0.0.00000000}.{2e852a03-f4c6-4848-91f1-6fb8b0a6e523}`.
pub fn endpoint_guid(device_id: &str) -> Option<String> {
    let start = device_id.rfind(".{")? + 1;
    let guid = &device_id[start..];
    (guid.len() == 38 && guid.ends_with('}')).then(|| guid.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clsid_forms_agree() {
        let hex: String = APO_CLSID.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        assert_eq!(u128::from_str_radix(&hex, 16).unwrap(), APO_CLSID_U128);
    }

    #[test]
    fn endpoint_guid_parses() {
        assert_eq!(
            endpoint_guid("{0.0.0.00000000}.{2E852A03-f4c6-4848-91f1-6fb8b0a6e523}").as_deref(),
            Some("{2e852a03-f4c6-4848-91f1-6fb8b0a6e523}")
        );
        assert_eq!(endpoint_guid("garbage"), None);
        assert_eq!(
            active_marker_name(true, "{ABC}"),
            "Global\\MotionEQ.Active.{abc}"
        );
    }
}
