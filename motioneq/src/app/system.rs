//! Living in Windows: per-device EQ that switches with the default device,
//! commands (command line, second launch, tray, hotkeys), the tray menu,
//! global shortcuts, closing to the tray and starting in it.

use super::*;
use crate::commands::Command;
use crate::settings::DeviceProfile;
use crate::tray::{TrayAction, TrayState};

impl EqApp {
    /// Keeps `settings.devices[current]` equal to the EQ being edited.
    pub(super) fn sync_current_device(&mut self) {
        if !self.settings.per_device {
            return;
        }
        if let Some(guid) = self.settings.current_device.clone() {
            let name = self.settings.devices.get(&guid).map(|d| d.name.clone()).unwrap_or_default();
            self.settings.devices.insert(guid, DeviceProfile { name, eq: self.settings.eq.clone() });
        }
    }

    /// Every device's own EQ to its engine slot (on/off and protection are
    /// global, so they come from the current EQ).
    pub(super) fn publish_devices(&mut self, now: f64) {
        let mut map = std::collections::HashMap::new();
        if self.settings.per_device {
            for (guid, p) in &self.settings.devices {
                let mut eq = if Some(guid) == self.settings.current_device.as_ref() { self.settings.eq.clone() } else { p.eq.clone() };
                eq.bypass = self.settings.eq.bypass;
                eq.limiter = self.settings.eq.limiter;
                map.insert(guid.clone(), eq.to_engine());
            }
        }
        self.engine.set_devices(map, now);
    }

    /// The default playback device changed: switch to its EQ.
    pub(super) fn follow_device(&mut self, status: &Status, now: f64) {
        let Some(dev) = &status.device else { return };
        if self.settings.current_device.as_deref() == Some(dev.guid.as_str()) {
            // Keep the stored name fresh.
            if let Some(p) = self.settings.devices.get_mut(&dev.guid) {
                if p.name != dev.name {
                    p.name = dev.name.clone();
                }
            }
            return;
        }
        let first = self.settings.current_device.is_none();
        if self.settings.per_device {
            self.sync_current_device();
            if let Some(p) = self.settings.devices.get(&dev.guid) {
                let (bypass, limiter) = (self.settings.eq.bypass, self.settings.eq.limiter);
                self.settings.eq = p.eq.clone();
                self.settings.eq.bypass = bypass;
                self.settings.eq.limiter = limiter;
                self.settings.eq.renumber();
                self.parametric.selected = None;
            }
            // A device seen for the first time starts with the current EQ.
            self.settings.devices.insert(dev.guid.clone(), DeviceProfile { name: dev.name.clone(), eq: self.settings.eq.clone() });
        }
        self.settings.current_device = Some(dev.guid.clone());
        self.mode_since = now;
        self.eq_changed(now);
        if !first && self.settings.per_device && crate::window::is_visible() {
            let (preset, _) = self.preset_label();
            self.notify(format!("Now on {}", dev.name), format!("Its own EQ: {preset}."), None, now);
        }
    }

    pub(super) fn handle_command(&mut self, cmd: Command, ctx: &egui::Context, now: f64) {
        match cmd {
            Command::Show => crate::window::show(ctx),
            Command::Settings => {
                crate::window::show(ctx);
                self.go(View::Settings, now);
            }
            Command::Toggle | Command::On | Command::Off => {
                let bypass = match cmd {
                    Command::On => false,
                    Command::Off => true,
                    _ => !self.settings.eq.bypass,
                };
                if bypass != self.settings.eq.bypass {
                    self.settings.eq.bypass = bypass;
                    self.eq_changed(now);
                }
                if crate::window::is_visible() {
                    self.notify(if bypass { "EQ off" } else { "EQ on" }, "", None, now);
                }
            }
            Command::Preset(name) => {
                if self.apply_preset(&name, now) {
                    if crate::window::is_visible() {
                        self.notify(format!("Preset: {}", self.preset_label().0), "", None, now);
                    }
                } else {
                    crate::window::show(ctx);
                    self.notify(format!("There's no preset called \"{name}\""), "Presets are listed under Preset on the EQ page.", None, now);
                }
            }
            Command::NextPreset => self.step_preset(1, now),
            Command::PrevPreset => self.step_preset(-1, now),
            Command::Import(path) => {
                crate::window::show(ctx);
                self.import_file(&path, now);
            }
            Command::SetDevice(id) => {
                if let Err(e) = crate::audio_switch::set_default_device(&id) {
                    crate::window::show(ctx);
                    self.notify("Couldn't switch the output device", e, None, now);
                }
            }
        }
    }

    /// The shortcuts MotionEQ should register right now.
    pub(super) fn sync_hotkeys(&mut self) {
        let h = &self.settings.hotkeys;
        let list: Vec<(Command, crate::settings::Shortcut)> = if self.recording.is_some() || super::testing() {
            Vec::new() // let the keys reach the recorder; tests never take the keyboard
        } else {
            [(Command::Toggle, &h.toggle), (Command::NextPreset, &h.next_preset), (Command::PrevPreset, &h.prev_preset)]
                .into_iter()
                .filter_map(|(c, s)| s.clone().map(|s| (c, s)))
                .collect()
        };
        if self.hotkeys_applied.as_ref() != Some(&list) {
            self.hotkeys.set(list.clone());
            self.hotkeys_applied = Some(list);
        }
    }

    /// Tray, hotkeys, commands from other launches, close/background.
    pub(super) fn tray_and_window(&mut self, ctx: &egui::Context, now: f64) {
        // Started in the tray: eframe has shown the (off-screen) window; hide it.
        if self.hide_after_frames > 0 {
            self.hide_after_frames -= 1;
            if self.hide_after_frames == 0 {
                crate::window::hide();
            }
            ctx.request_repaint();
        }
        // The close button keeps MotionEQ in the tray (unless quitting).
        if ctx.input(|i| i.viewport().close_requested()) && self.tray.is_some() && self.settings.close_to_tray && !self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            crate::window::hide();
            if !self.settings.tray_hint_shown {
                self.settings.tray_hint_shown = true;
                self.save_at = Some(now + SAVE_DELAY);
            }
        }

        // Commands: launch, other launches, hotkeys, tray.
        let mut commands: Vec<Command> = std::mem::take(&mut self.pending_commands);
        while let Ok(c) = self.commands_rx.try_recv() {
            commands.push(c);
        }
        while let Ok(c) = self.hotkeys.fired.try_recv() {
            commands.push(c);
        }
        let mut actions = Vec::new();
        if let Some(t) = &self.tray {
            while let Some(a) = t.next_action() {
                actions.push(a);
            }
        }
        for a in actions {
            match a {
                TrayAction::Cmd(c) => commands.push(c),
                TrayAction::StartWithWindows(on) => {
                    match crate::startup::set_enabled(on) {
                        Ok(()) => self.startup_on = on,
                        Err(e) => {
                            crate::window::show(ctx);
                            self.notify("Couldn't change start with Windows", e, None, now);
                        }
                    }
                }
                TrayAction::Quit => {
                    self.quitting = true;
                    self.sync_current_device();
                    self.settings.save();
                    self.engine.flush_now();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        for c in commands {
            self.handle_command(c, ctx, now);
        }

        // Keep the tray menu current (rebuilt only when it changes).
        if self.tray.is_some() {
            let status = self.engine.status();
            let (preset, modified) = self.preset_label();
            let state = TrayState {
                eq_on: !self.settings.eq.bypass,
                presets: self.library.names(),
                active_preset: self.settings.eq.preset.clone(),
                devices: status.devices.iter().map(|d| (d.device.id.clone(), d.device.name.clone(), d.device.is_default)).collect(),
                start_with_windows: self.startup_on,
                tooltip: format!(
                    "MotionEQ: {}{}{}",
                    preset,
                    if modified { " (changed)" } else { "" },
                    if self.settings.eq.bypass { ", off" } else { "" }
                ),
            };
            if let Some(t) = &mut self.tray {
                t.update(state);
            }
        }
        self.sync_hotkeys();
    }
}
