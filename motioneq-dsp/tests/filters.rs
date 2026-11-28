//! Filter shapes against their textbook behaviour.

use motioneq_dsp::biquad::Coeffs;
use motioneq_dsp::filter::{FilterKind, FilterParams};
use motioneq_dsp::response;
use motioneq_dsp::EqSettings;

const FS: f64 = 48_000.0;

fn db(kind: FilterKind, f0: f64, gain: f64, q: f64, at: f64) -> f64 {
    Coeffs::design(kind, f0, gain, q, FS).magnitude_db(at, FS)
}

fn near(actual: f64, expected: f64, tol: f64, what: &str) {
    assert!((actual - expected).abs() <= tol, "{what}: got {actual:.3} dB, expected {expected:.3} ± {tol}");
}

#[test]
fn peak_hits_its_gain_at_the_centre_and_is_flat_far_away() {
    for gain in [-12.0, -3.0, 3.0, 12.0] {
        near(db(FilterKind::Peak, 1000.0, gain, 1.0, 1000.0), gain, 0.01, "centre");
        near(db(FilterKind::Peak, 1000.0, gain, 1.0, 20.0), 0.0, 0.1, "far below");
        near(db(FilterKind::Peak, 1000.0, gain, 1.0, 20000.0), 0.0, 0.2, "far above");
    }
}

#[test]
fn shelves_reach_their_gain_on_the_shelf_side() {
    near(db(FilterKind::LowShelf, 200.0, 6.0, 0.707, 20.0), 6.0, 0.1, "low shelf, bass");
    near(db(FilterKind::LowShelf, 200.0, 6.0, 0.707, 10000.0), 0.0, 0.05, "low shelf, treble");
    near(db(FilterKind::LowShelf, 200.0, 6.0, 0.707, 200.0), 3.0, 0.1, "low shelf midpoint");
    near(db(FilterKind::HighShelf, 4000.0, -6.0, 0.707, 20000.0), -6.0, 0.3, "high shelf, treble");
    near(db(FilterKind::HighShelf, 4000.0, -6.0, 0.707, 50.0), 0.0, 0.05, "high shelf, bass");
}

#[test]
fn passes_are_minus_3_db_at_the_corner() {
    near(db(FilterKind::LowPass, 1000.0, 0.0, 0.7071, 1000.0), -3.01, 0.05, "low pass corner");
    near(db(FilterKind::LowPass, 1000.0, 0.0, 0.7071, 50.0), 0.0, 0.01, "low pass passband");
    assert!(db(FilterKind::LowPass, 1000.0, 0.0, 0.7071, 10000.0) < -38.0, "12 dB/oct roll-off");
    near(db(FilterKind::HighPass, 1000.0, 0.0, 0.7071, 1000.0), -3.01, 0.05, "high pass corner");
    near(db(FilterKind::HighPass, 1000.0, 0.0, 0.7071, 15000.0), 0.0, 0.05, "high pass passband");
    assert!(db(FilterKind::HighPass, 1000.0, 0.0, 0.7071, 100.0) < -38.0, "12 dB/oct roll-off");
}

#[test]
fn notch_is_deep_at_the_centre() {
    assert!(db(FilterKind::Notch, 1000.0, 0.0, 5.0, 1000.0) < -60.0);
    near(db(FilterKind::Notch, 1000.0, 0.0, 5.0, 100.0), 0.0, 0.05, "notch away");
}

#[test]
fn every_design_is_stable_even_at_the_edges() {
    for kind in FilterKind::ALL {
        for &fs in &[8000.0, 44100.0, 48000.0, 96000.0, 192000.0] {
            for &f in &[1.0, 10.0, 1000.0, 23999.0, 1e9] {
                for &q in &[0.01, 0.1, 0.707, 30.0, 100.0] {
                    for &g in &[-30.0, 0.0, 30.0] {
                        let c = Coeffs::design(kind, f, g, q, fs);
                        assert!(c.is_stable(), "{kind:?} f={f} q={q} g={g} fs={fs} unstable: {c:?}");
                        assert!(c.b0.is_finite() && c.b1.is_finite() && c.b2.is_finite());
                    }
                }
            }
        }
    }
    let nan = Coeffs::design(FilterKind::Peak, f64::NAN, f64::NAN, f64::NAN, f64::NAN);
    assert!(nan.is_stable());
}

#[test]
fn response_matches_across_sample_rates() {
    let f = FilterParams::peak(1000.0, 6.0, 1.4);
    for fs in [44100.0, 48000.0, 96000.0, 192000.0] {
        near(response::filter_db(&f, 1000.0, fs), 6.0, 0.01, "centre at any rate");
    }
}

#[test]
fn combined_curve_is_the_sum_of_its_parts() {
    let s = EqSettings::with_filters(
        -4.0,
        &[FilterParams::low_shelf(100.0, 4.0, 0.7), FilterParams::peak(3000.0, -3.0, 2.0)],
    );
    let mut freqs = [0f32; 64];
    response::log_frequencies(&mut freqs, 20.0, 20000.0);
    assert!((freqs[0] - 20.0).abs() < 1e-3 && (freqs[63] - 20000.0).abs() < 0.1);
    let mut curve = [0f32; 64];
    response::compute(&s, &freqs, FS, &mut curve);
    for (f, v) in freqs.iter().zip(curve) {
        let expected = response::total_db(&s, *f as f64, FS);
        near(v as f64, expected, 1e-3, "compute vs total_db");
    }
}

#[test]
fn narrow_peak_is_not_missed_by_the_clip_check() {
    let s = EqSettings::with_filters(0.0, &[FilterParams::peak(1234.0, 9.0, 30.0)]);
    assert!((s.peak_boost_db() - 9.0).abs() < 0.01);
}
