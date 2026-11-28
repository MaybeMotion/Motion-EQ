//! The processor on real signals: accuracy, smoothness and robustness.

use motioneq_dsp::filter::FilterParams;
use motioneq_dsp::{presets, response, EqSettings, Processor};
use std::f64::consts::PI;

const FS: f64 = 48_000.0;
const BLOCK: usize = 480; // 10 ms, the Windows audio engine's usual period

/// Interleaved sine, same on every channel.
fn sine(freq: f64, amp: f64, frames: usize, channels: usize) -> Vec<f32> {
    let mut v = Vec::with_capacity(frames * channels);
    for i in 0..frames {
        let s = (amp * (2.0 * PI * freq * i as f64 / FS).sin()) as f32;
        for _ in 0..channels {
            v.push(s);
        }
    }
    v
}

fn run(p: &mut Processor, buf: &mut [f32]) {
    let step = BLOCK * p.channels();
    for chunk in buf.chunks_mut(step) {
        p.process_interleaved(chunk);
    }
}

fn rms(buf: &[f32], channels: usize, channel: usize, skip_frames: usize) -> f64 {
    let vals: Vec<f64> = buf.chunks(channels).skip(skip_frames).map(|f| f[channel] as f64).collect();
    (vals.iter().map(|v| v * v).sum::<f64>() / vals.len() as f64).sqrt()
}

/// Largest |second difference| of one channel: a click shows up as a spike.
fn max_second_diff(buf: &[f32], channels: usize) -> f64 {
    let x: Vec<f64> = buf.chunks(channels).map(|f| f[0] as f64).collect();
    x.windows(3).map(|w| (w[2] - 2.0 * w[1] + w[0]).abs()).fold(0.0, f64::max)
}

#[test]
fn flat_is_bit_transparent() {
    let mut p = Processor::new(FS, 2, &EqSettings::FLAT);
    let input = sine(997.0, 0.5, 48_000, 2);
    let mut out = input.clone();
    run(&mut p, &mut out);
    assert_eq!(input, out, "flat must not change a single sample");
}

#[test]
fn flat_graphic_bands_are_skipped_and_wake_up_smoothly() {
    use motioneq_dsp::GraphicLayout;
    let flat = GraphicLayout::ThirtyOne.settings(&[0.0; 31], 0.0);
    let mut p = Processor::new(FS, 2, &flat);
    let input = sine(1000.0, 0.2, 48_000, 2);
    let mut out = input.clone();
    let mut gains = [0f32; 31];
    gains[17] = 6.0; // the 1 kHz band
    let raised = GraphicLayout::ThirtyOne.settings(&gains, 0.0);
    let step = BLOCK * 2;
    for (i, chunk) in out.chunks_mut(step).enumerate() {
        if i == 30 {
            p.apply(&raised);
        }
        p.process_interleaved(chunk);
    }
    assert_eq!(&out[..30 * step], &input[..30 * step], "flat bands must be transparent");
    let w = 2.0 * PI * 1000.0 / FS;
    assert!(max_second_diff(&out, 2) < 2.0 * 0.4 * w * w, "click when a band woke up");
    let gain = 20.0 * (rms(&out, 2, 0, 40 * BLOCK) / rms(&input, 2, 0, 40 * BLOCK)).log10();
    let expected = response::total_db(&raised, 1000.0, FS);
    assert!((gain - expected).abs() < 0.05, "{gain} vs {expected}");
}

#[test]
fn measured_gain_matches_the_response_curve() {
    let settings = EqSettings::with_filters(
        -3.0,
        &[
            FilterParams::low_shelf(120.0, 5.0, 0.7),
            FilterParams::peak(1000.0, 6.0, 1.0),
            FilterParams::high_pass(30.0, 0.707),
            FilterParams::notch(6000.0, 4.0),
        ],
    );
    for freq in [50.0, 300.0, 1000.0, 2500.0, 9000.0] {
        let mut p = Processor::new(FS, 2, &settings);
        let input = sine(freq, 0.1, 48_000, 2);
        let mut out = input.clone();
        run(&mut p, &mut out);
        let measured = 20.0 * (rms(&out, 2, 1, 9600) / rms(&input, 2, 1, 9600)).log10();
        let expected = response::total_db(&settings, freq, FS);
        assert!(
            (measured - expected).abs() < 0.05,
            "{freq} Hz: measured {measured:.3} dB, curve says {expected:.3} dB"
        );
    }
}

#[test]
fn gain_changes_glide_without_clicks() {
    let amp = 0.2;
    let freq = 440.0;
    let mut p = Processor::new(FS, 2, &EqSettings::FLAT);
    let mut out = sine(freq, amp, 48_000, 2);
    let boosted = EqSettings::with_filters(0.0, &[FilterParams::peak(440.0, 9.0, 1.0)]);
    let step = BLOCK * 2;
    for (i, chunk) in out.chunks_mut(step).enumerate() {
        if i == 20 {
            p.apply(&boosted);
        }
        if i == 60 {
            p.apply(&EqSettings::FLAT);
        }
        p.process_interleaved(chunk);
    }
    // A steady sine of amplitude A has |second difference| <= A·w². Allow
    // twice the boosted amplitude; a click would be far bigger.
    let w = 2.0 * PI * freq / FS;
    let bound = 2.0 * amp * 10f64.powf(9.0 / 20.0) * w * w;
    let worst = max_second_diff(&out, 2);
    assert!(worst < bound, "click detected: {worst:.5} > {bound:.5}");
}

#[test]
fn moving_a_filter_and_changing_its_type_stay_smooth() {
    let amp = 0.2;
    let freq = 300.0;
    let mut p = Processor::new(FS, 1, &EqSettings::with_filters(0.0, &[FilterParams::peak(200.0, 6.0, 1.0)]));
    let mut out = sine(freq, amp, 96_000, 1);
    for (i, chunk) in out.chunks_mut(BLOCK).enumerate() {
        // Drag the peak from 200 Hz to 2 kHz over 1 s, one update per block.
        if (10..110).contains(&i) {
            let f = 200.0 * 10f32.powf((i - 10) as f32 / 100.0);
            p.apply(&EqSettings::with_filters(0.0, &[FilterParams::peak(f, 6.0, 1.0)]));
        }
        if i == 130 {
            p.apply(&EqSettings::with_filters(0.0, &[FilterParams::low_shelf(500.0, 6.0, 0.7)]));
        }
        if i == 170 {
            let mut off = EqSettings::with_filters(0.0, &[FilterParams::low_shelf(500.0, 6.0, 0.7)]);
            off.filters[0].enabled = false;
            p.apply(&off);
        }
        p.process_interleaved(chunk);
    }
    let w = 2.0 * PI * freq / FS;
    let bound = 2.0 * amp * 2.0 * w * w; // +6 dB = 2x amplitude
    let worst = max_second_diff(&out, 1);
    assert!(worst < bound, "click detected: {worst:.6} > {bound:.6}");
}

#[test]
fn bypass_crossfades_and_ends_bit_transparent() {
    let mut p = Processor::new(FS, 2, &presets::builtin("Bass Boost").unwrap());
    let input = sine(80.0, 0.3, 48_000, 2);
    let mut out = input.clone();
    let mut bypassed = presets::builtin("Bass Boost").unwrap();
    bypassed.bypass = true;
    let step = BLOCK * 2;
    for (i, chunk) in out.chunks_mut(step).enumerate() {
        if i == 10 {
            p.apply(&bypassed);
        }
        p.process_interleaved(chunk);
    }
    assert!(p.is_bypassed());
    // After the 20 ms fade the output is exactly the input.
    let from = 20 * step;
    assert_eq!(&out[from..], &input[from..]);
    let w = 2.0 * PI * 80.0 / FS;
    let x: Vec<f64> = out.chunks(2).map(|f| f[0] as f64).collect();
    let (at, worst) = x
        .windows(3)
        .map(|w| (w[2] - 2.0 * w[1] + w[0]).abs())
        .enumerate()
        .fold((0, 0.0), |b, (i, v)| if v > b.1 { (i, v) } else { b });
    let bound = 2.0 * 0.6 * w * w;
    assert!(worst < bound, "click at frame {at}: {worst:.6} > {bound:.6}");
}

#[test]
fn output_never_clips_with_the_limiter_on() {
    let hot = EqSettings::with_filters(6.0, &[FilterParams::low_shelf(200.0, 12.0, 0.7)]);
    let mut p = Processor::new(FS, 2, &hot);
    let mut out = sine(60.0, 0.9, 48_000, 2);
    run(&mut p, &mut out);
    let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(peak < 1.0, "peak {peak}");
    let stats = p.take_stats();
    assert!(stats.over_frames > 0 && stats.peak > 1.0 && stats.max_reduction_db > 1.0, "{stats:?}");
    assert_eq!(p.take_stats().over_frames, 0, "stats reset after reading");
}

#[test]
fn nan_input_recovers_instead_of_poisoning_the_filters() {
    let mut p = Processor::new(FS, 2, &presets::builtin("Loudness").unwrap());
    let mut bad = vec![f32::NAN; BLOCK * 2];
    bad[10] = f32::INFINITY;
    p.process_interleaved(&mut bad);
    let mut good = sine(1000.0, 0.2, BLOCK * 4, 2);
    run(&mut p, &mut good);
    assert!(good.iter().all(|v| v.is_finite()), "output still poisoned");
    assert!(p.take_stats().recoveries >= 1);
}

#[test]
fn channels_are_independent() {
    let s = presets::builtin("Bass Boost").unwrap();
    let mut p = Processor::new(FS, 6, &s);
    let mut buf = vec![0f32; BLOCK * 6 * 10];
    for (i, frame) in buf.chunks_mut(6).enumerate() {
        frame[2] = (0.3 * (2.0 * PI * 100.0 * i as f64 / FS).sin()) as f32;
    }
    run(&mut p, &mut buf);
    for frame in buf.chunks(6) {
        for c in [0, 1, 3, 4, 5] {
            assert_eq!(frame[c], 0.0, "silence leaked into channel {c}");
        }
    }
    assert!(rms(&buf, 6, 2, 0) > 0.1);
}

#[test]
fn more_channels_than_supported_pass_through() {
    let mut p = Processor::new(FS, 18, &presets::builtin("Treble").unwrap());
    let mut buf: Vec<f32> = (0..18 * 100).map(|i| ((i % 18) as f32) * 0.01).collect();
    let before = buf.clone();
    p.process_interleaved(&mut buf);
    for (a, b) in buf.chunks(18).zip(before.chunks(18)) {
        assert_eq!(a[16..], b[16..]);
    }
}

#[test]
fn format_change_keeps_the_same_sound() {
    let s = EqSettings::with_filters(0.0, &[FilterParams::peak(1000.0, 6.0, 1.0)]);
    let mut p = Processor::new(44_100.0, 2, &s);
    p.set_format(96_000.0, 1);
    assert_eq!(p.sample_rate(), 96_000.0);
    let input: Vec<f32> = (0..96_000).map(|i| (0.1 * (2.0 * PI * 1000.0 * i as f64 / 96_000.0).sin()) as f32).collect();
    let mut out = input.clone();
    for chunk in out.chunks_mut(960) {
        p.process_interleaved(chunk);
    }
    let gain = 20.0 * (rms(&out, 1, 0, 19_200) / rms(&input, 1, 0, 19_200)).log10();
    assert!((gain - 6.0).abs() < 0.05, "{gain}");
}

#[test]
fn odd_buffer_sizes_are_fine() {
    let mut p = Processor::new(FS, 2, &presets::builtin("Vocal").unwrap());
    let mut buf = sine(500.0, 0.2, 1000, 2);
    for size in [0usize, 1, 2, 3, 7, 33, 999] {
        let len = size.min(buf.len());
        p.process_interleaved(&mut buf[..len]);
    }
    assert!(buf.iter().all(|v| v.is_finite()));
}
