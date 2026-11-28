//! The preset menu on the EQ page, naming presets, and everything presets
//! do: apply, save, save as, rename, duplicate, delete (with Undo), export.

use super::*;
use crate::presets::PresetEq;

pub(super) enum NameAction {
    SaveAs,
    Rename(String),
}

pub(super) struct NameDialog {
    pub title: String,
    pub text: String,
    pub action: NameAction,
    pub error: Option<String>,
    pub focus: bool,
}

impl EqApp {
    /// The active preset's name ("Custom" if none) and whether the EQ has
    /// been changed since it was applied or saved.
    pub(super) fn preset_label(&self) -> (String, bool) {
        match self.settings.eq.preset.as_deref().and_then(|n| self.library.get(n)) {
            Some(p) => (p.name.clone(), !p.eq.as_config().same_sound(&self.settings.eq)),
            None => ("Custom".to_string(), false),
        }
    }

    /// Applies a preset by name (case-insensitive). False if there's none.
    pub(super) fn apply_preset(&mut self, name: &str, now: f64) -> bool {
        let Some(p) = self.library.get(name).cloned() else { return false };
        p.eq.apply_to(&mut self.settings.eq, &p.name);
        self.parametric.selected = None;
        self.mode_since = now;
        self.eq_changed(now);
        true
    }

    /// Next/previous preset (hotkeys, tray, command line).
    pub(super) fn step_preset(&mut self, step: i32, now: f64) {
        let current = self.settings.eq.preset.clone();
        if let Some(name) = self.library.neighbour(current.as_deref(), step).map(|p| p.name.clone()) {
            self.apply_preset(&name, now);
            if crate::window::is_visible() {
                self.notify(format!("Preset: {name}"), "", None, now);
            }
        }
    }

    fn save_over_active(&mut self, now: f64) {
        let Some(name) = self.settings.eq.preset.clone() else { return };
        let eq = self.settings.eq.clone();
        match self.library.save(&name, &eq) {
            Ok(n) => self.notify(format!("Saved \"{n}\""), "", None, now),
            Err(e) => self.notify("Couldn't save the preset", e, None, now),
        }
    }

    /// The "Preset" button with its menu, on the EQ page.
    pub(super) fn preset_button(&mut self, ui: &mut Ui, pal: &Palette, now: f64) {
        let (name, modified) = self.preset_label();
        let font = semibold(13.0);
        let label_g = ui.fonts_mut(|f| f.layout_no_wrap("Preset".to_string(), regular(12.0), pal.muted));
        let name_g = ui.fonts_mut(|f| f.layout_no_wrap(name.clone(), font.clone(), pal.text));
        let w = (label_g.size().x + name_g.size().x + 58.0 + if modified { 12.0 } else { 0.0 }).min(300.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
        let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
        let p = ui.painter();
        let fill = mix(mix(pal.surface, pal.background, 0.1), pal.text, 0.06 + 0.06 * hover);
        p.rect_filled(rect, CornerRadius::same(8), fill);
        p.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
        let mut x = rect.left() + 12.0;
        p.galley(pos2(x, rect.center().y - label_g.size().y / 2.0), label_g.clone(), pal.muted);
        x += label_g.size().x + 8.0;
        let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(rect.right() - 26.0, rect.bottom()));
        ui.painter().with_clip_rect(clip).galley(pos2(x, rect.center().y - name_g.size().y / 2.0), name_g.clone(), pal.text);
        if modified {
            let dot_x = (x + name_g.size().x + 8.0).min(rect.right() - 30.0);
            ui.painter().circle_filled(pos2(dot_x, rect.center().y), 3.5, pal.accent);
        }
        // Chevron.
        let c = pos2(rect.right() - 14.0, rect.center().y);
        let st = Stroke::new(1.6, pal.muted);
        ui.painter().line_segment([c + vec2(-4.0, -2.0), c + vec2(0.0, 2.0)], st);
        ui.painter().line_segment([c + vec2(0.0, 2.0), c + vec2(4.0, -2.0)], st);
        let resp = resp
            .on_hover_text(if modified { "Changed since this preset was applied (save it, or pick a preset)" } else { "Pick, save and manage presets" })
            .on_hover_cursor(egui::CursorIcon::PointingHand);

        let active = self.settings.eq.preset.clone();
        let is_user = active.as_deref().and_then(|n| self.library.get(n)).is_some_and(|p| !p.builtin);
        let mut chosen: Option<String> = None;
        let mut action: Option<&'static str> = None;
        egui::Popup::menu(&resp).width(250.0).show(|ui| {
            let heading = |ui: &mut Ui, t: &str| {
                ui.add_space(4.0);
                ui.label(RichText::new(t.to_uppercase()).font(semibold(11.0)).color(pal.faint));
            };
            heading(ui, "Built in");
            for p in self.library.presets.iter().filter(|p| p.builtin) {
                let on = active.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&p.name));
                if ui.selectable_label(on, &p.name).clicked() {
                    chosen = Some(p.name.clone());
                }
            }
            heading(ui, "Your presets");
            let own: Vec<String> = self.library.presets.iter().filter(|p| !p.builtin).map(|p| p.name.clone()).collect();
            if own.is_empty() {
                ui.label(RichText::new("None yet: set up the EQ, then Save as new preset.").font(regular(12.0)).color(pal.muted));
            }
            for n in own {
                let on = active.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&n));
                if ui.selectable_label(on, &n).clicked() {
                    chosen = Some(n);
                }
            }
            ui.separator();
            if is_user && modified && ui.button(format!("Save changes to \u{201c}{name}\u{201d}")).clicked() {
                action = Some("save");
            }
            if ui.button("Save as new preset…").clicked() {
                action = Some("save_as");
            }
            if ui.add_enabled(is_user, egui::Button::new("Rename…")).clicked() {
                action = Some("rename");
            }
            if ui.add_enabled(active.is_some(), egui::Button::new("Duplicate")).clicked() {
                action = Some("duplicate");
            }
            if ui.add_enabled(active.is_some(), egui::Button::new("Export…")).clicked() {
                action = Some("export");
            }
            if ui.add_enabled(is_user, egui::Button::new(RichText::new("Delete").color(pal.danger))).clicked() {
                action = Some("delete");
            }
        });

        if let Some(n) = chosen {
            self.apply_preset(&n, now);
        }
        match action {
            Some("save") => self.save_over_active(now),
            Some("save_as") => {
                let base = if name == "Custom" { "My preset".to_string() } else { name.clone() };
                self.name_dialog = Some(NameDialog {
                    title: "Save as a new preset".into(),
                    text: self.library.unique_name(&base),
                    action: NameAction::SaveAs,
                    error: None,
                    focus: true,
                });
            }
            Some("rename") => {
                if let Some(old) = active.clone() {
                    self.name_dialog = Some(NameDialog {
                        title: format!("Rename \u{201c}{old}\u{201d}"),
                        text: old.clone(),
                        action: NameAction::Rename(old),
                        error: None,
                        focus: true,
                    });
                }
            }
            Some("duplicate") => {
                if let Some(src) = active.clone() {
                    match self.library.duplicate(&src) {
                        Ok(n) => {
                            self.apply_preset(&n, now);
                            self.notify(format!("Made \"{n}\""), "", None, now);
                        }
                        Err(e) => self.notify("Couldn't duplicate the preset", e, None, now),
                    }
                }
            }
            Some("export") => {
                if let Some(n) = active.clone() {
                    if self.export_rx.is_none() {
                        self.export_rx = Some((crate::filedialog::save_preset_file(self.hwnd, format!("{n}.json")), n));
                    }
                }
            }
            Some("delete") => {
                if let Some(n) = active.clone() {
                    let backup = self.library.get(&n).map(|p| p.eq.clone());
                    match self.library.delete(&n) {
                        Ok(()) => {
                            self.settings.eq.preset = None;
                            self.save_at = Some(now + SAVE_DELAY);
                            let undo = backup.map(|eq| Undo::RestorePreset(n.clone(), eq));
                            self.notify_with(format!("Deleted \"{n}\""), "", undo, now);
                        }
                        Err(e) => self.notify("Couldn't delete the preset", e, None, now),
                    }
                }
            }
            _ => {}
        }
    }

    /// The naming dialog (Save as / Rename).
    pub(super) fn name_dialog_ui(&mut self, ctx: &egui::Context, now: f64) {
        let Some(dialog) = &mut self.name_dialog else { return };
        let pal = self.pal.clone();
        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("name-dialog"))
            .backdrop_color(Color32::from_black_alpha(90))
            .frame(
                egui::Frame::new()
                    .fill(widgets::card_fill(&pal))
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::same(22)),
            )
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new(&dialog.title).font(semibold(17.0)).color(pal.text));
                ui.add_space(12.0);
                let edit = ui.add(egui::TextEdit::singleline(&mut dialog.text).desired_width(f32::INFINITY).font(regular(14.0)).margin(Margin::symmetric(10, 8)));
                if dialog.focus {
                    edit.request_focus();
                    dialog.focus = false;
                }
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    confirm = true;
                }
                if let Some(e) = &dialog.error {
                    ui.add_space(8.0);
                    ui.label(RichText::new(e).font(regular(12.5)).color(pal.danger));
                }
                ui.add_space(16.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button(ui, &pal, "Save", ButtonKind::Primary).clicked() {
                        confirm = true;
                    }
                    if widgets::button(ui, &pal, "Cancel", ButtonKind::Secondary).clicked() {
                        cancel = true;
                    }
                });
            });
        if modal.should_close() {
            cancel = true;
        }
        if cancel {
            self.name_dialog = None;
            return;
        }
        if !confirm {
            return;
        }
        let Some(dialog) = &mut self.name_dialog else { return };
        let text = dialog.text.clone();
        let result = match &dialog.action {
            NameAction::SaveAs => {
                let eq = self.settings.eq.clone();
                if self.library.get(&text).is_some_and(|p| !p.builtin) {
                    Err(format!("There's already a preset called \"{}\".", text.trim()))
                } else {
                    self.library.save(&text, &eq)
                }
            }
            NameAction::Rename(old) => {
                let old = old.clone();
                self.library.rename(&old, &text)
            }
        };
        match result {
            Ok(name) => {
                self.settings.eq.preset = Some(name.clone());
                self.save_at = Some(now + SAVE_DELAY);
                self.name_dialog = None;
                self.notify(format!("Saved \"{name}\""), "", None, now);
            }
            Err(e) => dialog.error = Some(e),
        }
    }

    /// The Export dialog's answer.
    pub(super) fn poll_export(&mut self, now: f64) {
        let Some((rx, name)) = &self.export_rx else { return };
        let Ok(result) = rx.try_recv() else { return };
        let name = name.clone();
        self.export_rx = None;
        if let Some(path) = result {
            match self.library.export(&name, &path) {
                Ok(()) => self.notify(format!("Exported \"{name}\""), path.display().to_string(), None, now),
                Err(e) => self.notify("Couldn't export the preset", e, None, now),
            }
        }
    }

    /// Imports a MotionEQ preset (.json): adds it to the library and applies it.
    pub(super) fn import_preset_json(&mut self, text: &str, source: &str, now: f64) {
        let before = self.settings.eq.clone();
        match self.library.import_json(text) {
            Ok(name) => {
                self.apply_preset(&name, now);
                self.go(View::Eq, now);
                self.notify_with(format!("Imported the preset \"{name}\""), format!("From {source}."), Some(Undo::Eq(before)), now);
            }
            Err(e) => self.notify(format!("Couldn't import {source}"), e, None, now),
        }
    }

    /// Undo for a deleted preset: saves it back.
    pub(super) fn restore_preset(&mut self, name: &str, eq: &PresetEq, now: f64) {
        match self.library.save(name, &eq.as_config()) {
            Ok(n) => {
                self.settings.eq.preset = Some(n);
                self.save_at = Some(now + SAVE_DELAY);
            }
            Err(e) => self.notify("Couldn't restore the preset", e, None, now),
        }
    }
}
