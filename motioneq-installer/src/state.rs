//! Backups of each device's original settings, the install record, and the
//! emergency restore file.

use crate::registry::{self, RawValue};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// A device's FxProperties exactly as they were before MotionEQ touched them.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceBackup {
    pub format: u32,
    pub guid: String,
    pub name: String,
    pub created: String,
    /// Every value of the key at backup time.
    pub fx_properties: Vec<RawValue>,
    /// The values MotionEQ wrote (and so must restore).
    pub changed: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct InstallState {
    pub format: u32,
    pub dll: String,
    pub devices: Vec<InstalledDevice>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InstalledDevice {
    pub guid: String,
    pub name: String,
    pub installed: String,
}

pub fn backup_path(guid: &str) -> PathBuf {
    PathBuf::from(motioneq_ipc::BACKUP_DIR).join(format!("{guid}.json"))
}

pub fn load_backup(guid: &str) -> Option<DeviceBackup> {
    let text = std::fs::read_to_string(backup_path(guid)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Saves a backup. An older backup for the same device is moved into
/// backup\history first, never overwritten.
pub fn save_backup(b: &DeviceBackup) -> Result<(), String> {
    let path = backup_path(&b.guid);
    if path.exists() {
        retire_backup(&b.guid);
    }
    let text = serde_json::to_string_pretty(b).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| format!("can't write backup {}: {e}", path.display()))
}

/// Moves a backup into backup\history (after a successful restore).
pub fn retire_backup(guid: &str) {
    let path = backup_path(guid);
    let history = PathBuf::from(motioneq_ipc::BACKUP_DIR).join("history");
    let _ = std::fs::create_dir_all(&history);
    let stamp = crate::system::now_stamp().replace([':', ' '], "-");
    let _ = std::fs::rename(&path, history.join(format!("{guid}-{stamp}.json")));
}

pub fn load_state() -> InstallState {
    std::fs::read_to_string(motioneq_ipc::STATE_FILE)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_state(s: &InstallState) -> Result<(), String> {
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(motioneq_ipc::STATE_FILE, text).map_err(|e| format!("can't write install record: {e}"))
}

/// Rewrites MotionEQ-Emergency-Restore.reg: undoes MotionEQ on every device
/// it is installed on and unregisters it. Double-clicking it works even in
/// Safe Mode, without MotionEQ itself.
pub fn write_emergency_file(state: &InstallState) -> Result<PathBuf, String> {
    let mut body = String::from(
        "; MotionEQ emergency restore.\r\n\
         ; Double-click this file (or run: reg import <this file>) as an administrator,\r\n\
         ; then restart Windows. It puts every playback device's effect settings back\r\n\
         ; the way they were before MotionEQ and unregisters the MotionEQ APO.\r\n\r\n",
    );
    for d in &state.devices {
        if let Some(b) = load_backup(&d.guid) {
            body.push_str(&format!("; {}\r\n", d.name));
            body.push_str(&registry::reg_restore_section(&d.guid, &b.fx_properties, &b.changed));
        }
    }
    body.push_str(&registry::reg_unregister_section());
    let path = PathBuf::from(motioneq_ipc::EMERGENCY_REG_FILE);
    registry::write_reg_file(&path, &body).map_err(|e| format!("can't write {}: {e}", path.display()))?;
    Ok(path)
}
