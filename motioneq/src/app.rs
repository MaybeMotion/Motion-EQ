//! The MotionEQ window: state, theme and backdrop (as MotionHub does), the
//! header with live status, the Graphic / Parametric EQ pages, importing EQ
//! files, and the Settings page.
//!
//! Nothing repaints while idle: the window wakes for input, animations, the
//! level meter while audio flows, and a status check about once a second.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use eframe::egui::{self, pos2, vec2, Align, Color32, CornerRadius, Layout, Margin, Rect, RichText, Sense, Stroke, Ui};
use motion_theme::Theme;
use motion_ui::anim;
use motion_ui::style::{self, mix, regular, semibold, Palette};
use motion_ui::widgets::{self, ButtonKind};
use motioneq_dsp::import::{self, ImportedEq};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::engine::{Engine, Live, Status};
use crate::settings::{next_id, Animations, EqConfig, EqMode, ParamFilter, Settings, GRAPHIC_RANGE_DB};
use crate::ui::{self, graphic::GraphicView, parametric::ParametricView, Glyph};

const THEME_FADE_SECS: f64 = 0.35;
/// New page: fade in while drifting up into place (as MotionHub).
const PAGE_SECS: f64 = 0.28;
const SAVE_DELAY: f64 = 0.6;
const TOAST_SECS: f64 = 8.0;
const TOAST_FADE: f64 = 0.25;

#[derive(Clone, Copy, PartialEq)]
enum View {
    Eq,
    Settings,
}

/// A notice at the bottom of the window, optionally with Undo.
struct Toast {
    text: String,
    detail: String,
    /// The EQ before the change, for Undo.
    undo: Option<EqConfig>,
    since: f64,
}

pub struct EqApp {
    settings: Settings,
    themes: Vec<Theme>,
    pal: Palette,
    target_pal: Palette,
    fade_from: Option<(Palette, f64)>,
    reduced: bool,
    hwnd: isize,
    ctx: egui::Context,
    /// Mica is on (Windows 11 22H2+, Transparency effects on, dark theme).
    glass: bool,
    brand: egui::TextureHandle,

    engine: Engine,
    graphic: GraphicView,
    parametric: ParametricView,
    view: View,
    view_since: f64,
    /// When the Graphic/Parametric mode last changed (page fade).
    mode_since: f64,
    save_at: Option<f64>,
    last_frame: f64,
    /// Output level shown in the meter (1.0 = 0 dBFS), decaying smoothly.
    meter: f32,
    /// Until when "Clipping caught" is shown.
    clip_until: f64,
    live: Live,
    suite_rx: Receiver<motion_theme::suite::Suite>,
    toast: Option<Toast>,
    file_rx: Option<Receiver<Option<PathBuf>>>,
    /// `--import <file>` from the command line, done on the first frame.
    pending_import: Option<PathBuf>,
}

impl EqApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
        let mut hwnd = 0;
        if let Ok(handle) = cc.window_handle() {
            if let RawWindowHandle::Win32(h) = handle.as_raw() {
                hwnd = h.hwnd.get();
            }
        }
        style::install_fonts(&ctx);

        let mut settings = Settings::load();
        let (themes, _) = motion_theme::load_themes();
        // Follow the suite's shared theme if another Motion app changed it.
        if settings.follow_suite {
            if let Some(suite) = motion_theme::suite::load() {
                if let Some(theme) = suite.theme.filter(|t| themes.iter().any(|x| &x.id == t)) {
                    settings.theme = theme;
                }
                if let Some(a) = parse_animations(suite.animations.as_deref()) {
                    settings.animations = a;
                }
            }
        }
        let pal = Palette::from_theme(motion_theme::find(&themes, &settings.theme));
        let mut engine = Engine::start(&ctx);
        engine.set(settings.eq.to_engine(), 0.0);

        let mut app = Self {
            reduced: settings.reduced_motion(),
            settings,
            themes,
            target_pal: pal.clone(),
            pal,
            fade_from: None,
            hwnd,
            ctx: ctx.clone(),
            glass: false,
            brand: crate::brand::texture(&ctx),
            engine,
            graphic: GraphicView::default(),
            parametric: ParametricView::default(),
            // `--settings` opens straight to Settings (used by the tray in Stage 6).
            view: if std::env::args().any(|a| a == "--settings") { View::Settings } else { View::Eq },
            view_since: f64::NEG_INFINITY,
            mode_since: f64::NEG_INFINITY,
            save_at: None,
            last_frame: 0.0,
            meter: 0.0,
            clip_until: f64::NEG_INFINITY,
            live: Live::default(),
            suite_rx: {
                let (tx, rx) = std::sync::mpsc::channel();
                let wake = ctx.clone();
                motion_theme::suite::watch(move |s| {
                    let _ = tx.send(s);
                    wake.request_repaint();
                });
                rx
            },
            toast: None,
            file_rx: None,
            pending_import: {
                let args: Vec<String> = std::env::args().collect();
                args.iter().position(|a| a == "--import").and_then(|i| args.get(i + 1)).map(PathBuf::from)
            },
        };
        app.apply_theme(&ctx);
        app
    }

    // ------------------------------------------------------------ theme + backdrop

    fn current_theme(&self) -> Theme {
        motion_theme::find(&self.themes, &self.settings.theme).clone()
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        self.target_pal = Palette::from_theme(&self.current_theme());
        self.pal = self.target_pal.clone();
        self.fade_from = None;
        ui::apply_palette(ctx, &self.pal);
        self.apply_backdrop();
    }

    /// Switches theme with a short crossfade. `share`: also tell the other
    /// Motion apps (when following the suite and it actually changed).
    fn set_theme(&mut self, id: String, ctx: &egui::Context, share: bool) {
        if id == self.settings.theme {
            return;
        }
        self.settings.theme = id;
        self.settings.save();
        if share && self.settings.follow_suite {
            self.write_suite();
        }
        let now = ctx.input(|i| i.time);
        self.fade_from = (!self.reduced).then(|| (self.pal.clone(), now));
        self.target_pal = Palette::from_theme(&self.current_theme());
        if self.fade_from.is_none() {
            self.pal = self.target_pal.clone();
            ui::apply_palette(ctx, &self.pal);
        }
        self.apply_backdrop();
        ctx.request_repaint();
    }

    fn apply_backdrop(&mut self) {
        if self.hwnd == 0 {
            return;
        }
        let pal = &self.target_pal;
        let theme = if pal.dark { egui::SystemTheme::Dark } else { egui::SystemTheme::Light };
        self.ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(theme));
        // Mica only under dark themes (over Mica, Windows draws the caption
        // dark whatever we ask); light themes get a solid window with a
        // matching title bar. Same rule as MotionHub.
        let want = self.settings.glass && pal.dark && motion_ui::winprefs::transparency_enabled();
        self.glass = motion_ui::win::set_mica(self.hwnd, want, pal.dark);
        if !self.glass {
            let (bg, fg) = (pal.background, pal.text);
            motion_ui::win::style_title_bar(self.hwnd, pal.dark, [bg.r(), bg.g(), bg.b()], [fg.r(), fg.g(), fg.b()]);
        }
    }

    fn step_theme_fade(&mut self, ctx: &egui::Context, now: f64) {
        let Some((from, since)) = &self.fade_from else { return };
        let t = anim::ease_in_out_cubic(anim::progress(now, *since, THEME_FADE_SECS, false));
        self.pal = ui::blend(from, &self.target_pal, t);
        if t >= 1.0 {
            self.pal = self.target_pal.clone();
            self.fade_from = None;
        } else {
            ctx.request_repaint();
        }
        ui::apply_palette(ctx, &self.pal);
    }

    fn write_suite(&self) {
        let suite = motion_theme::suite::Suite {
            theme: Some(self.settings.theme.clone()),
            animations: Some(animations_name(self.settings.animations).to_string()),
            written_by: Some("MotionEQ".to_string()),
        };
        // Only write when it differs, so apps don't ping-pong.
        if motion_theme::suite::load().as_ref().map(|s| (&s.theme, &s.animations)) != Some((&suite.theme, &suite.animations)) {
            let _ = motion_theme::suite::save(&suite);
        }
    }

    fn follow_suite(&mut self, ctx: &egui::Context) {
        while let Ok(suite) = self.suite_rx.try_recv() {
            if !self.settings.follow_suite {
                continue;
            }
            if let Some(theme) = suite.theme.filter(|t| *t != self.settings.theme) {
                if self.themes.iter().any(|x| x.id == theme) {
                    self.set_theme(theme, ctx, false);
                }
            }
            if let Some(a) = parse_animations(suite.animations.as_deref()).filter(|a| *a != self.settings.animations) {
                self.settings.animations = a;
                self.reduced = self.settings.reduced_motion();
                self.settings.save();
            }
        }
    }

    fn content_fill(&self) -> Color32 {
        if self.glass {
            self.pal.background.gamma_multiply(0.86)
        } else {
            self.pal.background
        }
    }

    // ------------------------------------------------------------ EQ changes

    /// The EQ changed: send it to the engine now, save the settings shortly.
    fn eq_changed(&mut self, now: f64) {
        self.engine.set(self.settings.eq.to_engine(), now);
        self.save_at = Some(now + SAVE_DELAY);
    }

    fn go(&mut self, view: View, now: f64) {
        if self.view != view {
            self.view = view;
            self.view_since = now;
        }
    }

    fn notify(&mut self, text: impl Into<String>, detail: impl Into<String>, undo: Option<EqConfig>, now: f64) {
        self.toast = Some(Toast { text: text.into(), detail: detail.into(), undo, since: now });
    }

    // ------------------------------------------------------------ import

    /// Imports EQ text (a file's contents or pasted text). `source` names it
    /// in the notice.
    fn import_text(&mut self, text: &str, source: &str, now: f64) {
        let parsed = match import::parse(text) {
            Ok(p) => p,
            Err(e) => {
                self.notify(format!("Couldn't import {source}"), e, None, now);
                return;
            }
        };
        let before = self.settings.eq.clone();
        let eq = &mut self.settings.eq;
        let summary = match &parsed.eq {
            ImportedEq::Parametric(list) => {
                eq.mode = EqMode::Parametric;
                eq.filters = list.iter().map(|f| ParamFilter::from_dsp(f, next_id())).collect();
                self.parametric.selected = None;
                format!("{} filter{}", list.len(), if list.len() == 1 { "" } else { "s" })
            }
            ImportedEq::Graphic(points) => {
                eq.mode = EqMode::Graphic;
                eq.bands = 31;
                eq.gains31 = import::graphic_to_31(points, GRAPHIC_RANGE_DB);
                format!("a GraphicEQ curve ({} points) as 31 bands", points.len())
            }
        };
        let mut detail = Vec::new();
        if let Some(p) = parsed.preamp_db {
            if eq.auto_preamp {
                detail.push(format!("Auto preamp is on, so MotionEQ sets it ({} instead of the file's {}).", ui::db_text(eq.effective_preamp()), ui::db_text(p)));
            } else {
                eq.preamp_db = p.clamp(-24.0, 6.0);
                detail.push(format!("Preamp set to {}.", ui::db_text(eq.preamp_db)));
            }
        }
        detail.extend(parsed.notes.iter().take(3).cloned());
        if parsed.notes.len() > 3 {
            detail.push(format!("…and {} more note(s).", parsed.notes.len() - 3));
        }
        self.mode_since = now;
        self.go(View::Eq, now);
        self.eq_changed(now);
        self.notify(format!("Imported {summary} from {source}"), detail.join(" "), Some(before), now);
    }

    fn import_file(&mut self, path: &std::path::Path, now: f64) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "the file".into());
        match std::fs::read(path) {
            Ok(bytes) if bytes.len() <= 1_000_000 => {
                let text = decode_text(&bytes);
                self.import_text(&text, &name, now);
            }
            Ok(_) => self.notify(format!("Couldn't import {name}"), "It's too big to be an EQ file.", None, now),
            Err(e) => self.notify(format!("Couldn't open {name}"), e.to_string(), None, now),
        }
    }

    /// Dropped files, Ctrl+V with EQ text, and the Open dialog's answer.
    fn handle_import_input(&mut self, ctx: &egui::Context, now: f64) {
        if let Some(path) = self.pending_import.take() {
            self.import_file(&path, now);
            // Automated UI checks: show the editor with a filter selected.
            if std::env::var_os("MOTIONEQ_TEST_SELECT").is_some() {
                self.parametric.selected = self.settings.eq.filters.first().map(|f| f.id);
            }
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(path) = dropped.first() {
            self.import_file(path, now);
        }
        if !ctx.egui_wants_keyboard_input() {
            let pasted: Option<String> = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Paste(s) => Some(s.clone()),
                    _ => None,
                })
            });
            if let Some(text) = pasted {
                self.import_text(&text, "the clipboard", now);
            }
        }
        if let Some(rx) = &self.file_rx {
            if let Ok(result) = rx.try_recv() {
                self.file_rx = None;
                if let Some(path) = result {
                    self.import_file(&path, now);
                }
            }
        }
    }

    // ------------------------------------------------------------ header

    fn header(&mut self, ui: &mut Ui, now: f64) {
        let pal = self.pal.clone();
        let status = self.engine.status();
        ui.horizontal_centered(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
            ui.painter().image(self.brand.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            ui.add_space(6.0);
            ui.label(RichText::new("MotionEQ").font(semibold(19.0)).color(pal.text));
            ui.add_space(14.0);

            let (dot, text, tip) = self.status_summary(&status);
            let pulse = if self.live.flowing && !self.reduced { ((now * 0.8).fract()) as f32 } else { 0.0 };
            let resp = ui::chip(ui, &pal, dot, &text, pulse);
            if !tip.is_empty() {
                resp.on_hover_text(tip);
            }
            if self.live.flowing {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (g, tip) = if self.view == View::Eq { (Glyph::Gear, "Settings") } else { (Glyph::Back, "Back to the EQ") };
                if ui::icon_button(ui, &pal, g, tip).clicked() {
                    self.go(if self.view == View::Eq { View::Settings } else { View::Eq }, now);
                }
                ui.add_space(10.0);
                let mut on = !self.settings.eq.bypass;
                if widgets::toggle(ui, &pal, &mut on, self.reduced).on_hover_text("Turn the EQ on or off (instant A/B)").changed() {
                    self.settings.eq.bypass = !on;
                    self.eq_changed(now);
                }
                ui.label(RichText::new(if on { "EQ on" } else { "EQ off" }).font(semibold(13.5)).color(if on { pal.text } else { pal.muted }));
                ui.add_space(16.0);
                self.meter_widget(ui, &pal);
            });
        });
    }

    fn status_summary(&self, s: &Status) -> (Color32, String, String) {
        let pal = &self.pal;
        let warn = ui::warning(pal);
        let device = s.device.as_ref().map(|d| d.name.clone()).unwrap_or_default();
        let format = if self.live.sample_rate > 0 {
            format!(
                "{:.1} kHz, {}",
                self.live.sample_rate as f32 / 1000.0,
                match self.live.channels {
                    1 => "mono".to_string(),
                    2 => "stereo".to_string(),
                    n => format!("{n} channels"),
                }
            )
        } else {
            String::new()
        };
        if !s.checked {
            return (pal.faint, "Checking…".into(), String::new());
        }
        if !s.registered {
            return (pal.danger, "Engine not installed".into(), "Install it with motioneq-installer (see Settings).".into());
        }
        let Some(_) = &s.device else {
            return (
                warn,
                "No playback device".into(),
                "Windows reports no playback device. If you have speakers or headphones connected, Windows Audio may be stopped:\nrun  Start-Service Audiosrv  in an administrator PowerShell.".into(),
            );
        };
        if !s.on_device {
            return (warn, format!("Not on {device}"), "MotionEQ isn't installed on the default playback device.".into());
        }
        if s.enhancements_off {
            return (
                warn,
                format!("Enhancements off: {device}"),
                "Windows' Audio enhancements are off for this device, so no effects run.\nSettings > System > Sound > device > Audio enhancements.".into(),
            );
        }
        if !self.engine.connected() {
            return (warn, "Can't reach the engine".into(), self.engine.live_error.clone().unwrap_or_default());
        }
        if self.live.flowing || s.active {
            return (pal.success, format!("Live on {device}"), format);
        }
        (pal.faint, format!("Ready on {device}"), "The engine starts when something plays.".into())
    }

    /// A slim output level meter (dBFS, before clipping protection).
    fn meter_widget(&mut self, ui: &mut Ui, pal: &Palette) {
        let (rect, resp) = ui.allocate_exact_size(vec2(84.0, 28.0), Sense::hover());
        let bar = Rect::from_center_size(rect.center(), vec2(rect.width(), 6.0));
        let p = ui.painter();
        p.rect_filled(bar, CornerRadius::same(3), mix(pal.surface, pal.text, 0.08));
        let db = 20.0 * self.meter.max(1e-6).log10();
        let t = ((db + 48.0) / 48.0).clamp(0.0, 1.0);
        if t > 0.0 {
            let fill = Rect::from_min_size(bar.min, vec2(bar.width() * t, bar.height()));
            let hot = self.meter > 0.98;
            p.rect_filled(fill, CornerRadius::same(3), if hot { pal.danger } else { pal.accent });
        }
        let tip = if self.meter > 1e-4 { format!("Output level: {db:.1} dBFS") } else { "Output level".to_string() };
        resp.on_hover_text(tip);
    }

    // ------------------------------------------------------------ EQ page

    fn eq_page(&mut self, ui: &mut Ui, now: f64, dt: f32) {
        let pal = self.pal.clone();
        let parametric = self.settings.eq.mode == EqMode::Parametric;

        // Mode tabs, and the actions for the current mode.
        ui.horizontal(|ui| {
            let mut sel = if parametric { 1 } else { 0 };
            if ui::tabs(ui, &pal, "mode", &["Graphic EQ", "Parametric EQ"], &mut sel, self.reduced) {
                self.settings.eq.mode = if sel == 1 { EqMode::Parametric } else { EqMode::Graphic };
                self.mode_since = now;
                self.eq_changed(now);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::button(ui, &pal, "Reset", ButtonKind::Secondary)
                    .on_hover_text(if parametric { "Remove every filter" } else { "All bands back to 0 dB" })
                    .clicked()
                {
                    let before = self.settings.eq.clone();
                    if parametric {
                        self.settings.eq.filters.clear();
                    } else {
                        for g in self.settings.eq.gains_mut().iter_mut() {
                            *g = 0.0;
                        }
                    }
                    if before != self.settings.eq {
                        self.eq_changed(now);
                        self.notify(if parametric { "Removed every filter" } else { "All bands are back at 0 dB" }, "", Some(before), now);
                    }
                }
                ui.add_space(8.0);
                if widgets::button(ui, &pal, "Import…", ButtonKind::Secondary)
                    .on_hover_text("Import an AutoEQ / Equalizer APO / Peace .txt file.\nYou can also drag a file onto this window, or copy the text and press Ctrl+V here.")
                    .clicked()
                    && self.file_rx.is_none()
                {
                    self.file_rx = Some(crate::filedialog::open_eq_file(self.hwnd));
                }
                if !parametric {
                    ui.add_space(8.0);
                    let mut sel = if self.settings.eq.bands == 31 { 1 } else { 0 };
                    if widgets::segmented(ui, &pal, "bands", &["10 bands", "31 bands"], &mut sel, self.reduced) {
                        self.settings.eq.bands = if sel == 1 { 31 } else { 10 };
                        self.eq_changed(now);
                    }
                }
            });
        });
        let hint = if parametric {
            "Drag a point to move a filter, scroll over it to change its width, double-click to add, right-click for more."
        } else {
            "Drag a band. Double-click resets it, the wheel nudges it."
        };
        ui.label(RichText::new(hint).font(regular(12.5)).color(pal.muted));
        ui.add_space(12.0);

        // The page body fades when switching modes.
        let fade = anim::ease_out_cubic(anim::progress(now, self.mode_since, PAGE_SECS, self.reduced));
        if fade < 1.0 {
            ui.ctx().request_repaint();
        }
        ui.set_opacity(fade);

        let bypass_t = ui.ctx().animate_bool_with_time(egui::Id::unique("bypass-dim"), self.settings.eq.bypass, if self.reduced { 0.0 } else { 0.25 });
        let strip_h = 64.0;
        let editor_h = if parametric { 104.0 } else { 0.0 };
        let gaps = if parametric { 28.0 } else { 14.0 };
        let graph_h = (ui.available_height() - strip_h - editor_h - gaps).max(200.0);
        let width = ui.available_width();
        ui.allocate_ui(vec2(width, graph_h), |ui| {
            egui::Frame::new()
                .fill(widgets::card_fill(&pal))
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin { left: 12, right: 20, top: 10, bottom: 8 })
                .show(ui, |ui| {
                    ui.set_min_size(vec2(width - 34.0, graph_h - 20.0));
                    if parametric {
                        let reduced = self.reduced;
                        if self.parametric.graph(ui, &pal, reduced, &mut self.settings.eq.filters, bypass_t, now, dt) {
                            self.eq_changed(now);
                        }
                    } else {
                        let layout = self.settings.eq.layout();
                        let gains = self.settings.eq.gains_mut();
                        if self.graphic.show(ui, &pal, self.reduced, layout, gains, bypass_t, now, dt) {
                            self.eq_changed(now);
                        }
                    }
                });
        });
        if parametric {
            ui.add_space(14.0);
            ui.allocate_ui(vec2(width, editor_h), |ui| {
                egui::Frame::new()
                    .fill(widgets::card_fill(&pal))
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.set_min_size(vec2(width - 34.0, editor_h - 26.0));
                        let reduced = self.reduced;
                        if self.parametric.editor(ui, &pal, reduced, &mut self.settings.eq.filters) {
                            self.eq_changed(now);
                        }
                    });
            });
        }
        ui.add_space(14.0);
        self.output_strip(ui, &pal, now);
    }

    /// Preamp (with Auto) and clipping protection, in one slim card.
    fn output_strip(&mut self, ui: &mut Ui, pal: &Palette, now: f64) {
        let suggested = self.settings.eq.suggested_preamp();
        let engine_settings = self.settings.eq.to_engine();
        let headroom = engine_settings.headroom_db();
        let clipping_now = now < self.clip_until;
        let mut changed = false;
        egui::Frame::new()
            .fill(widgets::card_fill(pal))
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::symmetric(18, 0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(62.0);
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let auto = self.settings.eq.auto_preamp;
                    ui.label(RichText::new("Preamp").font(semibold(14.0)).color(pal.text));
                    ui.label(RichText::new(ui::db_text(engine_settings.preamp_db)).font(semibold(13.0)).color(pal.muted));
                    let mut v = engine_settings.preamp_db;
                    let tip = if auto {
                        "Automatic: always exactly low enough that loud music can't clip. Turn Auto off to set it yourself.".to_string()
                    } else {
                        format!("Lower it if loud music distorts. Suggested: {} (double-click the slider).", ui::db_text(suggested))
                    };
                    if ui::hslider(ui, pal, "preamp", &mut v, -24.0..=6.0, 0.0, suggested, 190.0, !auto).on_hover_text(tip).changed() {
                        self.settings.eq.preamp_db = v;
                        changed = true;
                    }
                    let mut a = auto;
                    ui.label(RichText::new("Auto").font(semibold(13.0)).color(pal.muted));
                    if widgets::toggle(ui, pal, &mut a, self.reduced).changed() {
                        self.settings.eq.auto_preamp = a;
                        if !a {
                            self.settings.eq.preamp_db = suggested;
                        }
                        changed = true;
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let mut on = self.settings.eq.limiter;
                        if widgets::toggle(ui, pal, &mut on, self.reduced)
                            .on_hover_text("A safety net on the output: smooth, no added delay.")
                            .changed()
                        {
                            self.settings.eq.limiter = on;
                            changed = true;
                        }
                        ui.label(RichText::new("Clipping protection").font(semibold(14.0)).color(pal.text));
                        if clipping_now && self.settings.eq.limiter {
                            ui.label(RichText::new("Clipping caught").font(semibold(12.5)).color(pal.danger))
                                .on_hover_text("Something would have clipped just now; protection kept it clean.");
                        } else if headroom > 0.05 {
                            ui.label(RichText::new(format!("May clip by {}", ui::db_text(headroom))).font(semibold(12.5)).color(ui::warning(pal)))
                                .on_hover_text("Loud music can go over full scale. Protection will catch it; Auto preamp avoids it.");
                        }
                    });
                });
            });
        if changed {
            self.eq_changed(now);
        }
    }

    // ------------------------------------------------------------ settings page

    fn settings_page(&mut self, ui: &mut Ui) {
        let pal = self.pal.clone();
        let ctx = ui.ctx().clone();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(760.0);
            ui.label(RichText::new("Settings").font(semibold(22.0)).color(pal.text));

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

            widgets::group_label(ui, &pal, "Engine");
            let status = self.engine.status();
            widgets::card(ui, &pal, |ui| {
                let (dot, summary, _) = self.status_summary(&status);
                let ok = dot == pal.success || dot == pal.faint;
                widgets::row(ui, &pal, "Status", &summary, |ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 5.0, dot);
                });
                widgets::divider(ui, &pal);
                let device = status.device.as_ref().map(|d| d.name.as_str()).unwrap_or("none");
                widgets::info_row(
                    ui,
                    &pal,
                    "Default playback device",
                    &format!("{device}: MotionEQ {}", if status.on_device { "is installed on it" } else { "is not installed on it" }),
                );
                widgets::divider(ui, &pal);
                let link = if self.engine.connected() {
                    format!("Connected: {}", motioneq_ipc::live::live_path().display())
                } else {
                    self.engine.live_error.clone().unwrap_or_else(|| "Not connected".into())
                };
                widgets::info_row(ui, &pal, "Live link", &link);
                if !ok || !status.registered {
                    widgets::divider(ui, &pal);
                    widgets::info_row(
                        ui,
                        &pal,
                        "Installing the engine",
                        "Run motioneq-installer in an administrator PowerShell: `install <device>` (add --replace if the device \
                         already has another effect such as Equalizer APO). A one-click installer comes with MotionHub packaging.",
                    );
                }
            });

            widgets::group_label(ui, &pal, "About");
            widgets::card(ui, &pal, |ui| {
                widgets::info_row(ui, &pal, &format!("MotionEQ {}", crate::VERSION), &format!("Settings: {}", Settings::path().display()));
            });
            ui.add_space(30.0);
        });
    }

    // ------------------------------------------------------------ overlays

    fn draw_toast(&mut self, ctx: &egui::Context, now: f64) {
        let Some(t) = &self.toast else { return };
        let age = now - t.since;
        if age > TOAST_SECS {
            self.toast = None;
            return;
        }
        let appear = if self.reduced {
            1.0
        } else {
            let a_in = anim::ease_out_cubic(((age / TOAST_FADE) as f32).clamp(0.0, 1.0));
            let a_out = (((TOAST_SECS - age) / TOAST_FADE) as f32).clamp(0.0, 1.0);
            a_in.min(a_out)
        };
        let pal = self.pal.clone();
        let (text, detail, has_undo) = (t.text.clone(), t.detail.clone(), t.undo.is_some());
        if ui::toast(ctx, &pal, &text, &detail, has_undo.then_some("Undo"), appear) {
            if let Some(before) = self.toast.take().and_then(|t| t.undo) {
                self.settings.eq = before;
                self.mode_since = now;
                self.eq_changed(now);
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(if appear < 1.0 { 16 } else { 250 }));
    }

    /// A soft highlight while a file is dragged over the window.
    fn draw_drop_hint(&self, ctx: &egui::Context) {
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let t = ctx.animate_bool_with_time(egui::Id::unique("drop-hint"), hovering, if self.reduced { 0.0 } else { 0.18 });
        if t <= 0.0 {
            return;
        }
        let pal = &self.pal;
        let rect = ctx.content_rect().shrink(14.0);
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop-layer")));
        painter.rect_filled(rect, CornerRadius::same(18), pal.background.gamma_multiply(0.82 * t));
        painter.rect_stroke(rect, CornerRadius::same(18), Stroke::new(2.0, pal.accent.gamma_multiply(t)), egui::StrokeKind::Inside);
        painter.text(rect.center() - vec2(0.0, 12.0), egui::Align2::CENTER_CENTER, "Drop to import", semibold(22.0), pal.text.gamma_multiply(t));
        painter.text(
            rect.center() + vec2(0.0, 18.0),
            egui::Align2::CENTER_CENTER,
            "AutoEQ ParametricEQ / GraphicEQ, Equalizer APO or Peace .txt",
            regular(13.0),
            pal.muted.gamma_multiply(t),
        );
        if t < 1.0 || hovering {
            ctx.request_repaint();
        }
    }
}

/// File text as UTF-8, or UTF-16 with a byte-order mark (Notepad's
/// "Unicode"), or Windows-1252-ish bytes as a last resort.
fn decode_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let words: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&words);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let words: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&words);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|b| *b as char).collect(),
    }
}

/// A theme swatch: the theme's background with its accent and text colours.
fn theme_tile(ui: &mut Ui, pal: &Palette, t: &Theme, selected: bool, reduced: bool) -> egui::Response {
    let tp = Palette::from_theme(t);
    let (rect, resp) = ui.allocate_exact_size(vec2(132.0, 64.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), if reduced { 0.0 } else { 0.12 });
    let sel = ui.ctx().animate_bool_with_time(resp.id.with("sel"), selected, if reduced { 0.0 } else { 0.2 });
    let r = rect.shrink(1.0 - hover);
    let p = ui.painter();
    p.rect_filled(r.translate(vec2(0.0, 2.0)), CornerRadius::same(12), pal.shadow.gamma_multiply(0.35 * hover));
    p.rect_filled(r, CornerRadius::same(12), tp.background);
    p.rect_stroke(r, CornerRadius::same(12), Stroke::new(1.0 + 1.5 * sel, mix(pal.border, pal.accent, sel)), egui::StrokeKind::Inside);
    p.circle_filled(pos2(r.left() + 20.0, r.top() + 22.0), 7.0, tp.accent);
    p.rect_filled(
        Rect::from_min_size(pos2(r.left() + 34.0, r.top() + 18.0), vec2(54.0, 8.0)),
        CornerRadius::same(4),
        mix(tp.background, tp.surface, 0.9),
    );
    p.text(pos2(r.left() + 14.0, r.bottom() - 16.0), egui::Align2::LEFT_CENTER, &t.name, semibold(13.0), tp.text);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn parse_animations(s: Option<&str>) -> Option<Animations> {
    match s {
        Some("full") => Some(Animations::Full),
        Some("reduced") => Some(Animations::Reduced),
        Some("auto") => Some(Animations::Auto),
        _ => None,
    }
}

fn animations_name(a: Animations) -> &'static str {
    match a {
        Animations::Auto => "auto",
        Animations::Full => "full",
        Animations::Reduced => "reduced",
    }
}

impl eframe::App for EqApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.glass {
            [0.0; 4] // let Mica show through
        } else {
            self.pal.background.to_normalized_gamma_f32()
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let dt = ((now - self.last_frame) as f32).clamp(0.0, 0.1);
        self.last_frame = now;
        self.follow_suite(&ctx);
        self.step_theme_fade(&ctx, now);
        self.handle_import_input(&ctx, now);

        // Engine feedback: meter and clipping indicator.
        self.live = self.engine.tick(now);
        self.meter = self.live.peak.max(self.meter * (-dt * 5.0).exp());
        if self.meter < 1e-5 {
            self.meter = 0.0;
        }
        if self.live.clipped {
            self.clip_until = now + 1.5;
        }

        // Debounced save of the settings file.
        if let Some(at) = self.save_at {
            if now >= at {
                self.settings.save();
                self.save_at = None;
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && self.view == View::Settings {
            self.go(View::Eq, now);
        }

        let fill = self.content_fill();
        egui::Panel::top("header")
            .exact_size(66.0)
            .frame(egui::Frame::new().fill(fill).inner_margin(Margin::symmetric(26, 0)))
            .show(ui, |ui| {
                let r = ui.max_rect().expand2(vec2(26.0, 0.0));
                ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, self.pal.border));
                self.header(ui, now);
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(fill).inner_margin(Margin { left: 28, right: 28, top: 18, bottom: 20 }))
            .show(ui, |ui| {
                let t = anim::progress(now, self.view_since, PAGE_SECS, self.reduced);
                if t < 1.0 {
                    ctx.request_repaint();
                }
                let e = anim::ease_out_cubic(t);
                ui.set_opacity(e);
                let drift = (1.0 - e) * 14.0;
                let rect = ui.available_rect_before_wrap().translate(vec2(0.0, drift));
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| match self.view {
                    View::Eq => self.eq_page(ui, now, dt),
                    View::Settings => self.settings_page(ui),
                });
            });

        self.draw_toast(&ctx, now);
        self.draw_drop_hint(&ctx);

        // Wake up for the next timed job (save, flush, status, meter decay).
        let mut next: Option<f64> = self.save_at;
        if let Some(d) = self.engine.next_due() {
            next = Some(next.map_or(d, |n| n.min(d)));
        }
        if self.meter > 0.0 || self.file_rx.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(40));
        } else if let Some(at) = next {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((at - now).max(0.01)));
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(1000));
    }
}

impl Drop for EqApp {
    fn drop(&mut self) {
        self.settings.save();
        self.engine.flush_now();
    }
}

#[cfg(test)]
mod tests {
    use super::decode_text;

    #[test]
    fn decodes_common_text_encodings() {
        assert_eq!(decode_text(b"Preamp: -6 dB"), "Preamp: -6 dB");
        let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("Preamp".encode_utf16().flat_map(|w| w.to_le_bytes())).collect();
        assert_eq!(decode_text(&utf16), "Preamp");
        assert_eq!(decode_text(&[0x50, 0xB0]), "P°");
    }
}
