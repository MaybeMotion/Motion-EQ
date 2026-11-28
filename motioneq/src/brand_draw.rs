//! Draws the MotionEQ logo: a rounded violet-to-pink square holding three
//! white equaliser bars, the middle one topped with the suite's "motion"
//! circle. Plain Rust with no dependencies, so it's shared by the app (window
//! icon, header) and by `build.rs` (the .exe's icon file).

/// RGBA pixels (straight alpha), `size` x `size`.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut out = vec![0u8; (size * size * 4) as usize];

    let top_left = [124.0, 92.0, 255.0];
    let bottom_right = [255.0, 92.0, 168.0];

    // Bars: (centre x, bottom y, top y) as fractions of the size.
    let bars = [(0.30, 0.76, 0.46), (0.50, 0.76, 0.36), (0.70, 0.76, 0.54)];
    let bar_half = s * 0.065;
    let knob = (0.50, 0.30, 0.095);

    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;

            let outside = rounded_box((px, py), (s * 0.5, s * 0.5), (s * 0.5, s * 0.5), s * 0.24);
            let bg_alpha = (0.5 - outside).clamp(0.0, 1.0);
            if bg_alpha <= 0.0 {
                continue;
            }

            let t = ((px + py) / (2.0 * s)).clamp(0.0, 1.0);
            let mut col = [0.0f32; 3];
            for i in 0..3 {
                col[i] = top_left[i] + (bottom_right[i] - top_left[i]) * t;
            }

            let mut d = f32::MAX;
            for (cx, bottom, top) in bars {
                let (cx, bottom, top) = (cx * s, bottom * s, top * s);
                let half_h = (bottom - top) * 0.5;
                d = d.min(rounded_box((px, py), (cx, top + half_h), (bar_half, half_h), bar_half));
            }
            let (kx, ky, kr) = (knob.0 * s, knob.1 * s, knob.2 * s);
            d = d.min(((px - kx).powi(2) + (py - ky).powi(2)).sqrt() - kr);
            let fg = (0.5 - d).clamp(0.0, 1.0);

            for v in col.iter_mut() {
                *v += (255.0 - *v) * fg;
            }

            let i = ((y * size + x) * 4) as usize;
            out[i] = col[0] as u8;
            out[i + 1] = col[1] as u8;
            out[i + 2] = col[2] as u8;
            out[i + 3] = (bg_alpha * 255.0) as u8;
        }
    }
    out
}

/// Signed distance (pixels) from `p` to a rounded box centred on `c`.
pub fn rounded_box(p: (f32, f32), c: (f32, f32), half: (f32, f32), r: f32) -> f32 {
    let qx = (p.0 - c.0).abs() - (half.0 - r);
    let qy = (p.1 - c.1).abs() - (half.1 - r);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}
