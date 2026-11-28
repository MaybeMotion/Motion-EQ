//! MotionEQ's screens and the small drawing pieces they share. Shared Motion
//! controls (toggle, segmented picker, cards, setting rows, buttons) come from
//! `motion_ui::widgets`; what's here is specific to MotionEQ.

pub mod graphic;
pub mod parametric;

use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, Painter, Pos2, Rect, Response, Sense, Stroke, Ui};
use motion_ui::style::{mix, regular, semibold, Palette};

/// A palette part-way between two themes (for the smooth theme change).
pub fn blend(a: &Palette, b: &Palette, t: f32) -> Palette {
    let m = |x: Color32, y: Color32| mix(x, y, t);
    Palette {
        dark: if t < 0.5 { a.dark } else { b.dark },
        background: m(a.background, b.background),
        glass: m(a.glass, b.glass),
        surface: m(a.surface, b.surface),
        text: m(a.text, b.text),
        muted: m(a.muted, b.muted),
        faint: m(a.faint, b.faint),
        accent: m(a.accent, b.accent),
        on_accent: m(a.on_accent, b.on_accent),
        selection: m(a.selection, b.selection),
        selection_text: m(a.selection_text, b.selection_text),
        selection_muted: m(a.selection_muted, b.selection_muted),
        border: m(a.border, b.border),
        danger: m(a.danger, b.danger),
        success: m(a.success, b.success),
        shadow: m(a.shadow, b.shadow),
        radius: a.radius + (b.radius - a.radius) * t,
        bold_selection: if t < 0.5 { a.bold_selection } else { b.bold_selection },
    }
}

/// Amber for "needs attention" (between the theme's danger and its text).
pub fn warning(pal: &Palette) -> Color32 {
    mix(Color32::from_rgb(255, 184, 76), pal.text, 0.08)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Glyph {
    Gear,
    Back,
}

/// Simple line icons that stay sharp at any size. `s` is about 16.
pub fn glyph(p: &Painter, g: Glyph, c: Pos2, s: f32, color: Color32) {
    let k = s / 16.0;
    let w = 1.6 * k.max(0.9);
    let at = |x: f32, y: f32| pos2(c.x + x * k, c.y + y * k);
    match g {
        Glyph::Gear => {
            p.circle_stroke(c, 4.6 * k, Stroke::new(w, color));
            p.circle_stroke(c, 1.6 * k, Stroke::new(w * 0.9, color));
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let (sn, cs) = a.sin_cos();
                p.line_segment([at(cs * 5.6, sn * 5.6), at(cs * 7.6, sn * 7.6)], Stroke::new(w * 1.25, color));
            }
        }
        Glyph::Back => {
            let st = Stroke::new(w, color);
            p.line_segment([at(6.0, 0.0), at(-6.0, 0.0)], st);
            p.line_segment([at(-6.0, 0.0), at(-1.0, -5.0)], st);
            p.line_segment([at(-6.0, 0.0), at(-1.0, 5.0)], st);
        }
    }
}

/// A round icon button with a soft hover fill.
pub fn icon_button(ui: &mut Ui, pal: &Palette, g: Glyph, tip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    if hover > 0.0 {
        ui.painter().circle_filled(rect.center(), 17.0, mix(Color32::TRANSPARENT, mix(pal.surface, pal.text, 0.08), hover));
    }
    glyph(ui.painter(), g, rect.center(), 16.0, mix(pal.muted, pal.text, hover));
    resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A small rounded status pill with a coloured dot.
pub fn chip(ui: &mut Ui, pal: &Palette, dot: Color32, text: &str, pulse: f32) -> Response {
    let font = semibold(12.5);
    let galley = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font.clone(), pal.text));
    let size = vec2(galley.size().x + 36.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(14), mix(pal.surface, pal.background, 0.25));
    p.rect_stroke(rect, CornerRadius::same(14), Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
    let dc = pos2(rect.left() + 15.0, rect.center().y);
    if pulse > 0.0 {
        p.circle_filled(dc, 4.0 + 5.0 * pulse, dot.gamma_multiply(0.35 * (1.0 - pulse)));
    }
    p.circle_filled(dc, 4.0, dot);
    p.galley(pos2(rect.left() + 26.0, rect.center().y - galley.size().y / 2.0), galley, pal.text);
    resp
}

/// A horizontal slider in the Motion style: thin track, accent fill from
/// `zero`, round knob that grows on hover. Returns a response that is
/// `changed()` while the value moves. Double-click resets to `reset`.
pub fn hslider(
    ui: &mut Ui,
    pal: &Palette,
    id: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    zero: f32,
    reset: f32,
    width: f32,
    enabled: bool,
) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width, 28.0), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let (lo, hi) = (*range.start(), *range.end());
    let track = Rect::from_center_size(rect.center(), vec2(rect.width() - 20.0, 4.0));
    let to_x = |v: f32| egui::lerp(track.left()..=track.right(), (v - lo) / (hi - lo));
    let from_x = |x: f32| lo + (x - track.left()) / track.width() * (hi - lo);

    if enabled {
        if resp.double_clicked() {
            *value = reset;
            resp.mark_changed();
        } else if resp.dragged() || resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let v = (from_x(p.x) * 10.0).round() / 10.0;
                let v = v.clamp(lo, hi);
                if v != *value {
                    *value = v;
                    resp.mark_changed();
                }
            }
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y + i.smooth_scroll_delta.x);
            if scroll.abs() > 0.5 {
                *value = (*value + scroll.signum() * 0.5).clamp(lo, hi);
                resp.mark_changed();
            }
        }
    }

    let hover = ui.ctx().animate_bool_with_time(egui::Id::unique(("hslider-hover", id)), resp.hovered() || resp.dragged(), 0.12);
    let p = ui.painter();
    let dim = if enabled { 1.0 } else { 0.4 };
    p.rect_filled(track, CornerRadius::same(2), mix(pal.surface, pal.text, 0.10).gamma_multiply(dim));
    let (a, b) = (to_x(zero.clamp(lo, hi)), to_x(*value));
    let fill = Rect::from_x_y_ranges(a.min(b)..=a.max(b), track.y_range());
    p.rect_filled(fill, CornerRadius::same(2), pal.accent.gamma_multiply(dim));
    let knob = pos2(b, rect.center().y);
    let r = 7.5 + 2.0 * hover;
    p.circle_filled(knob + vec2(0.0, 1.0), r, Color32::from_black_alpha(50));
    p.circle_filled(knob, r, mix(Color32::WHITE, pal.surface, 1.0 - dim));
    p.circle_stroke(knob, r, Stroke::new(2.0, pal.accent.gamma_multiply(dim)));
    if enabled {
        resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Text for a dB value: "+3.5 dB", "0 dB", "−6.0 dB" (true minus sign).
pub fn db_text(v: f32) -> String {
    if v.abs() < 0.05 {
        "0 dB".into()
    } else if v > 0.0 {
        format!("+{v:.1} dB")
    } else {
        format!("\u{2212}{:.1} dB", -v)
    }
}

/// A value pill (used above knobs while dragging).
pub fn value_pill(p: &Painter, pal: &Palette, at: Pos2, text: &str, alpha: f32) {
    if alpha <= 0.01 {
        return;
    }
    let font = semibold(12.0);
    let galley = p.layout_no_wrap(text.to_string(), font, pal.on_accent);
    let rect = Rect::from_center_size(at, galley.size() + vec2(14.0, 8.0));
    p.rect_filled(rect.translate(vec2(0.0, 2.0)), CornerRadius::same(8), pal.shadow.gamma_multiply(0.6 * alpha));
    p.rect_filled(rect, CornerRadius::same(8), pal.accent.gamma_multiply(alpha));
    p.galley(rect.center() - galley.size() / 2.0, galley, pal.on_accent.gamma_multiply(alpha));
}

/// The shared palette, plus MotionEQ's typed fields and right-click menus in
/// the theme's colours (egui's defaults are plain grey).
pub fn apply_palette(ctx: &egui::Context, pal: &Palette) {
    pal.apply_to(ctx);
    let field = mix(pal.background, pal.surface, 0.55);
    let card = motion_ui::widgets::card_fill(pal);
    let (border, text, accent) = (pal.border, pal.text, pal.accent);
    let shadow = pal.shadow;
    ctx.global_style_mut(|s| {
        let v = &mut s.visuals;
        v.widgets.inactive.weak_bg_fill = field;
        v.widgets.inactive.bg_fill = field;
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, text);
        v.widgets.hovered.weak_bg_fill = mix(field, text, 0.06);
        v.widgets.hovered.bg_fill = mix(field, text, 0.06);
        v.widgets.hovered.fg_stroke = Stroke::new(1.0, text);
        v.widgets.active.weak_bg_fill = mix(field, accent, 0.18);
        v.widgets.active.bg_fill = mix(field, accent, 0.18);
        v.widgets.active.bg_stroke = Stroke::new(1.0, accent);
        v.widgets.active.fg_stroke = Stroke::new(1.0, text);
        v.window_fill = card;
        v.panel_fill = card;
        v.window_stroke = Stroke::new(1.0, border);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(10);
        v.popup_shadow = egui::epaint::Shadow { offset: [0, 4], blur: 18, spread: 0, color: shadow };
    });
}

/// Large page tabs with an accent underline that slides between them.
/// Returns true when the choice changed.
pub fn tabs(ui: &mut Ui, pal: &Palette, id: &str, labels: &[&str], selected: &mut usize, reduced: bool) -> bool {
    let font = semibold(22.0);
    let gap = 26.0;
    let widths: Vec<f32> = labels
        .iter()
        .map(|l| ui.fonts_mut(|f| f.layout_no_wrap(l.to_string(), font.clone(), pal.text).size().x))
        .collect();
    let total = widths.iter().sum::<f32>() + gap * (labels.len().saturating_sub(1)) as f32;
    let (rect, _) = ui.allocate_exact_size(vec2(total, 40.0), Sense::hover());
    let mut changed = false;
    let mut x = rect.left();
    let mut lefts = Vec::new();
    for (i, label) in labels.iter().enumerate() {
        let r = Rect::from_min_size(pos2(x, rect.top()), vec2(widths[i], 34.0));
        let resp = ui.interact(r, egui::Id::unique(("tab", id, i)), Sense::click());
        if resp.clicked() && *selected != i {
            *selected = i;
            changed = true;
        }
        let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
        let on = ui.ctx().animate_bool_with_time(resp.id.with("on"), *selected == i, if reduced { 0.0 } else { 0.2 });
        let col = mix(mix(pal.faint, pal.muted, hover), pal.text, on);
        ui.painter().text(r.left_center(), Align2::LEFT_CENTER, *label, font.clone(), col);
        let _ = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        lefts.push(x);
        x += widths[i] + gap;
    }
    // The underline slides between tabs.
    let pos = ui.ctx().animate_value_with_time(egui::Id::unique(("tab-line", id)), *selected as f32, if reduced { 0.0 } else { 0.24 });
    let i0 = (pos.floor() as usize).min(labels.len() - 1);
    let i1 = (i0 + 1).min(labels.len() - 1);
    let t = pos - i0 as f32;
    let left = lefts[i0] + (lefts[i1] - lefts[i0]) * t;
    let width = widths[i0] + (widths[i1] - widths[i0]) * t;
    let line = Rect::from_min_size(pos2(left, rect.bottom() - 4.0), vec2(width, 3.0));
    ui.painter().rect_filled(line, CornerRadius::same(2), pal.accent);
    changed
}

/// A notice card at the bottom of the window: slides up, optional action
/// button. Returns true when the action was clicked.
pub fn toast(ctx: &egui::Context, pal: &Palette, text: &str, detail: &str, action: Option<&str>, appear: f32) -> bool {
    let mut clicked = false;
    let screen = ctx.content_rect();
    let lift = (1.0 - appear) * 24.0;
    egui::Area::new(egui::Id::unique("toast"))
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -22.0 + lift))
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_opacity(appear);
            egui::Frame::new()
                .fill(motion_ui::widgets::card_fill(pal))
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(CornerRadius::same(14))
                .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 24, spread: 0, color: pal.shadow })
                .inner_margin(egui::Margin::symmetric(18, 12))
                .show(ui, |ui| {
                    ui.set_max_width((screen.width() - 120.0).min(640.0));
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(egui::RichText::new(text).font(semibold(13.5)).color(pal.text));
                            if !detail.is_empty() {
                                ui.add(egui::Label::new(egui::RichText::new(detail).font(regular(12.0)).color(pal.muted)).wrap());
                            }
                        });
                        if let Some(a) = action {
                            ui.add_space(14.0);
                            if motion_ui::widgets::button(ui, pal, a, motion_ui::widgets::ButtonKind::Secondary).clicked() {
                                clicked = true;
                            }
                        }
                    });
                });
        });
    clicked
}

/// Small faint caption text.
pub fn caption(p: &Painter, pal: &Palette, at: Pos2, align: Align2, text: &str) {
    p.text(at, align, text, regular(11.5), pal.faint);
}
