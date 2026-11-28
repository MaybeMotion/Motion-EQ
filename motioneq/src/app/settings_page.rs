//! The Settings page: theme, look and motion, presets and devices, window,
//! shortcuts, the engine on each device (install / remove / repair, the one
//! step that needs administrator rights), and About.

use super::*;
use crate::commands::Command;
use crate::settings::Shortcut;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum HotkeySlot {
    Toggle,
    Next,
    Prev,
}

/// "Are you sure" before an elevated installer run.
pub(super) struct Confirm {
    pub title: String,
    pub body: String,
    pub button: String,
    pub danger: bool,
    pub args: Vec<String>,
}

/// An installer run in progress.
pub(super) struct InstallJob {
    pub rx: Receiver<crate::elevate::Outcome>,
    pub what: String,
}

impl EqApp {
    fn shortcut_mut(&mut self, slot: HotkeySlot) -> &mut Option<Shortcut> {
        match slot {
            HotkeySlot::Toggle => &mut self.settings.hotkeys.toggle,
            HotkeySlot::Next => &mut self.settings.hotkeys.next_preset,
            HotkeySlot::Prev => &mut self.settings.hotkeys.prev_preset,
        }
    }

    /// While recording a shortcut: the next key with Ctrl and/or Alt.
    pub(super) fn capture_shortcut(&mut self, ctx: &egui::Context, now: f64) {
        let Some(slot) = self.recording else { return };
        let events = ctx.input(|i| i.events.clone());
        for e in events {
            if let egui::Event::Key { key, pressed: true, modifiers, .. } = e {
                match key {
                    egui::Key::Escape => self.recording = None,
                    egui::Key::Backspace => {
                        *self.shortcut_mut(slot) = None;
                        self.recording = None;
                    }
                    _ if modifiers.ctrl || modifiers.alt => {
                        let sc = Shortcut { ctrl: modifiers.ctrl, alt: modifiers.alt, shift: modifiers.shift, win: false, key: key.name().to_string() };
                        if crate::hotkeys::vk_for(&sc.key).is_some() {
                            *self.shortcut_mut(slot) = Some(sc);
                            self.recording = None;
                        }
                    }
                    _ => {}
                }
                if self.recording.is_none() {
                    self.save_at = Some(now + SAVE_DELAY);
                    break;
                }
            }
        }
    }

    pub(super) fn settings_page(&mut self, ui: &mut Ui, now: f64) {
        let pal = self.pal.clone();
        let ctx = ui.ctx().clone();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(780.0);
            ui.label(RichText::new("Settings").font(semibold(22.0)).color(pal.text));

            // ------------------------------------------------------------ theme
            widgets::group_label(ui, &pal, "Theme");
            let themes = self.themes.clone();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                for t in &themes {
                    if theme_tile(ui, &pal, t, t.id == self.settings.theme, self.reduced).clicked() {
                        self.set_theme(t.id.clone(), &ctx, true);
                    }
                }
            });

            // ------------------------------------------------------------ look and motion
            widgets::group_label(ui, &pal, "Look and motion");
            widgets::card(ui, &pal, |ui| {
                let mut sel = match self.settings.animations {
                    Animations::Auto => 0,
                    Animations::Full => 1,
                    Animations::Reduced => 2,
                };
                let mut motion_changed = false;
                widgets::row(ui, &pal, "Animations", "Auto follows Windows' Animation effects setting.", |ui| {
                    motion_changed = widgets::segmented(ui, &pal, "animations", &["Auto", "Full", "Reduced"], &mut sel, self.reduced);
                });
                if motion_changed {
                    self.settings.animations = [Animations::Auto, Animations::Full, Animations::Reduced][sel];
                    self.reduced = self.settings.reduced_motion();
                    self.settings.save();
                    if self.settings.follow_suite {
                        self.write_suite();
                    }
                }
                widgets::divider(ui, &pal);
                let desc = if !motion_ui::winprefs::transparency_enabled() {
                    "Needs Windows' Transparency effects (Settings > Personalization > Colors)."
                } else if !self.pal.dark {
                    "Used with dark themes."
                } else {
                    "Windows 11's soft Mica backdrop behind the window."
                };
                let mut glass = self.settings.glass;
                let mut glass_changed = false;
                widgets::row(ui, &pal, "Frosted glass", desc, |ui| {
                    glass_changed = widgets::toggle(ui, &pal, &mut glass, self.reduced).changed();
                });
                if glass_changed {
                    self.settings.glass = glass;
                    self.settings.save();
                    self.apply_backdrop();
                }
                widgets::divider(ui, &pal);
                let mut follow = self.settings.follow_suite;
                let mut follow_changed = false;
                widgets::row(ui, &pal, "Match the Motion suite", "Use the theme and motion setting shared by MotionHub and the other Motion apps.", |ui| {
                    follow_changed = widgets::toggle(ui, &pal, &mut follow, self.reduced).changed();
                });
                if follow_changed {
                    self.settings.follow_suite = follow;
                    self.settings.save();
                    if follow {
                        if let Some(theme) = motion_theme::suite::load().and_then(|s| s.theme) {
                            if self.themes.iter().any(|x| x.id == theme) {
                                self.set_theme(theme, &ctx, false);
                            }
                        }
                    }
                }
            });

            // ------------------------------------------------------------ devices
            widgets::group_label(ui, &pal, "Devices");
            widgets::card(ui, &pal, |ui| {
                let mut per = self.settings.per_device;
                let mut changed = false;
                let n = self.settings.devices.len();
                let desc = if per {
                    format!(
                        "Headphones, speakers and so on each keep their own EQ, and MotionEQ switches when Windows' default output changes. {} device{} remembered.",
                        n,
                        if n == 1 { "" } else { "s" }
                    )
                } else {
                    "Off: every device uses the same EQ.".to_string()
                };
                widgets::row(ui, &pal, "Each output device has its own EQ", &desc, |ui| {
                    changed = widgets::toggle(ui, &pal, &mut per, self.reduced).changed();
                });
                if changed {
                    self.settings.per_device = per;
                    if per {
                        self.sync_current_device();
                    }
                    self.eq_changed(now);
                }
            });

            // ------------------------------------------------------------ window
            widgets::group_label(ui, &pal, "Window");
            widgets::card(ui, &pal, |ui| {
                let mut on = self.startup_on;
                let mut changed = false;
                let desc = if self.startup_on && crate::startup::points_elsewhere() {
                    "Windows starts a different copy of MotionEQ: switch this off and on to fix it."
                } else {
                    "Starts quietly in the tray, so per-device switching and shortcuts work from sign-in."
                };
                widgets::row(ui, &pal, "Start with Windows", desc, |ui| {
                    changed = widgets::toggle(ui, &pal, &mut on, self.reduced).changed();
                });
                if changed {
                    match crate::startup::set_enabled(on) {
                        Ok(()) => self.startup_on = on,
                        Err(e) => self.notify("Couldn't change start with Windows", e, None, now),
                    }
                }
                widgets::divider(ui, &pal);
                let mut tray = self.settings.close_to_tray;
                let mut tray_changed = false;
                let desc = if self.tray.is_some() {
                    "The close button keeps MotionEQ in the tray (right-click its icon for presets, devices and Quit)."
                } else {
                    "The tray icon isn't available, so closing quits."
                };
                widgets::row(ui, &pal, "Close to the tray", desc, |ui| {
                    tray_changed = widgets::toggle(ui, &pal, &mut tray, self.reduced).changed();
                });
                if tray_changed {
                    self.settings.close_to_tray = tray;
                    self.save_at = Some(now + SAVE_DELAY);
                }
            });

            // ------------------------------------------------------------ shortcuts
            widgets::group_label(ui, &pal, "Shortcuts");
            widgets::card(ui, &pal, |ui| {
                let rows = [
                    (HotkeySlot::Toggle, "Turn the EQ on or off", Command::Toggle),
                    (HotkeySlot::Next, "Next preset", Command::NextPreset),
                    (HotkeySlot::Prev, "Previous preset", Command::PrevPreset),
                ];
                for (i, (slot, title, cmd)) in rows.into_iter().enumerate() {
                    if i > 0 {
                        widgets::divider(ui, &pal);
                    }
                    let current = self.shortcut_mut(slot).clone();
                    let recording = self.recording == Some(slot);
                    let desc = if recording {
                        "Press the keys now (with Ctrl and/or Alt). Esc cancels, Backspace turns it off.".to_string()
                    } else if let Some(p) = current.as_ref().and(self.hotkeys.problem(&cmd)) {
                        p
                    } else if current.is_some() {
                        "Works everywhere, even when MotionEQ is in the tray.".to_string()
                    } else {
                        "Off.".to_string()
                    };
                    let mut start = false;
                    let mut clear = false;
                    widgets::row(ui, &pal, title, &desc, |ui| {
                        if recording {
                            if widgets::button(ui, &pal, "Cancel", ButtonKind::Secondary).clicked() {
                                self.recording = None;
                            }
                        } else {
                            if current.is_some() && widgets::button(ui, &pal, "Off", ButtonKind::Secondary).clicked() {
                                clear = true;
                            }
                            if widgets::button(ui, &pal, "Change", ButtonKind::Secondary).clicked() {
                                start = true;
                            }
                            if let Some(sc) = &current {
                                let label = sc.label();
                                let parts: Vec<&str> = label.split('+').collect();
                                widgets::keycaps(ui, &pal, &parts);
                            }
                        }
                    });
                    if start {
                        self.recording = Some(slot);
                    }
                    if clear {
                        *self.shortcut_mut(slot) = None;
                        self.save_at = Some(now + SAVE_DELAY);
                    }
                }
            });

            // ------------------------------------------------------------ engine
            widgets::group_label(ui, &pal, "Engine");
            self.engine_card(ui, &pal);

            // ------------------------------------------------------------ about
            widgets::group_label(ui, &pal, "About");
            widgets::card(ui, &pal, |ui| {
                widgets::info_row(
                    ui,
                    &pal,
                    &format!("MotionEQ {}", crate::VERSION),
                    &format!(
                        "Settings: {}\nPresets: {}\nCommand line (e.g. for MotionLaunch): MotionEQ.exe --preset \"Bass Boost\", --toggle, --on, --off, --next-preset, --prev-preset, --import <file>",
                        Settings::path().display(),
                        crate::presets::dir().display()
                    ),
                );
            });
            ui.add_space(30.0);
        });
    }

    fn engine_card(&mut self, ui: &mut Ui, pal: &Palette) {
        let status = self.engine.status();
        let busy = self.install.as_ref().map(|j| j.what.clone());
        let have_installer = crate::elevate::installer_path().is_some();
        widgets::card(ui, pal, |ui| {
            let (dot, summary, _) = self.status_summary(&status);
            widgets::row(ui, pal, "Status", &summary, |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 5.0, dot);
            });
            if let Some(what) = &busy {
                widgets::divider(ui, pal);
                widgets::row(ui, pal, what, "Waiting for Windows: approve the permission prompt. Sound pauses for a second when Windows Audio restarts.", |ui| {
                    ui.add(egui::Spinner::new().color(pal.accent));
                });
            }
            for d in &status.devices {
                widgets::divider(ui, pal);
                let title = if d.device.is_default { format!("{} (default)", d.device.name) } else { d.device.name.clone() };
                let desc = if d.installed {
                    if d.active { "MotionEQ is on this device and running." } else { "MotionEQ is on this device (it starts when something plays)." }.to_string()
                } else if let Some(other) = &d.held_by {
                    format!("{other} is using this device's effect slot. MotionEQ can take its place (it comes back if you remove MotionEQ).")
                } else {
                    "MotionEQ isn't on this device.".to_string()
                };
                let mut ask: Option<Confirm> = None;
                let name = d.device.name.clone();
                let guid = d.device.guid.clone();
                widgets::row(ui, pal, &title, &desc, |ui| {
                    ui.add_enabled_ui(busy.is_none() && have_installer, |ui| {
                        if d.installed {
                            if widgets::button(ui, pal, "Remove", ButtonKind::Secondary).clicked() {
                                ask = Some(Confirm {
                                    title: format!("Remove MotionEQ from {name}?"),
                                    body: "Windows will ask for permission (administrator rights are needed to change audio devices). \
                                           The device's original settings are put back exactly, including any effect MotionEQ replaced. \
                                           Sound pauses for a second while Windows Audio restarts."
                                        .into(),
                                    button: "Remove".into(),
                                    danger: true,
                                    args: vec!["uninstall".into(), guid.clone()],
                                });
                            }
                        } else if let Some(other) = &d.held_by {
                            if widgets::button(ui, pal, &format!("Replace {other}"), ButtonKind::Secondary).clicked() {
                                ask = Some(Confirm {
                                    title: format!("Put MotionEQ on {name}?"),
                                    body: format!(
                                        "{other} is using this device's effect slot, so MotionEQ will take its place and {other}'s processing on this device stops. \
                                         Its setting is backed up and comes back exactly if you remove MotionEQ.\n\n\
                                         Windows will ask for permission: administrator rights are needed once, to register MotionEQ's audio engine \
                                         with Windows and add it to the device. Sound pauses for a second while Windows Audio restarts."
                                    ),
                                    button: "Install".into(),
                                    danger: false,
                                    args: vec!["install".into(), guid.clone(), "--replace".into()],
                                });
                            }
                        } else if widgets::button(ui, pal, "Install", ButtonKind::Primary).clicked() {
                            ask = Some(Confirm {
                                title: format!("Put MotionEQ on {name}?"),
                                body: "Windows will ask for permission: administrator rights are needed once, to register MotionEQ's audio engine \
                                       with Windows and add it to this device. The device's current settings are backed up first. \
                                       Sound pauses for a second while Windows Audio restarts."
                                    .into(),
                                button: "Install".into(),
                                danger: false,
                                args: vec!["install".into(), guid.clone()],
                            });
                        }
                    });
                });
                if ask.is_some() {
                    self.confirm = ask;
                }
            }
            if status.registered {
                widgets::divider(ui, pal);
                let mut ask: Option<Confirm> = None;
                widgets::row(
                    ui,
                    pal,
                    "Repair or remove",
                    "Repair puts MotionEQ back where Windows or a driver update removed it. Remove everywhere restores every device and unregisters the engine.",
                    |ui| {
                        ui.add_enabled_ui(busy.is_none() && have_installer, |ui| {
                            if widgets::button(ui, pal, "Remove everywhere", ButtonKind::Secondary).clicked() {
                                ask = Some(Confirm {
                                    title: "Remove MotionEQ from every device?".into(),
                                    body: "Every device's original settings are put back exactly, and the engine is unregistered from Windows. \
                                           Windows will ask for permission. Your presets and settings stay."
                                        .into(),
                                    button: "Remove everywhere".into(),
                                    danger: true,
                                    args: vec!["uninstall".into(), "--all".into()],
                                });
                            }
                            if widgets::button(ui, pal, "Repair", ButtonKind::Secondary).clicked() {
                                ask = Some(Confirm {
                                    title: "Repair MotionEQ?".into(),
                                    body: "Re-registers the engine and puts MotionEQ back on its devices where needed. Windows will ask for permission; \
                                           sound pauses for a second."
                                        .into(),
                                    button: "Repair".into(),
                                    danger: false,
                                    args: vec!["repair".into()],
                                });
                            }
                        });
                    },
                );
                if ask.is_some() {
                    self.confirm = ask;
                }
            }
            if !have_installer {
                widgets::divider(ui, pal);
                widgets::info_row(ui, pal, "Installer missing", "motioneq-installer.exe should be next to MotionEQ.exe. Reinstall MotionEQ from MotionHub.");
            }
        });
    }

    /// The "are you sure" dialog before running the installer elevated.
    pub(super) fn confirm_ui(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.confirm else { return };
        let pal = self.pal.clone();
        let (title, body, button, danger) = (c.title.clone(), c.body.clone(), c.button.clone(), c.danger);
        let mut go = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("confirm"))
            .backdrop_color(Color32::from_black_alpha(90))
            .frame(
                egui::Frame::new()
                    .fill(widgets::card_fill(&pal))
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::same(22)),
            )
            .show(ctx, |ui| {
                ui.set_width(440.0);
                ui.label(RichText::new(&title).font(semibold(17.0)).color(pal.text));
                ui.add_space(10.0);
                ui.add(egui::Label::new(RichText::new(&body).font(regular(13.0)).color(pal.muted)).wrap());
                ui.add_space(18.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let kind = if danger { ButtonKind::Danger } else { ButtonKind::Primary };
                    if widgets::button(ui, &pal, &button, kind).clicked() {
                        go = true;
                    }
                    if widgets::button(ui, &pal, "Cancel", ButtonKind::Secondary).clicked() {
                        cancel = true;
                    }
                });
            });
        if modal.should_close() || cancel {
            self.confirm = None;
        } else if go {
            if let Some(c) = self.confirm.take() {
                self.install = Some(InstallJob { rx: crate::elevate::run_installer(c.args), what: c.title.trim_end_matches('?').to_string() });
            }
        }
    }

    /// The installer's result.
    pub(super) fn poll_install(&mut self, now: f64) {
        let Some(job) = &self.install else { return };
        let Ok(out) = job.rx.try_recv() else { return };
        let what = job.what.clone();
        self.install = None;
        let line = crate::elevate::summary(&out.output);
        if out.declined {
            self.notify("Nothing was changed", "Windows didn't get permission.", None, now);
        } else if out.ok {
            self.notify(format!("Done: {}", what.to_lowercase()), line, None, now);
        } else {
            self.notify(format!("Couldn't finish: {}", what.to_lowercase()), if line.is_empty() { out.output } else { line }, None, now);
        }
    }
}
