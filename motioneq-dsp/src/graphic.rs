//! Graphic EQ layouts: fixed bands that become ordinary peak filters.

use crate::biquad::Coeffs;
use crate::filter::{FilterKind, FilterParams};
use crate::settings::EqSettings;
use crate::MAX_FILTERS;

/// ISO octave centres.
pub const TEN_BAND_HZ: [f32; 10] = [31.5, 63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];

/// ISO third-octave centres.
pub const THIRTY_ONE_BAND_HZ: [f32; 31] = [
    20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0, 500.0, 630.0,
    800.0, 1000.0, 1250.0, 1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0, 8000.0, 10000.0, 12500.0,
    16000.0, 20000.0,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GraphicLayout {
    Ten,
    ThirtyOne,
}

impl GraphicLayout {
    pub fn frequencies(self) -> &'static [f32] {
        match self {
            GraphicLayout::Ten => &TEN_BAND_HZ,
            GraphicLayout::ThirtyOne => &THIRTY_ONE_BAND_HZ,
        }
    }

    pub fn band_count(self) -> usize {
        self.frequencies().len()
    }

    /// Q of each band's filter. Wider than the band spacing on purpose: the
    /// combined curve is then smooth between sliders, and the gain solver
    /// (`solve_gains`) makes it pass through them. Chosen by measuring the
    /// curve against a straight line through the sliders for smooth shapes,
    /// steps, single boosts and zig-zags (see `explore::regularised_by_q`).
    pub fn q(self) -> f32 {
        match self {
            GraphicLayout::Ten => 0.9,
            GraphicLayout::ThirtyOne => 1.41,
        }
    }

    /// Turns slider positions (dB, one per band; missing ones count as 0)
    /// into settings the processor can run.
    pub fn settings(self, gains_db: &[f32], preamp_db: f32) -> EqSettings {
        self.settings_with_q(gains_db, preamp_db, self.q())
    }

    fn settings_with_q(self, gains_db: &[f32], preamp_db: f32, q: f32) -> EqSettings {
        let freqs = self.frequencies();
        let mut targets = [0f32; MAX_FILTERS];
        for (t, g) in targets.iter_mut().zip(gains_db) {
            *t = if g.is_finite() { *g } else { 0.0 };
        }
        let mut filter_gains = [0f32; MAX_FILTERS];
        solve_gains(freqs, &targets[..freqs.len()], q, &mut filter_gains[..freqs.len()]);
        let mut s = EqSettings::FLAT;
        s.preamp_db = preamp_db;
        for (freq, gain) in freqs.iter().zip(filter_gains) {
            s.push(FilterParams::peak(*freq, gain, q));
        }
        s
    }
}

/// Sample rate the correction is computed at (the curve barely depends on
/// it below 20 kHz).
const SOLVE_RATE: f64 = 48_000.0;
/// Biggest gain any single filter may get from the correction.
const MAX_FILTER_GAIN: f32 = 24.0;

/// Finds filter gains whose *combined* response equals `targets` at every
/// band centre. Overlapping bands add up, so a slider at +6 dB next to
/// another at +6 dB needs less than 6 dB each.
///
/// B[i][j] is band j's response at band i's centre per dB of gain (from a
/// 6 dB probe); B·g = targets is solved exactly by Gaussian elimination,
/// then refined with the true (slightly non-linear) response. Fixed-size
/// arrays: no allocation.
fn solve_gains(freqs: &[f32], targets: &[f32], q: f32, out: &mut [f32]) {
    solve_gains_with(freqs, targets, q, SOLVE_LAMBDA, out)
}

/// Strength of the penalty on large filter gains (see `solve_gains`).
const SOLVE_LAMBDA: f64 = 0.01;

fn solve_gains_with(freqs: &[f32], targets: &[f32], q: f32, lambda: f64, out: &mut [f32]) {
    let n = freqs.len().min(MAX_FILTERS);
    if n == 0 {
        return;
    }
    if targets.iter().all(|t| *t == 0.0) {
        out[..n].fill(0.0);
        return;
    }
    const PROBE_DB: f64 = 6.0;
    let mut b = [[0f64; MAX_FILTERS]; MAX_FILTERS];
    for j in 0..n {
        let c = Coeffs::design(FilterKind::Peak, freqs[j] as f64, PROBE_DB, q as f64, SOLVE_RATE);
        for i in 0..n {
            b[i][j] = c.magnitude_db(freqs[i] as f64, SOLVE_RATE) / PROBE_DB;
        }
    }

    // Regularised least squares: (BᵀB + λI) g = Bᵀ t. Shapes the filters can
    // make are hit almost exactly; impossible ones (a ±12 dB zig-zag across
    // neighbouring bands) get a smooth best fit instead of huge gains.
    let mut normal = [[0f64; MAX_FILTERS]; MAX_FILTERS];
    for r in 0..n {
        for c in 0..n {
            let mut v = 0.0;
            for k in 0..n {
                v += b[k][r] * b[k][c];
            }
            normal[r][c] = v + if r == c { lambda } else { 0.0 };
        }
    }
    let project = |residual: &[f64; MAX_FILTERS], out: &mut [f64; MAX_FILTERS]| {
        for r in 0..n {
            out[r] = (0..n).map(|k| b[k][r] * residual[k]).sum();
        }
    };

    let mut g = [0f64; MAX_FILTERS];
    let mut t = [0f64; MAX_FILTERS];
    for i in 0..n {
        t[i] = targets[i] as f64;
    }
    let mut rhs = [0f64; MAX_FILTERS];
    project(&t, &mut rhs);
    if !solve_linear(&normal, &mut rhs, n) {
        // Singular (shouldn't happen): fall back to the sliders as they are.
        for i in 0..n {
            out[i] = targets[i];
        }
        return;
    }
    g[..n].copy_from_slice(&rhs[..n]);

    // Refine: measure the real combined response and correct the residual.
    let mut residual = [0f64; MAX_FILTERS];
    for _ in 0..4 {
        let mut designed = [Coeffs::IDENTITY; MAX_FILTERS];
        for j in 0..n {
            designed[j] = Coeffs::design(FilterKind::Peak, freqs[j] as f64, g[j], q as f64, SOLVE_RATE);
        }
        let mut worst = 0f64;
        for i in 0..n {
            let measured: f64 = designed[..n].iter().map(|c| c.magnitude_db(freqs[i] as f64, SOLVE_RATE)).sum();
            residual[i] = t[i] - measured;
            worst = worst.max(residual[i].abs());
        }
        project(&residual, &mut rhs);
        if worst < 0.005 || !solve_linear(&normal, &mut rhs, n) {
            break;
        }
        for j in 0..n {
            g[j] += rhs[j];
        }
    }
    for j in 0..n {
        out[j] = (g[j] as f32).clamp(-MAX_FILTER_GAIN, MAX_FILTER_GAIN);
    }
}

/// Solves `a · x = rhs` in place (rhs becomes x) with partial pivoting.
/// Returns false if the matrix is singular.
fn solve_linear(a: &[[f64; MAX_FILTERS]; MAX_FILTERS], rhs: &mut [f64; MAX_FILTERS], n: usize) -> bool {
    let mut m = *a;
    for col in 0..n {
        let pivot = (col..n).max_by(|&x, &y| m[x][col].abs().total_cmp(&m[y][col].abs())).unwrap_or(col);
        if m[pivot][col].abs() < 1e-12 {
            return false;
        }
        m.swap(col, pivot);
        rhs.swap(col, pivot);
        for row in col + 1..n {
            let f = m[row][col] / m[col][col];
            if f != 0.0 {
                for k in col..n {
                    m[row][k] -= f * m[col][k];
                }
                rhs[row] -= f * rhs[col];
            }
        }
    }
    for row in (0..n).rev() {
        let mut v = rhs[row];
        for k in row + 1..n {
            v -= m[row][k] * rhs[k];
        }
        rhs[row] = v / m[row][row];
    }
    true
}

/// Accuracy tests, plus the report used to choose the Qs
/// (`cargo test -p motioneq-dsp --lib regularised -- --ignored --nocapture`).
#[cfg(test)]
mod explore {
    use super::*;
    use crate::response;

    /// Max distance between the curve and a straight line (in log frequency)
    /// through the sliders, over the band range, plus the biggest filter gain.
    fn shape_error(layout: GraphicLayout, targets: &[f32], q: f32, lambda: f64) -> (f32, f32) {
        let f = layout.frequencies();
        let n = f.len();
        let mut g = [0f32; MAX_FILTERS];
        solve_gains_with(f, targets, q, lambda, &mut g[..n]);
        let mut s = EqSettings::FLAT;
        for i in 0..n {
            s.push(FilterParams::peak(f[i], g[i], q));
        }
        let mut worst = 0f32;
        for i in 0..n - 1 {
            for k in 0..=8 {
                let t = k as f32 / 8.0;
                let freq = f[i] * (f[i + 1] / f[i]).powf(t);
                let want = targets[i] + (targets[i + 1] - targets[i]) * t;
                worst = worst.max((response::total_db(&s, freq as f64, 48000.0) as f32 - want).abs());
            }
        }
        (worst, g[..n].iter().map(|x| x.abs()).fold(0.0, f32::max))
    }

    fn regularised_by_q() {
        for layout in [GraphicLayout::Ten, GraphicLayout::ThirtyOne] {
            let n = layout.band_count();
            let smooth: Vec<f32> = (0..n).map(|i| ((i as f32) * 6.0 / n as f32).sin() * 6.0).collect();
            let step: Vec<f32> = (0..n).map(|i| if i < n / 3 { 6.0 } else { 0.0 }).collect();
            let single: Vec<f32> = (0..n).map(|i| if i == n / 2 { 9.0 } else { 0.0 }).collect();
            let zigzag: Vec<f32> = (0..n).map(|i| if i % 2 == 0 { 6.0 } else { -6.0 }).collect();
            for q in [0.9, 1.2, 1.41, 2.0, 2.5, 3.0, 4.32] {
                for lambda in [0.0005, 0.002, 0.01] {
                    let r: Vec<(f32, f32)> = [&smooth, &step, &single, &zigzag].iter().map(|t| shape_error(layout, t, q, lambda)).collect();
                    println!(
                        "{n:>2} q {q:>4} λ {lambda:<6}: smooth {:.2}  step {:.2}  single {:.2}  zigzag {:.2} (max gain {:.1})",
                        r[0].0, r[1].0, r[2].0, r[3].0, r[3].1
                    );
                }
            }
        }
    }

    fn shapes(n: usize) -> [Vec<f32>; 4] {
        [
            (0..n).map(|i| ((i as f32) * 6.0 / n as f32).sin() * 6.0).collect(),
            (0..n).map(|i| if i < n / 3 { 6.0 } else { 0.0 }).collect(),
            (0..n).map(|i| if i == n / 2 { 9.0 } else { 0.0 }).collect(),
            (0..n).map(|i| if i % 2 == 0 { 6.0 } else { -6.0 }).collect(),
        ]
    }

    #[test]
    fn curve_follows_the_sliders() {
        // (layout, worst allowed error for smooth / step / single boost / zig-zag)
        for (layout, limits) in [
            (GraphicLayout::Ten, [1.0, 0.6, 0.9, 2.0]),
            (GraphicLayout::ThirtyOne, [0.8, 0.8, 0.8, 4.0]),
        ] {
            let q = layout.q();
            for (shape, limit) in shapes(layout.band_count()).iter().zip(limits) {
                let (err, gain) = shape_error(layout, shape, q, SOLVE_LAMBDA);
                assert!(err <= limit, "{layout:?}: curve {err:.2} dB off (limit {limit})");
                assert!(gain <= MAX_FILTER_GAIN, "{layout:?}: filter gain {gain}");
            }
        }
    }

    #[test]
    fn centres_hit_exactly_for_realistic_shapes() {
        for layout in [GraphicLayout::Ten, GraphicLayout::ThirtyOne] {
            let f = layout.frequencies();
            let [smooth, step, single, _] = shapes(f.len());
            for t in [smooth, step, single] {
                let s = layout.settings(&t, 0.0);
                for (i, freq) in f.iter().enumerate() {
                    let got = response::total_db(&s, *freq as f64, 48000.0) as f32;
                    assert!((got - t[i]).abs() < 0.6, "{layout:?} band {i}: {got:.2} vs {}", t[i]);
                }
            }
        }
    }

    /// Prints the comparison used to choose the Qs.
    #[test]
    #[ignore]
    fn regularised_by_q_report() {
        regularised_by_q();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_FILTERS;

    #[test]
    fn layouts_fit() {
        assert!(GraphicLayout::ThirtyOne.band_count() <= MAX_FILTERS);
        assert_eq!(GraphicLayout::Ten.band_count(), 10);
    }

    #[test]
    fn flat_sliders_are_identity() {
        let s = GraphicLayout::ThirtyOne.settings(&[0.0; 31], 0.0);
        assert_eq!(s.filter_count, 31);
        assert!(s.active_filters().iter().all(|f| f.is_identity()));
    }

    #[test]
    fn bad_values_are_harmless() {
        let s = GraphicLayout::Ten.settings(&[f32::NAN, f32::INFINITY, 3.0], 0.0);
        assert!(s.active_filters().iter().all(|f| f.gain_db.is_finite()));
    }
}
