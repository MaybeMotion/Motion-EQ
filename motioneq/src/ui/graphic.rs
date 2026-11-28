//! The graphic EQ: one vertical slider per band over the live response curve.
//!
//! * Dragging follows the pointer exactly (absolute position), snapping to
//!   0.1 dB with a gentle pull to 0 dB; double-click resets a band; the mouse
//!   wheel nudges by 0.5 dB.
//! * When values change from elsewhere (reset, switching 10/31 bands) the
//!   knobs glide; the curve is drawn from the gliding knobs, so the two
//!   always move together.
//! * Switching layouts cascades the sliders in from the 0 dB line.

use crate::settings::GRAPHIC_RANGE_DB;
use crate::ui::{caption, db_text, value_pill};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, Mesh, Pos2, Rect, Sense, Shape, Stroke, Ui};
use motion_ui::anim::{self, Follow};
use motion_ui::style::{mix, Palette};
use motioneq_dsp::{response, GraphicLayout};

const LEFT_GUTTER: f32 = 42.0;
const BOTTOM_GUTTER: f32 = 26.0;
const TOP_PAD: f32 = 18.0;
const CASCADE_SECS: f64 = 0.42;
const CASCADE_STEP: f64 = 0.018;

#[derive(Default)]
pub struct GraphicView {
    /// Knob positions in points, gliding towards their targets.
    knobs: Vec<Follow>,
    layout: Option<GraphicLayout>,
    layout_since: f64,
    dragging: Option<usize>,
}

impl GraphicView {
    /// Draws the EQ and handles input. Returns true when a gain changed.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        reduced: bool,
        layout: GraphicLayout,
        gains: &mut [f32],
        bypass_t: f32,
        now: f64,
        dt: f32,
    ) -> bool {
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, Sense::hover());
        let plot = Rect::from_min_max(
            pos2(rect.left() + LEFT_GUTTER, rect.top() + TOP_PAD),
            pos2(rect.right() - 6.0, rect.bottom() - BOTTOM_GUTTER),
        );
        let freqs = layout.frequencies();
        let n = freqs.len();
        if self.layout != Some(layout) {
            let first = self.layout.is_none();
            self.layout = Some(layout);
            self.layout_since = if first { f64::NEG_INFINITY } else { now };
            self.knobs = (0..n).map(|_| Follow::default()).collect();
            self.dragging = None;
        }

        let half = plot.height() / 2.0;
        let zero_y = plot.center().y;
        let y_of = |db: f32| zero_y - db / GRAPHIC_RANGE_DB * half;
        let db_of = |y: f32| ((zero_y - y) / half * GRAPHIC_RANGE_DB).clamp(-GRAPHIC_RANGE_DB, GRAPHIC_RANGE_DB);
        let col_w = plot.width() / n as f32;
        let col_x = |i: usize| plot.left() + (i as f32 + 0.5) * col_w;
        let dim = 1.0 - 0.55 * bypass_t;

        let painter = ui.painter_at(rect);

        // dB grid.
        for db in [12.0, 6.0, 0.0, -6.0, -12.0] {
            let y = y_of(db);
            let stroke = if db == 0.0 { Stroke::new(1.0, mix(pal.border, pal.text, 0.18)) } else { Stroke::new(1.0, pal.border) };
            painter.hline(plot.x_range(), y, stroke);
            let label = if db == 0.0 { "0".to_string() } else if db > 0.0 { format!("+{db:.0}") } else { format!("\u{2212}{:.0}", -db) };
            caption(&painter, pal, pos2(rect.left() + LEFT_GUTTER - 12.0, y), Align2::RIGHT_CENTER, &label);
        }

        // Input first (so the drawing reflects this frame's values).
        let mut changed = false;
        let mut hovered_band = None;
        for i in 0..n {
            let col = Rect::from_x_y_ranges(col_x(i) - col_w / 2.0..=col_x(i) + col_w / 2.0, plot.top() - 8.0..=plot.bottom() + 8.0);
            let resp = ui.interact(col, egui::Id::unique(("eq-band", n, i)), Sense::click_and_drag());
            if resp.hovered() || resp.dragged() {
                hovered_band = Some(i);
            }
            if resp.drag_started() {
                self.dragging = Some(i);
            }
            let set = |v: f32, gains: &mut [f32]| {
                let v = (v * 10.0).round() / 10.0;
                let v = if v.abs() < 0.25 { 0.0 } else { v };
                if gains[i] != v {
                    gains[i] = v;
                    true
                } else {
                    false
                }
            };
            if resp.double_clicked() {
                changed |= set(0.0, gains);
            } else if resp.dragged() || resp.clicked() {
                if let Some(p) = resp.interact_pointer_pos() {
                    changed |= set(db_of(p.y), gains);
                }
            }
            if resp.hovered() && !resp.dragged() {
                let scroll = ui.input(|inp| inp.smooth_scroll_delta.y);
                if scroll.abs() > 0.5 {
                    changed |= set((gains[i] + scroll.signum() * 0.5).clamp(-GRAPHIC_RANGE_DB, GRAPHIC_RANGE_DB), gains);
                }
            }
            if resp.drag_stopped() {
                self.dragging = None;
            }
            let _ = resp.on_hover_cursor(egui::CursorIcon::ResizeVertical);
        }

        // Knob positions: glide, except the one being dragged.
        let mut moving = false;
        for i in 0..n {
            let target = y_of(gains[i]);
            if self.dragging == Some(i) {
                self.knobs[i].snap(target);
            } else {
                moving |= self.knobs[i].update(target, dt, reduced);
            }
        }
        let shown_db: Vec<f32> = self.knobs.iter().map(|k| db_of(k.value)).collect();

        // Cascade-in after a layout switch.
        let appear = |i: usize| -> f32 {
            let since = self.layout_since + i as f64 * CASCADE_STEP;
            anim::ease_out_cubic(anim::progress(now, since, CASCADE_SECS, reduced))
        };
        let cascading = (0..n).any(|i| appear(i) < 1.0);

        // Response curve (filters only), drawn from the gliding knobs.
        let curve_settings = layout.settings(&shown_db, 0.0);
        let steps = ((plot.width() / 3.0) as usize).max(32);
        let (f_lo, f_hi) = (freqs[0] as f64, freqs[n - 1] as f64);
        let (x_lo, x_hi) = (col_x(0), col_x(n - 1));
        let mut xs = Vec::with_capacity(steps + 1);
        let mut fs = Vec::with_capacity(steps + 1);
        for s in 0..=steps {
            let x = plot.left() + plot.width() * s as f32 / steps as f32;
            let t = ((x - x_lo) / (x_hi - x_lo)) as f64;
            xs.push(x);
            fs.push((f_lo * (f_hi / f_lo).powf(t)).clamp(10.0, 22_000.0) as f32);
        }
        let mut dbs = vec![0f32; fs.len()];
        response::compute(&curve_settings, &fs, response::GRAPH_SAMPLE_RATE, &mut dbs);
        let reveal = if cascading { (0..n).map(appear).fold(0.0, f32::max) } else { 1.0 };
        let points: Vec<Pos2> = xs
            .iter()
            .zip(&dbs)
            .map(|(x, db)| pos2(*x, egui::lerp(zero_y..=y_of(db.clamp(-GRAPHIC_RANGE_DB, GRAPHIC_RANGE_DB)), reveal)))
            .collect();
        let accent = pal.accent;
        // Soft fill between the curve and 0 dB (a mesh, so any shape fills correctly).
        let mut mesh = Mesh::default();
        let fill_top = accent.gamma_multiply(0.22 * dim);
        let fill_zero = accent.gamma_multiply(0.02 * dim);
        for w in points.windows(2) {
            let base = mesh.vertices.len() as u32;
            mesh.colored_vertex(w[0], fill_top);
            mesh.colored_vertex(pos2(w[0].x, zero_y), fill_zero);
            mesh.colored_vertex(w[1], fill_top);
            mesh.colored_vertex(pos2(w[1].x, zero_y), fill_zero);
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 1, base + 3, base + 2);
        }
        painter.add(Shape::mesh(mesh));
        painter.add(Shape::line(points, Stroke::new(2.0, accent.gamma_multiply(0.9 * dim))));

        // Sliders.
        let hover_t: Vec<f32> = (0..n)
            .map(|i| {
                ui.ctx().animate_bool_with_time(
                    egui::Id::unique(("eq-hover", n, i)),
                    hovered_band == Some(i) || self.dragging == Some(i),
                    if reduced { 0.0 } else { 0.14 },
                )
            })
            .collect();
        let track_col = mix(pal.surface, pal.text, 0.10);
        for i in 0..n {
            let a = appear(i);
            if a <= 0.0 {
                continue;
            }
            let x = col_x(i);
            let h = hover_t[i];
            let rise = (1.0 - a) * 18.0;
            // Column highlight on hover.
            if h > 0.01 {
                let hl = Rect::from_center_size(pos2(x, plot.center().y), vec2((col_w - 6.0).clamp(10.0, 46.0), plot.height() + 22.0));
                painter.rect_filled(hl, CornerRadius::same(10), pal.selection.gamma_multiply(h * a));
            }
            let alpha = a * dim;
            let track = Rect::from_center_size(pos2(x, plot.center().y + rise), vec2(4.0, plot.height()));
            painter.rect_filled(track, CornerRadius::same(2), track_col.gamma_multiply(alpha));
            let ky = egui::lerp(zero_y..=self.knobs[i].value, a) + rise;
            let fill = Rect::from_x_y_ranges(track.x_range(), zero_y.min(ky)..=zero_y.max(ky));
            painter.rect_filled(fill, CornerRadius::same(2), accent.gamma_multiply(alpha));
            let r = (if col_w < 26.0 { 6.0 } else { 8.0 }) + 2.0 * h;
            let knob = pos2(x, ky);
            painter.circle_filled(knob + vec2(0.0, 1.5), r + 1.0, Color32::from_black_alpha((60.0 * alpha) as u8));
            painter.circle_filled(knob, r, mix(Color32::WHITE, pal.surface, 1.0 - dim).gamma_multiply(a));
            painter.circle_stroke(knob, r, Stroke::new(2.0, accent.gamma_multiply(alpha)));

            // Frequency label (every other one when there are 31).
            if n <= 10 || i % 2 == 0 {
                let c = if h > 0.5 { pal.text } else { pal.faint };
                painter.text(
                    pos2(x, rect.bottom() - BOTTOM_GUTTER / 2.0 + 2.0),
                    Align2::CENTER_CENTER,
                    freq_label(freqs[i]),
                    motion_ui::style::regular(if n > 10 { 10.5 } else { 11.5 }),
                    c.gamma_multiply(a),
                );
            }
        }

        // Value pill above the hovered/dragged knob.
        if let Some(i) = hovered_band.or(self.dragging) {
            let ky = self.knobs[i].value;
            let above = ky - 26.0 > plot.top() - TOP_PAD + 4.0;
            let at = pos2(col_x(i).clamp(plot.left() + 30.0, plot.right() - 30.0), if above { ky - 24.0 } else { ky + 24.0 });
            let text = format!("{} · {}", freq_label(freqs[i]), db_text(gains[i]));
            value_pill(&painter, pal, at, &text, hover_t[i]);
        }

        if moving || cascading || hover_t.iter().any(|h| *h > 0.0 && *h < 1.0) {
            ui.ctx().request_repaint();
        }
        changed
    }
}

/// "31", "125", "1k", "1.25k", "16k".
pub fn freq_label(f: f32) -> String {
    if f < 1000.0 {
        // ISO labels truncate: the 31.5 Hz band is "31".
        format!("{}", f as i32)
    } else {
        let k = f / 1000.0;
        if (k - k.round()).abs() < 0.01 {
            format!("{}k", k.round() as i32)
        } else if (k * 10.0 - (k * 10.0).round()).abs() < 0.01 {
            format!("{k:.1}k")
        } else {
            format!("{k:.2}k")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::freq_label;

    #[test]
    fn labels() {
        assert_eq!(freq_label(31.5), "31");
        assert_eq!(freq_label(125.0), "125");
        assert_eq!(freq_label(1000.0), "1k");
        assert_eq!(freq_label(1250.0), "1.25k");
        assert_eq!(freq_label(6300.0), "6.3k");
        assert_eq!(freq_label(16000.0), "16k");
    }
}
