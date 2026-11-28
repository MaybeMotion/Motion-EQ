//! The real-time EQ processor.
//!
//! How changes stay click-free:
//! - Frequency (log scale), gain and Q glide to new values over the ramp
//!   time (20 ms by default); coefficients are redesigned every 16 samples
//!   while they glide.
//! - Each filter has a wet/dry "mix" that fades it in when enabled and out
//!   when disabled. Changing a filter's type fades the old shape out, swaps,
//!   then fades the new one in.
//! - Preamp glides; bypass is a crossfade between the processed and the
//!   untouched signal.
//! - Fades use an S-curve (smoothstep), so they have no corner where they
//!   start or stop.
//!
//! Real-time safety: nothing in `apply`, `process_interleaved`, `set_format`
//! or `take_stats` allocates, locks, blocks or does I/O. All memory is inside
//! the struct (about 16 KB), so the APO allocates it once, outside the audio
//! thread.

use crate::biquad::{BiquadState, Coeffs};
use crate::filter::{FilterKind, FilterParams};
use crate::limiter::Limiter;
use crate::ramp::Ramp;
use crate::settings::EqSettings;
use crate::{db_to_gain, gain_to_db, MAX_CHANNELS, MAX_FILTERS};

/// Default glide time for every parameter change.
pub const DEFAULT_RAMP_MS: f64 = 20.0;
/// Coefficients are redesigned this often (in samples) while gliding.
const SUB_BLOCK: usize = 16;

/// Levels measured since the last [`Processor::take_stats`] call, for the
/// app's clipping indicator.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    /// Highest level after the EQ, before clipping protection (1.0 = 0 dBFS).
    pub peak: f32,
    /// Frames that would have clipped without protection.
    pub over_frames: u32,
    /// Deepest gain reduction the limiter applied, in dB (0 = none).
    pub max_reduction_db: f32,
    /// Times the processor reset itself after invalid numbers (NaN/inf).
    pub recoveries: u32,
}

#[derive(Clone, Copy)]
struct Slot {
    /// Shape currently running.
    kind: FilterKind,
    /// What the latest settings asked for.
    want: FilterParams,
    log2_freq: Ramp,
    gain_db: Ramp,
    ln_q: Ramp,
    mix: Ramp,
    coeffs: Coeffs,
    running: bool,
    /// Settled at exactly 0 dB (a flat graphic band): mathematically
    /// transparent, so it is skipped. Its memory stays zero, which makes
    /// picking it back up seamless.
    skip: bool,
    states: [BiquadState; MAX_CHANNELS],
}

impl Slot {
    const IDLE: Slot = Slot {
        kind: FilterKind::Peak,
        want: FilterParams {
            kind: FilterKind::Peak,
            freq_hz: 1000.0,
            gain_db: 0.0,
            q: 1.0,
            enabled: false,
        },
        log2_freq: Ramp::new(9.965_784_284_662_087), // log2(1000)
        gain_db: Ramp::new(0.0),
        ln_q: Ramp::new(0.0),
        mix: Ramp::new(0.0),
        coeffs: Coeffs::IDENTITY,
        running: false,
        skip: false,
        states: [BiquadState::ZERO; MAX_CHANNELS],
    };

    fn params_ramping(&self) -> bool {
        self.log2_freq.is_ramping() || self.gain_db.is_ramping() || self.ln_q.is_ramping()
    }

    fn design(&mut self, fs: f64) {
        self.coeffs = Coeffs::design(
            self.kind,
            self.log2_freq.value().exp2(),
            self.gain_db.value(),
            self.ln_q.value().exp(),
            fs,
        );
    }

    /// Takes the wanted shape and values immediately.
    fn jump_to_want(&mut self, fs: f64) {
        self.kind = self.want.kind;
        self.log2_freq.jump((self.want.freq_hz as f64).log2());
        self.gain_db.jump(self.want.gain_db as f64);
        self.ln_q.jump((self.want.q as f64).ln());
        self.design(fs);
    }

    fn glide_to_want(&mut self, samples: u32) {
        self.log2_freq.set_target((self.want.freq_hz as f64).log2(), samples);
        self.gain_db.set_target(self.want.gain_db as f64, samples);
        self.ln_q.set_target((self.want.q as f64).ln(), samples);
    }

    fn want_mix(&self) -> f64 {
        if self.want.enabled {
            1.0
        } else {
            0.0
        }
    }

    fn reset_states(&mut self) {
        for s in self.states.iter_mut() {
            s.reset();
        }
    }
}

pub struct Processor {
    sample_rate: f64,
    channels: usize,
    ramp_ms: f64,
    ramp_samples: u32,
    slots: [Slot; MAX_FILTERS],
    preamp: Ramp,
    wet: Ramp,
    limiter: Limiter,
    limiter_on: bool,
    /// Bypass has settled and filter memory was cleared.
    idle: bool,
    stats: Stats,
    min_limiter_gain: f64,
}

impl Processor {
    /// Creates a processor already running `settings` (no fade-in).
    pub fn new(sample_rate: f64, channels: usize, settings: &EqSettings) -> Self {
        let fs = clean_rate(sample_rate);
        let mut p = Processor {
            sample_rate: fs,
            channels,
            ramp_ms: DEFAULT_RAMP_MS,
            ramp_samples: ramp_len(fs, DEFAULT_RAMP_MS),
            slots: [Slot::IDLE; MAX_FILTERS],
            preamp: Ramp::new(1.0),
            wet: Ramp::new(1.0),
            limiter: Limiter::new(fs),
            limiter_on: true,
            idle: false,
            stats: Stats::default(),
            min_limiter_gain: 1.0,
        };
        p.apply_now(settings);
        p
    }

    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// The processor adds no delay.
    pub fn latency_frames(&self) -> usize {
        0
    }

    /// True once bypass has fully faded in (audio is untouched).
    pub fn is_bypassed(&self) -> bool {
        self.wet.is_silent()
    }

    /// Changes the glide time for future changes (0 = instant, for tests).
    pub fn set_ramp_ms(&mut self, ms: f64) {
        self.ramp_ms = if ms.is_finite() { ms.clamp(0.0, 1000.0) } else { DEFAULT_RAMP_MS };
        self.ramp_samples = ramp_len(self.sample_rate, self.ramp_ms);
    }

    /// Call when the stream format changes. Clears filter memory (the old
    /// samples belong to a different stream) and redesigns every filter.
    pub fn set_format(&mut self, sample_rate: f64, channels: usize) {
        let fs = clean_rate(sample_rate);
        if fs == self.sample_rate && channels == self.channels {
            return;
        }
        self.sample_rate = fs;
        self.channels = channels;
        self.ramp_samples = ramp_len(fs, self.ramp_ms);
        self.limiter.set_sample_rate(fs);
        self.limiter.reset();
        for slot in self.slots.iter_mut() {
            slot.design(fs);
            slot.reset_states();
        }
    }

    /// Clears filter memory and the limiter, e.g. when a stream restarts.
    pub fn reset(&mut self) {
        for slot in self.slots.iter_mut() {
            slot.reset_states();
        }
        self.limiter.reset();
    }

    /// Glides to new settings. Safe to call every block with the same
    /// settings: unchanged values don't restart their glide.
    pub fn apply(&mut self, settings: &EqSettings) {
        self.apply_with(settings, self.ramp_samples);
    }

    /// Jumps to new settings with no glide (for start-up).
    pub fn apply_now(&mut self, settings: &EqSettings) {
        self.apply_with(settings, 0);
    }

    fn apply_with(&mut self, settings: &EqSettings, ramp: u32) {
        let s = settings.sanitized();
        let fs = self.sample_rate;
        for (i, slot) in self.slots.iter_mut().enumerate() {
            let want = if i < s.filter_count { s.filters[i] } else { FilterParams::default() };
            if ramp != 0 && want == slot.want {
                continue;
            }
            slot.want = want;
            let mix = slot.want_mix();
            if ramp == 0 {
                if slot.kind != want.kind {
                    slot.reset_states();
                }
                slot.jump_to_want(fs);
                slot.mix.jump(mix);
            } else if slot.mix.is_silent() {
                // Not audible yet: take the new values at once, then fade in.
                if slot.kind != want.kind {
                    slot.reset_states();
                }
                slot.jump_to_want(fs);
                slot.mix.set_target(mix, ramp);
            } else if slot.kind != want.kind {
                // Fade the old shape out; update_block swaps it once silent.
                slot.mix.set_target(0.0, ramp);
            } else {
                slot.glide_to_want(ramp);
                slot.mix.set_target(mix, ramp);
            }
            slot.running = !slot.mix.is_silent();
        }

        self.preamp.set_target(db_to_gain(s.preamp_db as f64), ramp);
        self.wet.set_target(if s.bypass { 0.0 } else { 1.0 }, ramp);
        self.limiter_on = s.limiter;
    }

    /// Returns and resets the levels measured since the last call.
    pub fn take_stats(&mut self) -> Stats {
        let mut s = self.stats;
        s.max_reduction_db = (-gain_to_db(self.min_limiter_gain)).max(0.0) as f32;
        self.stats = Stats::default();
        self.min_limiter_gain = 1.0;
        s
    }

    /// Processes interleaved float samples in place (`channels` samples per
    /// frame). A trailing partial frame and channels beyond [`MAX_CHANNELS`]
    /// are left untouched.
    pub fn process_interleaved(&mut self, buf: &mut [f32]) {
        let ch = self.channels;
        if ch == 0 || buf.len() < ch {
            return;
        }

        if self.wet.is_silent() {
            // Fully bypassed: leave the audio bit-for-bit untouched.
            if !self.idle {
                self.settle();
                self.idle = true;
            }
            return;
        }
        self.idle = false;

        let pch = ch.min(MAX_CHANNELS);
        let frames = buf.len() / ch;
        let mut frame = [0f64; MAX_CHANNELS];
        let mut dry = [0f64; MAX_CHANNELS];
        let mut bad = false;

        let mut start = 0;
        while start < frames {
            let n = (frames - start).min(SUB_BLOCK);
            self.update_block(n as u32);

            for i in start..start + n {
                let samples = &mut buf[i * ch..i * ch + pch];
                let wet = smoothstep(self.wet.next());
                let pre = self.preamp.next();
                for c in 0..pch {
                    let x = samples[c] as f64;
                    dry[c] = x;
                    frame[c] = x * pre;
                }

                for slot in self.slots.iter_mut() {
                    if !slot.running || slot.skip {
                        continue;
                    }
                    let m = smoothstep(slot.mix.next());
                    let co = slot.coeffs;
                    for c in 0..pch {
                        let y = slot.states[c].tick(&co, frame[c]);
                        frame[c] += m * (y - frame[c]);
                    }
                }

                let mut peak = 0.0f64;
                for v in frame[..pch].iter() {
                    peak = peak.max(v.abs());
                }
                if peak > 1.0 {
                    self.stats.over_frames = self.stats.over_frames.saturating_add(1);
                }
                if peak as f32 > self.stats.peak {
                    self.stats.peak = peak as f32;
                }

                self.limiter.frame(&mut frame[..pch], self.limiter_on);
                self.min_limiter_gain = self.min_limiter_gain.min(self.limiter.gain());

                for c in 0..pch {
                    let out = dry[c] + wet * (frame[c] - dry[c]);
                    if out.is_finite() {
                        samples[c] = out as f32;
                    } else {
                        // Never send NaN/inf on: pass the input through.
                        samples[c] = dry[c] as f32;
                        bad = true;
                    }
                }
            }
            start += n;
        }

        for slot in self.slots.iter_mut().filter(|s| s.running) {
            for st in slot.states[..pch].iter_mut() {
                st.flush_denormals();
                bad |= !st.is_finite();
            }
        }
        if bad {
            self.reset();
            self.stats.recoveries = self.stats.recoveries.saturating_add(1);
        }
    }

    /// Advances glides by `n` samples and redesigns coefficients that moved.
    fn update_block(&mut self, n: u32) {
        let fs = self.sample_rate;
        let ramp = self.ramp_samples;
        for slot in self.slots.iter_mut() {
            if slot.kind != slot.want.kind && slot.mix.is_silent() {
                slot.reset_states();
                slot.jump_to_want(fs);
                slot.mix.set_target(slot.want_mix(), ramp);
            }
            if slot.params_ramping() {
                slot.log2_freq.advance(n);
                slot.gain_db.advance(n);
                slot.ln_q.advance(n);
                slot.design(fs);
            }
            let was_running = slot.running;
            slot.running = !slot.mix.is_silent();
            if was_running && !slot.running {
                slot.reset_states();
            }
            let was_skipped = slot.skip;
            slot.skip = slot.running
                && slot.kind.uses_gain()
                && slot.gain_db.value() == 0.0
                && !slot.params_ramping()
                && !slot.mix.is_ramping();
            if slot.skip && !was_skipped {
                slot.reset_states();
            }
        }
    }

    /// Finishes every glide at once and clears memory (used when bypass
    /// settles, so turning the EQ back on starts clean).
    fn settle(&mut self) {
        let fs = self.sample_rate;
        for slot in self.slots.iter_mut() {
            slot.jump_to_want(fs);
            slot.mix.jump(slot.want_mix());
            slot.running = !slot.mix.is_silent();
            slot.reset_states();
        }
        self.preamp.jump(self.preamp.target());
        self.limiter.reset();
    }
}

/// S-shaped fade curve: starts and ends with zero slope, so fades have no
/// audible "corner" where they begin or finish.
#[inline(always)]
fn smoothstep(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

fn clean_rate(sample_rate: f64) -> f64 {
    if sample_rate.is_finite() && (1000.0..=1_536_000.0).contains(&sample_rate) {
        sample_rate
    } else {
        48_000.0
    }
}

fn ramp_len(fs: f64, ms: f64) -> u32 {
    (fs * ms / 1000.0).round() as u32
}
