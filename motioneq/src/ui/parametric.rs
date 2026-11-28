//! Parametric EQ: an interactive response graph with one draggable point per
//! filter, and an editor for the selected filter.
//!
//! Graph controls:
//! * drag a point: frequency (left/right) and gain (up/down)
//! * mouse wheel over a point: width (Q)
//! * double-click empty space: add a peak filter there
//! * right-click a point: type, on/off, delete; Delete key removes the
//!   selected filter
//!
//! Points glide when values change from elsewhere (import, undo, typing);
//! new filters pop in. Curves are drawn from the gliding values so the
//! picture always moves as one.

use std::collections::HashMap;

use crate::settings::{next_id, Kind, ParamFilter};
use crate::ui::{caption, db_text, value_pill};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, Mesh, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui};
use motion_ui::anim::{self, Follow};
use motion_ui::style::{mix, regular, semibold, Palette};
use motion_ui::widgets::{self, ButtonKind};
use motioneq_dsp::{biquad::Coeffs, response, MAX_FILTERS};

const F_LO: f32 = 20.0;
const F_HI: f32 = 20_000.0;
/// The graph shows ±this many dB.
pub const VIEW_DB: f32 = 18.0;
const LEFT_GUTTER: f32 = 40.0;
const BOTTOM_GUTTER: f32 = 24.0;
const TOP_PAD: f32 = 14.0;
const POP_SECS: f64 = 0.32;
/// Slider view: room for the row labels (Freq, Gain, Q, Type) on the left.
const S_LABELS: f32 = 48.0;
/// Slider view: narrowest column (the row scrolls sideways beyond this).
const MIN_COL_W: f32 = 82.0;
/// Slider view: always at least this many columns, like Peace.
const MIN_COLUMNS: usize = 10;
/// Slider view: the boxes under each slider.
const S_ROWS: f32 = 4.0;
const S_ROW_H: f32 = 28.0;
const RATE: f64 = response::GRAPH_SAMPLE_RATE;

struct Point {
    x: Follow,
    y: Follow,
    born: f64,
}

#[derive(Default)]
pub struct ParametricView {
    pub selected: Option<u32>,
    dragging: Option<(u32, egui::Vec2)>,
    points: HashMap<u32, Point>,
    hovered: Option<u32>,
    /// Slider view: knob heights (points), gliding like the graphic EQ's.
    knobs: HashMap<u32, Follow>,
    slider_drag: Option<u32>,
}

#[derive(Clone, Copy)]
struct Axes {
    plot: Rect,
}

impl Axes {
    fn x_of(&self, f: f32) -> f32 {
        self.plot.left() + self.plot.width() * (f.max(1.0) / F_LO).ln() / (F_HI / F_LO).ln()
    }
    fn f_of(&self, x: f32) -> f32 {
        F_LO * (F_HI / F_LO).powf((x - self.plot.left()) / self.plot.width())
    }
    fn y_of(&self, db: f32) -> f32 {
        self.plot.center().y - db.clamp(-VIEW_DB, VIEW_DB) / VIEW_DB * (self.plot.height() / 2.0)
    }
    fn db_of(&self, y: f32) -> f32 {
        ((self.plot.center().y - y) / (self.plot.height() / 2.0) * VIEW_DB).clamp(-VIEW_DB, VIEW_DB)
    }
}

/// Where a filter's point sits vertically, in dB: on its own curve at its
/// frequency. Peaks: their gain. Shelves: half their gain (an RBJ shelf is
/// exactly half-way at its corner). Low/high pass: 20·log10(Q) (their
/// level at the corner). Notch: the 0 dB line.
fn handle_db(f: &ParamFilter) -> f32 {
    match f.kind {
        Kind::Peak => f.gain,
        Kind::LowShelf | Kind::HighShelf => f.gain / 2.0,
        Kind::LowPass | Kind::HighPass => 20.0 * f.q.max(0.01).log10(),
        Kind::Notch => 0.0,
    }
}

/// The inverse of `handle_db` for vertical dragging. Returns true if it
/// changed the filter. Passes take their Q (resonance) from the height.
fn drag_to_db(f: &mut ParamFilter, db: f32) -> bool {
    let old = (f.gain, f.q);
    match f.kind {
        Kind::Peak => f.gain = snap_gain(db),
        Kind::LowShelf | Kind::HighShelf => f.gain = snap_gain(db * 2.0).clamp(-24.0, 24.0),
        Kind::LowPass | Kind::HighPass => f.q = ((10f32.powf(db / 20.0)).clamp(0.1, 30.0) * 100.0).round() / 100.0,
        Kind::Notch => {}
    }
    old != (f.gain, f.q)
}

fn snap_gain(db: f32) -> f32 {
    let g = (db * 10.0).round() / 10.0;
    if g.abs() < 0.2 {
        0.0
    } else {
        g
    }
}

/// Tidy rounding for dragged values.
fn round_freq(f: f32) -> f32 {
    let f = f.clamp(F_LO, F_HI);
    if f < 100.0 {
        (f * 10.0).round() / 10.0
    } else if f < 1000.0 {
        f.round()
    } else {
        (f / 10.0).round() * 10.0
    }
}

pub fn freq_text(f: f32) -> String {
    if f >= 1000.0 {
        let k = f / 1000.0;
        if k >= 10.0 {
            format!("{k:.1} kHz")
        } else {
            format!("{k:.2} kHz")
        }
    } else if f < 100.0 {
        format!("{f:.1} Hz")
    } else {
        format!("{f:.0} Hz")
    }
}

impl ParametricView {
    /// The graph. Returns true when a filter changed.
    #[allow(clippy::too_many_arguments)]
    pub fn graph(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        reduced: bool,
        filters: &mut Vec<ParamFilter>,
        bypass_t: f32,
        now: f64,
        dt: f32,
    ) -> bool {
        let rect = ui.available_rect_before_wrap();
        let bg = ui.allocate_rect(rect, Sense::click());
        let ax = Axes {
            plot: Rect::from_min_max(
                pos2(rect.left() + LEFT_GUTTER, rect.top() + TOP_PAD),
                pos2(rect.right() - 8.0, rect.bottom() - BOTTOM_GUTTER),
            ),
        };
        let dim = 1.0 - 0.55 * bypass_t;
        let painter = ui.painter_at(rect);
        let mut changed = false;

        // Forget points whose filters are gone; give new filters a point.
        self.points.retain(|id, _| filters.iter().any(|f| f.id == *id));
        for f in filters.iter() {
            self.points.entry(f.id).or_insert_with(|| Point { x: Follow::default(), y: Follow::default(), born: now });
        }
        if self.selected.is_some_and(|s| !filters.iter().any(|f| f.id == s)) {
            self.selected = None;
        }

        self.draw_grid(&painter, pal, ax, rect);

        // ---------------------------------------------------------------- input
        self.hovered = None;
        let mut remove: Option<u32> = None;
        // Later filters sit on top, so they get the pointer first.
        for idx in (0..filters.len()).rev() {
            let id = filters[idx].id;
            let target = pos2(ax.x_of(filters[idx].freq), ax.y_of(handle_db(&filters[idx])));
            let shown = self.points.get(&id).map(|p| pos2(p.x.value, p.y.value)).filter(|p| p.x.is_finite() && p.x != 0.0).unwrap_or(target);
            let hit = Rect::from_center_size(shown, vec2(28.0, 28.0));
            let resp = ui.interact(hit, egui::Id::unique(("pfilter", id)), Sense::click_and_drag());
            if resp.hovered() && self.hovered.is_none() {
                self.hovered = Some(id);
            }
            if resp.drag_started() || resp.clicked() {
                self.selected = Some(id);
            }
            if resp.drag_started() {
                let grab = resp.interact_pointer_pos().map(|p| p - shown).unwrap_or_default();
                self.dragging = Some((id, grab));
            }
            if let (true, Some((drag_id, grab)), Some(p)) = (resp.dragged(), self.dragging, resp.interact_pointer_pos()) {
                if drag_id == id {
                    let p = p - grab;
                    let f = &mut filters[idx];
                    let nf = round_freq(ax.f_of(p.x.clamp(ax.plot.left(), ax.plot.right())));
                    if f.freq != nf {
                        f.freq = nf;
                        changed = true;
                    }
                    changed |= drag_to_db(f, ax.db_of(p.y));
                }
            }
            if resp.drag_stopped() {
                self.dragging = None;
            }
            if resp.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if scroll.abs() > 0.5 {
                    let f = &mut filters[idx];
                    let nq = (f.q * 1.06f32.powf(scroll.signum())).clamp(0.1, 30.0);
                    f.q = (nq * 100.0).round() / 100.0;
                    self.selected = Some(id);
                    changed = true;
                }
            }
            let mut menu_changed = false;
            resp.context_menu(|ui| {
                self.selected = Some(id);
                ui.set_min_width(170.0);
                let f = &mut filters[idx];
                for k in Kind::ALL {
                    if ui.radio(f.kind == k, k.name()).clicked() && f.kind != k {
                        f.kind = k;
                        menu_changed = true;
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button(if f.enabled { "Turn off" } else { "Turn on" }).clicked() {
                    f.enabled = !f.enabled;
                    menu_changed = true;
                    ui.close();
                }
                if ui.button("Delete").clicked() {
                    remove = Some(id);
                    ui.close();
                }
            });
            changed |= menu_changed;
            let _ = resp.on_hover_cursor(egui::CursorIcon::Grab);
        }
        if let Some(id) = remove {
            filters.retain(|f| f.id != id);
            changed = true;
        }

        // Background: click deselects, double-click adds a peak there.
        if bg.double_clicked() && self.hovered.is_none() {
            if let Some(p) = bg.interact_pointer_pos() {
                if ax.plot.expand(6.0).contains(p) && filters.len() < MAX_FILTERS {
                    let f = ParamFilter {
                        kind: Kind::Peak,
                        freq: round_freq(ax.f_of(p.x)),
                        gain: snap_gain(ax.db_of(p.y)),
                        q: 1.0,
                        enabled: true,
                        id: next_id(),
                    };
                    self.selected = Some(f.id);
                    filters.push(f);
                    changed = true;
                }
            }
        } else if bg.clicked() && self.hovered.is_none() {
            self.selected = None;
        }
        // Delete key removes the selected filter (when not typing).
        if let Some(sel) = self.selected {
            let typing = ui.ctx().egui_wants_keyboard_input();
            if !typing && ui.input(|i| i.key_pressed(egui::Key::Delete)) {
                filters.retain(|f| f.id != sel);
                self.selected = None;
                changed = true;
            }
        }

        // ---------------------------------------------------------------- glide
        let mut moving = false;
        for f in filters.iter() {
            let target = pos2(ax.x_of(f.freq), ax.y_of(handle_db(f)));
            if let Some(p) = self.points.get_mut(&f.id) {
                let dragged = self.dragging.is_some_and(|(d, _)| d == f.id);
                if dragged || p.x.value == 0.0 {
                    p.x.snap(target.x);
                    p.y.snap(target.y);
                } else {
                    moving |= p.x.update(target.x, dt, reduced);
                    moving |= p.y.update(target.y, dt, reduced);
                }
            }
        }

        // ---------------------------------------------------------------- curves
        let steps = ((ax.plot.width() / 3.0) as usize).max(40);
        let xs: Vec<f32> = (0..=steps).map(|s| ax.plot.left() + ax.plot.width() * s as f32 / steps as f32).collect();
        let fs: Vec<f64> = xs.iter().map(|x| ax.f_of(*x) as f64).collect();
        let mut total = vec![0f32; fs.len()];
        let mut selected_curve: Option<Vec<f32>> = None;
        let faint = mix(pal.accent, pal.text, 0.35).gamma_multiply(0.38 * dim);
        for f in filters.iter() {
            if !f.enabled {
                continue;
            }
            // Draw from the gliding point so curve and point move together.
            let mut shown = f.clone();
            if let Some(p) = self.points.get(&f.id).filter(|p| p.x.value != 0.0) {
                shown.freq = ax.f_of(p.x.value);
                let _ = drag_to_db(&mut shown, ax.db_of(p.y.value));
            }
            let c = Coeffs::design(f.kind.dsp(), shown.freq as f64, shown.gain as f64, shown.q as f64, RATE);
            let own: Vec<f32> = fs.iter().map(|fr| c.magnitude_db(*fr, RATE) as f32).collect();
            for (t, v) in total.iter_mut().zip(&own) {
                *t += *v;
            }
            let pts: Vec<Pos2> = xs.iter().zip(&own).map(|(x, v)| pos2(*x, ax.y_of(*v))).collect();
            if Some(f.id) == self.selected {
                selected_curve = Some(own);
            } else {
                painter.add(Shape::line(pts, Stroke::new(1.2, faint)));
            }
        }
        if let Some(own) = selected_curve {
            let pts: Vec<Pos2> = xs.iter().zip(&own).map(|(x, v)| pos2(*x, ax.y_of(*v))).collect();
            fill_to_zero(&painter, &pts, ax.y_of(0.0), pal.accent.gamma_multiply(0.16 * dim), pal.accent.gamma_multiply(0.03 * dim));
            painter.add(Shape::line(pts, Stroke::new(1.5, pal.accent.gamma_multiply(0.75 * dim))));
        }
        let total_pts: Vec<Pos2> = xs.iter().zip(&total).map(|(x, v)| pos2(*x, ax.y_of(*v))).collect();
        fill_to_zero(&painter, &total_pts, ax.y_of(0.0), pal.accent.gamma_multiply(0.12 * dim), Color32::TRANSPARENT);
        painter.add(Shape::line(total_pts, Stroke::new(2.4, pal.accent.gamma_multiply(dim))));

        // ---------------------------------------------------------------- points
        let mut popping = false;
        for (n, f) in filters.iter().enumerate() {
            let Some(p) = self.points.get(&f.id) else { continue };
            let pos = pos2(p.x.value, p.y.value);
            let pop = anim::progress(now, p.born, POP_SECS, reduced);
            popping |= pop < 1.0;
            let scale = anim::ease_out_back(pop);
            let sel = Some(f.id) == self.selected;
            let hot = self.hovered == Some(f.id) || self.dragging.is_some_and(|(d, _)| d == f.id);
            let h = ui.ctx().animate_bool_with_time(egui::Id::unique(("pf-hot", f.id)), hot || sel, if reduced { 0.0 } else { 0.14 });
            let r = (9.0 + 2.5 * h) * scale;
            if r <= 0.5 {
                continue;
            }
            let alpha = if f.enabled { dim } else { 0.45 * dim };
            painter.circle_filled(pos + vec2(0.0, 1.5), r + 1.5, Color32::from_black_alpha((70.0 * alpha) as u8));
            let fill = if sel { pal.accent } else { mix(widgets::card_fill(pal), pal.accent, 0.12 + 0.18 * h) };
            painter.circle_filled(pos, r, fill.gamma_multiply(alpha));
            painter.circle_stroke(pos, r, Stroke::new(2.0, pal.accent.gamma_multiply(alpha)));
            if scale > 0.6 {
                let text_col = if sel { pal.on_accent } else { pal.text };
                painter.text(pos, Align2::CENTER_CENTER, format!("{}", n + 1), semibold(11.0), text_col.gamma_multiply(alpha));
            }
        }

        // Value pill for the hovered/dragged/selected point.
        let pill_id = self.dragging.map(|(d, _)| d).or(self.hovered);
        if let Some(id) = pill_id {
            if let (Some(f), Some(p)) = (filters.iter().find(|f| f.id == id), self.points.get(&id)) {
                let pos = pos2(p.x.value, p.y.value);
                let mut text = format!("{} · {}", f.kind.name(), freq_text(f.freq));
                if f.kind.uses_gain() {
                    text.push_str(&format!(" · {}", db_text(f.gain)));
                }
                text.push_str(&format!(" · Q {:.2}", f.q));
                let above = pos.y - 30.0 > rect.top();
                let at = pos2(pos.x.clamp(ax.plot.left() + 90.0, ax.plot.right() - 90.0), if above { pos.y - 28.0 } else { pos.y + 28.0 });
                value_pill(&painter, pal, at, &text, 1.0);
            }
        }

        // Empty state.
        if filters.is_empty() {
            painter.text(
                ax.plot.center() - vec2(0.0, 26.0),
                Align2::CENTER_CENTER,
                "Double-click anywhere to add a filter",
                semibold(15.0),
                pal.muted,
            );
            painter.text(
                ax.plot.center(),
                Align2::CENTER_CENTER,
                "or import an AutoEQ / Equalizer APO file (Import, drag it here, or Ctrl+V its text)",
                regular(12.5),
                pal.faint,
            );
        }

        if moving || popping || self.dragging.is_some() {
            ui.ctx().request_repaint();
        }
        changed
    }

    /// Peace-style slider columns: one column per filter in filter order,
    /// each with its slider (drag for gain, double-click resets to 0 dB, the
    /// wheel nudges) and its own Freq / Gain / Q / Type boxes underneath.
    /// There are always at least 10 columns: empty ones show a "+" that adds
    /// a filter. Right-click a column to turn it off or delete it. Scrolls
    /// sideways when there are more columns than fit. Returns true when a
    /// filter changed.
    #[allow(clippy::too_many_arguments)]
    pub fn sliders(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        reduced: bool,
        filters: &mut Vec<ParamFilter>,
        bypass_t: f32,
        now: f64,
        dt: f32,
    ) -> bool {
        let _ = now;
        let outer = ui.available_rect_before_wrap();
        let columns = (filters.len() + usize::from(filters.len() < MAX_FILTERS)).max(MIN_COLUMNS);
        let content_w = (S_LABELS + columns as f32 * MIN_COL_W).max(outer.width());
        let scrolls = content_w > outer.width() + 1.0;
        let height = outer.height() - if scrolls { 12.0 } else { 0.0 };
        let mut changed = false;
        egui::ScrollArea::horizontal().id_salt("pslider-scroll").auto_shrink([false, false]).show(ui, |ui| {
            let (rect, bg) = ui.allocate_exact_size(vec2(content_w, height), Sense::click());
            changed = self.slider_columns(ui, rect, bg, pal, reduced, filters, bypass_t, dt, columns);
        });
        changed
    }

    #[allow(clippy::too_many_arguments)]
    fn slider_columns(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        bg: egui::Response,
        pal: &Palette,
        reduced: bool,
        filters: &mut Vec<ParamFilter>,
        bypass_t: f32,
        dt: f32,
        columns: usize,
    ) -> bool {
        let painter = ui.painter_at(rect);
        let dim = 1.0 - 0.55 * bypass_t;
        let mut changed = false;

        // Layout: slider area on top, a number row, then four rows of boxes.
        let rows_top = rect.bottom() - S_ROWS * S_ROW_H;
        let plot = Rect::from_min_max(pos2(rect.left() + S_LABELS, rect.top() + 18.0), pos2(rect.right() - 4.0, rows_top - 34.0));
        let half = plot.height() / 2.0;
        let zero_y = plot.center().y;
        let y_of = |db: f32| zero_y - db.clamp(-VIEW_DB, VIEW_DB) / VIEW_DB * half;
        let db_of = |y: f32| ((zero_y - y) / half * VIEW_DB).clamp(-VIEW_DB, VIEW_DB);
        let col_w = plot.width() / columns as f32;
        let col_x = |i: usize| plot.left() + (i as f32 + 0.5) * col_w;
        let row_y = |r: usize| rows_top + (r as f32 + 0.5) * S_ROW_H;

        // Grid and labels.
        for db in [18.0, 12.0, 6.0, 0.0, -6.0, -12.0, -18.0] {
            let y = y_of(db);
            let stroke = if db == 0.0 { Stroke::new(1.0, mix(pal.border, pal.text, 0.18)) } else { Stroke::new(1.0, pal.border) };
            painter.hline(plot.x_range(), y, stroke);
            let label = if db == 0.0 { "0".to_string() } else if db > 0.0 { format!("+{db:.0}") } else { format!("\u{2212}{:.0}", -db) };
            caption(&painter, pal, pos2(rect.left() + S_LABELS - 12.0, y), Align2::RIGHT_CENTER, &label);
        }
        for (r, label) in ["Freq", "Gain", "Q", "Type"].iter().enumerate() {
            painter.text(pos2(rect.left() + 4.0, row_y(r)), Align2::LEFT_CENTER, *label, semibold(11.5), pal.muted);
        }
        painter.hline(rect.left()..=rect.right(), rows_top - 4.0, Stroke::new(1.0, pal.border));

        self.knobs.retain(|id, _| filters.iter().any(|f| f.id == *id));
        let mut hovered: Option<u32> = None;
        let mut remove: Option<u32> = None;
        let mut add_at: Option<usize> = None;
        let track_col = mix(pal.surface, pal.text, 0.10);
        let mut moving = false;

        for c in 0..columns {
            let x = col_x(c);
            let Some(f) = filters.get_mut(c) else {
                // An empty slot: a faint track and a "+" that adds a filter.
                let track = Rect::from_center_size(pos2(x, plot.center().y), vec2(4.0, plot.height()));
                painter.rect_filled(track, CornerRadius::same(2), track_col.gamma_multiply(0.35));
                if c == filters.len() && filters.len() < MAX_FILTERS || c > filters.len() {
                    let b = Rect::from_center_size(pos2(x, zero_y), vec2(28.0, 28.0));
                    let resp = ui.interact(b, egui::Id::unique(("pslot", c)), Sense::click());
                    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
                    painter.circle_filled(b.center(), 13.0 + h, mix(widgets::card_fill(pal), pal.accent, 0.1 + 0.4 * h));
                    painter.circle_stroke(b.center(), 13.0 + h, Stroke::new(1.5, pal.accent.gamma_multiply(0.5 + 0.5 * h)));
                    painter.text(b.center(), Align2::CENTER_CENTER, "+", semibold(16.0), mix(pal.muted, pal.text, h));
                    if resp.on_hover_text("Add a filter").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && filters.len() < MAX_FILTERS {
                        add_at = Some(c);
                    }
                }
                continue;
            };
            let id = f.id;

            // ---- slider
            let area = Rect::from_x_y_ranges(x - col_w / 2.0..=x + col_w / 2.0, plot.top() - 10.0..=plot.bottom() + 30.0);
            let resp = ui.interact(area, egui::Id::unique(("pslider", id)), Sense::click_and_drag());
            if resp.hovered() || resp.dragged() {
                hovered = Some(id);
            }
            if resp.clicked() || resp.drag_started() {
                self.selected = Some(id);
            }
            if resp.drag_started() {
                self.slider_drag = Some(id);
            }
            if f.kind.uses_gain() {
                if resp.double_clicked() {
                    if f.gain != 0.0 {
                        f.gain = 0.0;
                        changed = true;
                    }
                } else if resp.dragged() || resp.clicked() {
                    if let Some(p) = resp.interact_pointer_pos() {
                        let g = snap_gain(db_of(p.y));
                        if f.gain != g {
                            f.gain = g;
                            changed = true;
                        }
                    }
                }
                if resp.hovered() && !resp.dragged() {
                    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                    if scroll.abs() > 0.5 {
                        f.gain = snap_gain((f.gain + scroll.signum() * 0.5).clamp(-VIEW_DB, VIEW_DB));
                        self.selected = Some(id);
                        changed = true;
                    }
                }
            }
            if resp.drag_stopped() {
                self.slider_drag = None;
            }
            let mut menu_changed = false;
            resp.context_menu(|ui| {
                self.selected = Some(id);
                ui.set_min_width(150.0);
                if ui.button(if f.enabled { "Turn off" } else { "Turn on" }).clicked() {
                    f.enabled = !f.enabled;
                    menu_changed = true;
                    ui.close();
                }
                if ui.button("Delete").clicked() {
                    remove = Some(id);
                    ui.close();
                }
            });
            changed |= menu_changed;
            let _ = resp.on_hover_cursor(if f.kind.uses_gain() { egui::CursorIcon::ResizeVertical } else { egui::CursorIcon::PointingHand });

            // ---- drawing
            let sel = Some(id) == self.selected;
            let hot = hovered == Some(id) || self.slider_drag == Some(id);
            let h = ui.ctx().animate_bool_with_time(egui::Id::unique(("ps-hot", id)), hot, if reduced { 0.0 } else { 0.14 });
            let s = ui.ctx().animate_bool_with_time(egui::Id::unique(("ps-sel", id)), sel, if reduced { 0.0 } else { 0.18 });
            let alpha = if f.enabled { dim } else { 0.45 * dim };
            if h > 0.01 || s > 0.01 {
                let hl = Rect::from_x_y_ranges(x - col_w / 2.0 + 3.0..=x + col_w / 2.0 - 3.0, plot.top() - 12.0..=rect.bottom() - 2.0);
                let fill = mix(pal.selection.gamma_multiply(h), pal.accent.gamma_multiply(0.12), s);
                painter.rect_filled(hl, CornerRadius::same(10), fill);
            }
            let track = Rect::from_center_size(pos2(x, plot.center().y), vec2(4.0, plot.height()));
            painter.rect_filled(track, CornerRadius::same(2), track_col.gamma_multiply(alpha));
            if f.kind.uses_gain() {
                let target = y_of(f.gain);
                let k = self.knobs.entry(id).or_default();
                if self.slider_drag == Some(id) {
                    k.snap(target);
                } else {
                    moving |= k.update(target, dt, reduced);
                }
                let ky = k.value;
                let fill = Rect::from_x_y_ranges(track.x_range(), zero_y.min(ky)..=zero_y.max(ky));
                painter.rect_filled(fill, CornerRadius::same(2), pal.accent.gamma_multiply(alpha));
                let r = 8.0 + 2.0 * h.max(s);
                let knob = pos2(x, ky);
                painter.circle_filled(knob + vec2(0.0, 1.5), r + 1.0, Color32::from_black_alpha((60.0 * alpha) as u8));
                painter.circle_filled(knob, r, if sel { pal.accent.gamma_multiply(alpha) } else { mix(Color32::WHITE, pal.surface, 1.0 - dim).gamma_multiply(alpha.max(0.5)) });
                painter.circle_stroke(knob, r, Stroke::new(2.0, pal.accent.gamma_multiply(alpha)));
            } else {
                let tag = Rect::from_center_size(pos2(x, zero_y), vec2((col_w - 16.0).clamp(26.0, 50.0), 20.0));
                painter.rect_filled(tag, CornerRadius::same(10), mix(widgets::card_fill(pal), pal.accent, 0.15 + 0.35 * s).gamma_multiply(alpha.max(0.5)));
                painter.rect_stroke(tag, CornerRadius::same(10), Stroke::new(1.5, pal.accent.gamma_multiply(alpha)), egui::StrokeKind::Inside);
                painter.text(tag.center(), Align2::CENTER_CENTER, short_kind(f.kind), semibold(10.5), pal.text.gamma_multiply(alpha.max(0.6)));
            }
            painter.text(
                pos2(x, plot.bottom() + 17.0),
                Align2::CENTER_CENTER,
                format!("{}", c + 1),
                semibold(12.0),
                (if sel || h > 0.5 { pal.text } else { pal.muted }).gamma_multiply(alpha.max(0.6)),
            );

            // ---- the boxes under the slider (Peace's rows)
            let cell = |r: usize| Rect::from_center_size(pos2(x, row_y(r)), vec2(col_w - 8.0, S_ROW_H - 6.0));
            let field = |ui: &mut Ui, r: Rect, value: &mut f32, range: std::ops::RangeInclusive<f32>, speed: f64, decimals: usize, enabled: bool| -> egui::Response {
                ui.scope_builder(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::centered_and_justified(egui::Direction::TopDown)), |ui| {
                    ui.add_enabled(
                        enabled,
                        egui::DragValue::new(value).range(range).speed(speed).fixed_decimals(decimals).update_while_editing(false),
                    )
                })
                .inner
            };
            let freq_dec = if f.freq < 1000.0 { 1 } else { 0 };
            let freq_speed = (f.freq * 0.004).max(0.1) as f64;
            let q_speed = (f.q * 0.01).max(0.005) as f64;
            let uses_gain = f.kind.uses_gain();
            let r1 = field(ui, cell(0), &mut f.freq, 20.0..=20000.0, freq_speed, freq_dec, true).on_hover_text("Frequency (Hz): drag sideways or click to type");
            let r2 = field(ui, cell(1), &mut f.gain, -24.0..=24.0, 0.05, 1, uses_gain).on_hover_text("Gain (dB)");
            let r3 = field(ui, cell(2), &mut f.q, 0.1..=30.0, q_speed, 2, true).on_hover_text("Q (width): higher is narrower");
            for r in [&r1, &r2, &r3] {
                if r.changed() {
                    changed = true;
                }
                if r.gained_focus() || r.drag_started() || r.clicked() {
                    self.selected = Some(id);
                }
            }
            let kind_rect = cell(3);
            ui.scope_builder(egui::UiBuilder::new().max_rect(kind_rect), |ui| {
                egui::ComboBox::from_id_salt(("pkind-col", id))
                    .selected_text(RichText::new(short_kind(f.kind)).font(semibold(11.5)))
                    .width(kind_rect.width())
                    .show_ui(ui, |ui| {
                        for k in Kind::ALL {
                            if ui.selectable_label(f.kind == k, k.name()).clicked() && f.kind != k {
                                f.kind = k;
                                changed = true;
                                self.selected = Some(id);
                            }
                        }
                    });
            });
        }

        if let Some(id) = remove {
            filters.retain(|f| f.id != id);
            self.selected = None;
            changed = true;
        }
        if add_at.is_some() {
            let f = ParamFilter { kind: Kind::Peak, freq: pick_free_freq(filters), gain: 0.0, q: 1.0, enabled: true, id: next_id() };
            self.selected = Some(f.id);
            filters.push(f);
            changed = true;
        }
        if bg.clicked() && hovered.is_none() {
            self.selected = None;
        }
        if let Some(sel) = self.selected {
            if !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::Delete)) {
                filters.retain(|f| f.id != sel);
                self.selected = None;
                changed = true;
            }
        }

        // Value pill while dragging a slider.
        if let Some(id) = self.slider_drag {
            if let Some((c, f)) = filters.iter().enumerate().find(|(_, f)| f.id == id) {
                let mut text = format!("{} · {}", f.kind.name(), freq_text(f.freq));
                if f.kind.uses_gain() {
                    text.push_str(&format!(" · {}", db_text(f.gain)));
                }
                text.push_str(&format!(" · Q {:.2}", f.q));
                let ky = self.knobs.get(&id).map(|k| k.value).unwrap_or(zero_y);
                let above = ky - 30.0 > rect.top();
                let at = pos2(col_x(c).clamp(plot.left() + 110.0, plot.right() - 110.0), if above { ky - 28.0 } else { ky + 28.0 });
                value_pill(&painter, pal, at, &text, 1.0);
            }
        }

        if moving || self.slider_drag.is_some() {
            ui.ctx().request_repaint();
        }
        changed
    }

    fn draw_grid(&self, painter: &egui::Painter, pal: &Palette, ax: Axes, rect: Rect) {
        // Minor frequency lines, then labelled major ones.
        for decade in [10.0f32, 100.0, 1000.0, 10000.0] {
            for m in 2..10 {
                let f = decade * m as f32;
                if !(F_LO..=F_HI).contains(&f) {
                    continue;
                }
                let x = ax.x_of(f);
                painter.vline(x, ax.plot.y_range(), Stroke::new(1.0, pal.border.gamma_multiply(0.5)));
            }
        }
        for (f, label) in [(50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1000.0, "1k"), (2000.0, "2k"), (5000.0, "5k"), (10000.0, "10k")] {
            let x = ax.x_of(f);
            painter.vline(x, ax.plot.y_range(), Stroke::new(1.0, pal.border));
            caption(painter, pal, pos2(x, rect.bottom() - BOTTOM_GUTTER / 2.0 + 2.0), Align2::CENTER_CENTER, label);
        }
        caption(painter, pal, pos2(ax.plot.left(), rect.bottom() - BOTTOM_GUTTER / 2.0 + 2.0), Align2::LEFT_CENTER, "20");
        caption(painter, pal, pos2(ax.plot.right(), rect.bottom() - BOTTOM_GUTTER / 2.0 + 2.0), Align2::RIGHT_CENTER, "20k");
        for db in [-18.0, -12.0, -6.0, 0.0, 6.0, 12.0, 18.0] {
            let y = ax.y_of(db);
            let stroke = if db == 0.0 { Stroke::new(1.0, mix(pal.border, pal.text, 0.18)) } else { Stroke::new(1.0, pal.border) };
            painter.hline(ax.plot.x_range(), y, stroke);
            let label = if db == 0.0 { "0".to_string() } else if db > 0.0 { format!("+{db:.0}") } else { format!("\u{2212}{:.0}", -db) };
            caption(painter, pal, pos2(rect.left() + LEFT_GUTTER - 10.0, y), Align2::RIGHT_CENTER, &label);
        }
    }

    /// Chips for every filter plus "Add", then the selected filter's fields.
    /// Returns true when a filter changed.
    pub fn editor(&mut self, ui: &mut Ui, pal: &Palette, reduced: bool, filters: &mut Vec<ParamFilter>) -> bool {
        let mut changed = false;
        // "Add" stays put; the filter chips scroll beside it.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let can_add = filters.len() < MAX_FILTERS;
            let add = widgets::button(ui, pal, "+ Add filter", ButtonKind::Primary)
                .on_hover_text(if can_add { "Add a peak filter in the biggest free gap".to_string() } else { format!("{MAX_FILTERS} filters is the most") });
            if add.clicked() && can_add {
                let freq = pick_free_freq(filters);
                let f = ParamFilter { kind: Kind::Peak, freq, gain: 0.0, q: 1.0, enabled: true, id: next_id() };
                self.selected = Some(f.id);
                filters.push(f);
                changed = true;
            }
            ui.add_space(4.0);
            egui::ScrollArea::horizontal().id_salt("pchips").auto_shrink([false, true]).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (n, f) in filters.iter().enumerate() {
                        let sel = Some(f.id) == self.selected;
                        let label = format!("{}  {} {}", n + 1, short_kind(f.kind), freq_short(f.freq));
                        if chip_button(ui, pal, &label, sel, f.enabled, reduced, f.id).clicked() {
                            self.selected = Some(f.id);
                        }
                    }
                });
            });
        });
        ui.add_space(10.0);

        let Some(sel) = self.selected else {
            ui.label(RichText::new("Select a filter to edit it exactly.").font(regular(12.5)).color(pal.faint));
            return changed;
        };
        let Some(idx) = filters.iter().position(|f| f.id == sel) else { return changed };
        let mut delete = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let f = &mut filters[idx];
            let number = idx + 1;
            ui.label(RichText::new(format!("Filter {number}")).font(semibold(14.0)).color(pal.text));
            ui.add_space(4.0);
            egui::ComboBox::from_id_salt(("pkind", f.id))
                .selected_text(RichText::new(f.kind.name()).font(semibold(13.0)))
                .width(120.0)
                .show_ui(ui, |ui| {
                    for k in Kind::ALL {
                        if ui.selectable_label(f.kind == k, k.name()).clicked() && f.kind != k {
                            f.kind = k;
                            changed = true;
                        }
                    }
                });
            ui.add_space(6.0);
            // Drag speed grows with the value, so every range feels the same.
            let freq_speed = (f.freq * 0.004).max(0.1) as f64;
            let q_speed = (f.q * 0.01).max(0.005) as f64;
            let uses_gain = f.kind.uses_gain();
            changed |= field(ui, pal, "Freq", &mut f.freq, 20.0..=20000.0, freq_speed, " Hz", 1, true);
            changed |= field(ui, pal, "Gain", &mut f.gain, -24.0..=24.0, 0.05, " dB", 1, uses_gain);
            changed |= field(ui, pal, "Q", &mut f.q, 0.1..=30.0, q_speed, "", 2, true);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::button(ui, pal, "Delete", ButtonKind::Secondary).clicked() {
                    delete = true;
                }
                let mut on = f.enabled;
                if widgets::toggle(ui, pal, &mut on, reduced).on_hover_text("Turn this filter on or off").changed() {
                    f.enabled = on;
                    changed = true;
                }
            });
        });
        if delete {
            filters.remove(idx);
            self.selected = None;
            changed = true;
        }
        changed
    }
}

/// A soft fill between a curve and the 0 dB line.
fn fill_to_zero(painter: &egui::Painter, pts: &[Pos2], zero_y: f32, top: Color32, zero: Color32) {
    let mut mesh = Mesh::default();
    for w in pts.windows(2) {
        let base = mesh.vertices.len() as u32;
        mesh.colored_vertex(w[0], top);
        mesh.colored_vertex(pos2(w[0].x, zero_y), zero);
        mesh.colored_vertex(w[1], top);
        mesh.colored_vertex(pos2(w[1].x, zero_y), zero);
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base + 1, base + 3, base + 2);
    }
    painter.add(Shape::mesh(mesh));
}

/// A labelled number you can drag sideways or click to type.
#[allow(clippy::too_many_arguments)]
fn field(
    ui: &mut Ui,
    pal: &Palette,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    speed: f64,
    suffix: &str,
    decimals: usize,
    enabled: bool,
) -> bool {
    ui.label(RichText::new(label).font(semibold(12.5)).color(if enabled { pal.muted } else { pal.faint }));
    let resp = ui.add_enabled(
        enabled,
        egui::DragValue::new(value).range(range).speed(speed).suffix(suffix).fixed_decimals(decimals).update_while_editing(false),
    );
    resp.on_hover_text("Drag sideways, or click to type").changed()
}

fn chip_button(ui: &mut Ui, pal: &Palette, text: &str, selected: bool, enabled: bool, reduced: bool, id: u32) -> egui::Response {
    let font = semibold(12.5);
    let galley = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font.clone(), pal.text));
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 24.0, 30.0), Sense::click());
    let sel = ui.ctx().animate_bool_with_time(egui::Id::unique(("pchip", id)), selected, if reduced { 0.0 } else { 0.16 });
    let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    let base = mix(pal.surface, pal.background, 0.2);
    let fill = mix(mix(base, pal.text, 0.05 * hover), pal.accent, sel);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(15), fill);
    if sel < 0.5 {
        p.rect_stroke(rect, CornerRadius::same(15), Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
    }
    let col = mix(if enabled { pal.text } else { pal.faint }, pal.on_accent, sel);
    p.galley(rect.center() - galley.size() / 2.0, galley, col);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn short_kind(k: Kind) -> &'static str {
    match k {
        Kind::Peak => "Peak",
        Kind::LowShelf => "LS",
        Kind::HighShelf => "HS",
        Kind::LowPass => "LP",
        Kind::HighPass => "HP",
        Kind::Notch => "Notch",
    }
}

fn freq_short(f: f32) -> String {
    if f >= 1000.0 {
        format!("{:.1}k", f / 1000.0).replace(".0k", "k")
    } else {
        format!("{f:.0}")
    }
}

/// The middle of the widest gap (in octaves) between existing filters.
fn pick_free_freq(filters: &[ParamFilter]) -> f32 {
    let mut fs: Vec<f32> = filters.iter().map(|f| f.freq.clamp(F_LO, F_HI)).collect();
    if fs.is_empty() {
        return 1000.0;
    }
    fs.push(F_LO);
    fs.push(F_HI);
    fs.sort_by(f32::total_cmp);
    let mut best = (0.0f32, 1000.0f32);
    for w in fs.windows(2) {
        let gap = (w[1] / w[0]).log2();
        if gap > best.0 {
            best = (gap, round_freq((w[0] * w[1]).sqrt()));
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axes_round_trip() {
        let ax = Axes { plot: Rect::from_min_size(pos2(40.0, 10.0), vec2(800.0, 300.0)) };
        for f in [20.0, 100.0, 1000.0, 20000.0] {
            assert!((ax.f_of(ax.x_of(f)) - f).abs() / f < 1e-4);
        }
        for db in [-18.0, 0.0, 7.5] {
            assert!((ax.db_of(ax.y_of(db)) - db).abs() < 1e-4);
        }
        assert_eq!(ax.db_of(-1000.0), VIEW_DB);
    }

    #[test]
    fn texts_and_free_frequency() {
        assert_eq!(freq_text(105.0), "105 Hz");
        assert_eq!(freq_text(2738.0), "2.74 kHz");
        assert_eq!(freq_text(12500.0), "12.5 kHz");
        assert_eq!(freq_short(1000.0), "1k");
        assert_eq!(freq_short(2500.0), "2.5k");
        assert_eq!(pick_free_freq(&[]), 1000.0);
        let f = pick_free_freq(&[ParamFilter { freq: 100.0, ..Default::default() }]);
        assert!(f > 1000.0, "widest gap is above 100 Hz: {f}");
    }
}
