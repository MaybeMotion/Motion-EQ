//! Frequency-response maths for the UI graph and clipping protection.
//! Nothing here allocates; callers pass their own output buffers.

use crate::biquad::Coeffs;
use crate::filter::FilterParams;
use crate::settings::EqSettings;
use crate::MAX_FILTERS;

/// Sample rate the graph is drawn for when the real one isn't known.
pub const GRAPH_SAMPLE_RATE: f64 = 48_000.0;
/// Graph range.
pub const GRAPH_MIN_HZ: f32 = 20.0;
pub const GRAPH_MAX_HZ: f32 = 20_000.0;

/// Fills `out` with log-spaced frequencies from `lo` to `hi` inclusive.
pub fn log_frequencies(out: &mut [f32], lo: f32, hi: f32) {
    let n = out.len();
    if n == 0 {
        return;
    }
    if n == 1 {
        out[0] = lo;
        return;
    }
    let (llo, lhi) = ((lo as f64).ln(), (hi as f64).ln());
    for (i, f) in out.iter_mut().enumerate() {
        let t = i as f64 / (n - 1) as f64;
        *f = (llo + (lhi - llo) * t).exp() as f32;
    }
}

/// Coefficients for one filter (identity when disabled).
pub fn coeffs_for(filter: &FilterParams, sample_rate: f64) -> Coeffs {
    let f = filter.sanitized();
    if !f.enabled {
        return Coeffs::IDENTITY;
    }
    Coeffs::design(f.kind, f.freq_hz as f64, f.gain_db as f64, f.q as f64, sample_rate)
}

/// One filter's gain at `freq_hz`, in dB.
pub fn filter_db(filter: &FilterParams, freq_hz: f64, sample_rate: f64) -> f64 {
    if !filter.enabled {
        return 0.0;
    }
    coeffs_for(filter, sample_rate).magnitude_db(freq_hz, sample_rate)
}

/// The whole EQ's gain (filters + preamp) at one frequency, in dB.
/// Bypass is ignored: the graph always shows the curve being edited.
pub fn total_db(settings: &EqSettings, freq_hz: f64, sample_rate: f64) -> f64 {
    settings.preamp_db as f64
        + settings
            .active_filters()
            .iter()
            .map(|f| filter_db(f, freq_hz, sample_rate))
            .sum::<f64>()
}

/// Fills `out[i]` with the EQ's gain at `freqs[i]` (filters + preamp), in dB.
/// Each filter is designed once, so a 512-point curve with 31 filters is cheap
/// enough to redraw every frame while dragging.
pub fn compute(settings: &EqSettings, freqs: &[f32], sample_rate: f64, out: &mut [f32]) {
    let n = freqs.len().min(out.len());
    for v in out[..n].iter_mut() {
        *v = settings.preamp_db;
    }
    for filter in settings.active_filters().iter().filter(|f| f.enabled) {
        let c = coeffs_for(filter, sample_rate);
        for i in 0..n {
            out[i] += c.magnitude_db(freqs[i] as f64, sample_rate) as f32;
        }
    }
}

/// Fills `out` with one filter's own curve (for drawing each band faintly
/// under the combined curve).
pub fn compute_filter(filter: &FilterParams, freqs: &[f32], sample_rate: f64, out: &mut [f32]) {
    let c = coeffs_for(filter, sample_rate);
    for (v, f) in out.iter_mut().zip(freqs) {
        *v = if filter.enabled { c.magnitude_db(*f as f64, sample_rate) as f32 } else { 0.0 };
    }
}

/// Highest combined gain of `filters` between 20 Hz and 20 kHz, in dB.
/// Checks a dense log sweep plus every filter's own centre frequency, so
/// narrow peaks are never missed.
pub fn peak_gain_db(filters: &[FilterParams], sample_rate: f64) -> f64 {
    let mut designed = [Coeffs::IDENTITY; MAX_FILTERS];
    let mut count = 0;
    for f in filters.iter().filter(|f| f.enabled).take(MAX_FILTERS) {
        designed[count] = coeffs_for(f, sample_rate);
        count += 1;
    }
    if count == 0 {
        return 0.0;
    }
    let total_at = |freq: f64| -> f64 {
        designed[..count].iter().map(|c| c.magnitude_db(freq, sample_rate)).sum()
    };

    const POINTS: usize = 720;
    let (llo, lhi) = ((GRAPH_MIN_HZ as f64).ln(), (GRAPH_MAX_HZ as f64).ln());
    let mut best = f64::NEG_INFINITY;
    for i in 0..POINTS {
        let freq = (llo + (lhi - llo) * i as f64 / (POINTS - 1) as f64).exp();
        best = best.max(total_at(freq));
    }
    for f in filters.iter().filter(|f| f.enabled) {
        let freq = (f.sanitized().freq_hz as f64).clamp(GRAPH_MIN_HZ as f64, GRAPH_MAX_HZ as f64);
        best = best.max(total_at(freq));
    }
    best
}
