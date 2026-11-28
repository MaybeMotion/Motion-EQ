//! The app's link to the MotionEQ engine running inside Windows audio.
//!
//! * Settings go into the live file the instant they change (it's shared
//!   memory: no disk write per change). Windows writes the file back to disk
//!   lazily; we also flush it a second after the last change, so dragging a
//!   slider never hammers the disk.
//! * A background thread checks device and engine status every 1.5 s
//!   (registry reads and the default device: all cheap, no admin needed).
//! * The engine's feedback (heartbeat, format, peaks) drives the meter and
//!   the "clipping caught" indicator.

use motioneq_dsp::EqSettings;
use motioneq_ipc::live::LiveFile;
use motioneq_ipc::status::{self, Device, DeviceEngine};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// Filled once the first check has run.
    pub checked: bool,
    pub device: Option<Device>,
    /// The engine DLL is registered with Windows.
    pub registered: bool,
    /// MotionEQ is in the default device's effect slot.
    pub on_device: bool,
    /// The engine is processing audio on the default device.
    pub active: bool,
    /// Windows' "Audio enhancements" is off for the default device.
    pub enhancements_off: bool,
    /// Every active playback device, with MotionEQ's state on it.
    pub devices: Vec<DeviceInfo>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub device: status::PlaybackDevice,
    pub installed: bool,
    pub active: bool,
    /// Another effect in the slot MotionEQ uses (e.g. "EqualizerAPO").
    pub held_by: Option<String>,
}

/// What the engine reported since the last frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct Live {
    /// Audio is flowing through the engine right now.
    pub flowing: bool,
    pub sample_rate: u32,
    pub channels: u32,
    /// Highest output level since last frame (1.0 = 0 dBFS, before protection).
    pub peak: f32,
    /// Something would have clipped and the limiter caught it.
    pub clipped: bool,
}

pub struct Engine {
    live: Option<LiveFile>,
    pub live_error: Option<String>,
    next_open_try: f64,
    status: Arc<Mutex<Status>>,
    /// Settings the app wants the engine to run.
    wanted: Option<EqSettings>,
    /// Settings last written to the live file.
    sent: Option<EqSettings>,
    /// Each device's own settings (by "{guid}"), and what was last sent.
    wanted_devices: std::collections::HashMap<String, EqSettings>,
    sent_devices: std::collections::HashMap<String, EqSettings>,
    flush_at: Option<f64>,
    last_heartbeat: u32,
    last_beat_at: f64,
}

impl Engine {
    pub fn start(ctx: &eframe::egui::Context) -> Self {
        let status = Arc::new(Mutex::new(Status::default()));
        {
            let status = status.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || loop {
                let device = status::default_device();
                let devices = status::playback_devices()
                    .into_iter()
                    .map(|d| DeviceInfo {
                        installed: status::device_engine(&d.guid) == DeviceEngine::Installed,
                        active: status::engine_active(&d.guid),
                        held_by: status::slot_holder(&d.guid),
                        device: d,
                    })
                    .collect();
                let fresh = Status {
                    checked: true,
                    registered: status::engine_registered(),
                    on_device: device.as_ref().is_some_and(|d| status::device_engine(&d.guid) == DeviceEngine::Installed),
                    active: device.as_ref().is_some_and(|d| status::engine_active(&d.guid)),
                    enhancements_off: device.as_ref().is_some_and(|d| status::enhancements_disabled(&d.guid)),
                    device,
                    devices,
                };
                let changed = {
                    let mut s = status.lock().unwrap_or_else(|e| e.into_inner());
                    let changed = *s != fresh;
                    *s = fresh;
                    changed
                };
                if changed {
                    ctx.request_repaint();
                }
                std::thread::sleep(Duration::from_millis(1000));
            });
        }
        let mut engine = Engine {
            live: None,
            live_error: None,
            next_open_try: 0.0,
            status,
            wanted: None,
            sent: None,
            wanted_devices: Default::default(),
            sent_devices: Default::default(),
            flush_at: None,
            last_heartbeat: 0,
            last_beat_at: f64::NEG_INFINITY,
        };
        engine.try_open(0.0);
        engine
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn connected(&self) -> bool {
        self.live.is_some()
    }

    fn try_open(&mut self, now: f64) {
        if self.live.is_some() || now < self.next_open_try {
            return;
        }
        match LiveFile::open(true) {
            Ok(l) => {
                self.live = Some(l);
                self.live_error = None;
                // Send everything to the new file.
                self.sent = None;
                self.sent_devices.clear();
            }
            Err(e) => {
                self.live_error = Some(e);
                self.next_open_try = now + 3.0;
            }
        }
    }

    /// The settings the engine should run. Sent at once if they changed.
    pub fn set(&mut self, settings: EqSettings, now: f64) {
        self.wanted = Some(settings);
        self.send(now);
    }

    /// A device's own settings: the engine uses them on that device even
    /// when MotionEQ isn't running. `devices` replaces the whole set; devices
    /// not in it fall back to the shared settings.
    pub fn set_devices(&mut self, devices: std::collections::HashMap<String, EqSettings>, now: f64) {
        if devices != self.wanted_devices {
            self.wanted_devices = devices;
            if let Some(live) = &self.live {
                let keep: Vec<String> = self.wanted_devices.keys().cloned().collect();
                live.release_slots_except(&keep);
            }
            self.sent_devices.retain(|k, _| self.wanted_devices.contains_key(k));
            self.send(now);
        }
    }

    fn send(&mut self, now: f64) {
        let Some(live) = &self.live else { return };
        if let Some(wanted) = &self.wanted {
            if self.sent.as_ref() != Some(wanted) {
                live.publish(0, wanted);
                self.sent = Some(*wanted);
                self.flush_at = Some(now + 1.0);
            }
        }
        for (guid, settings) in &self.wanted_devices {
            if self.sent_devices.get(guid) != Some(settings) {
                if let Some(slot) = live.assign_slot(guid) {
                    live.publish(slot, settings);
                    self.sent_devices.insert(guid.clone(), *settings);
                    self.flush_at = Some(now + 1.0);
                }
            }
        }
    }

    /// Call every frame. Returns what the engine reported.
    pub fn tick(&mut self, now: f64) -> Live {
        self.try_open(now);
        self.send(now);
        if let (Some(at), Some(live)) = (self.flush_at, &self.live) {
            if now >= at {
                live.flush();
                self.flush_at = None;
            }
        }

        let mut out = Live::default();
        let Some(live) = &self.live else { return out };
        let Some(device) = self.status().device else { return out };
        let Some(fb) = live.find_feedback(&device.guid).and_then(|i| live.feedback(i)) else { return out };
        let beat = fb.heartbeat.load(Ordering::Relaxed);
        if beat != self.last_heartbeat {
            self.last_heartbeat = beat;
            self.last_beat_at = now;
        }
        out.flowing = now - self.last_beat_at < 0.5;
        out.sample_rate = fb.sample_rate.load(Ordering::Relaxed);
        out.channels = fb.channels.load(Ordering::Relaxed);
        out.peak = fb.peak_milli.swap(0, Ordering::Relaxed) as f32 / 1000.0;
        out.clipped = fb.over_frames.swap(0, Ordering::Relaxed) > 0;
        out
    }

    /// Writes any pending change to disk (on exit).
    pub fn flush_now(&mut self) {
        if let Some(live) = &self.live {
            live.flush();
        }
        self.flush_at = None;
    }

    /// When the next timed job (a flush) is due, for scheduling a repaint.
    pub fn next_due(&self) -> Option<f64> {
        self.flush_at.or((self.live.is_none()).then_some(self.next_open_try))
    }
}
