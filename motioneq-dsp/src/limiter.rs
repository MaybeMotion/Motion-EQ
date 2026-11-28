//! Zero-latency clipping protection.
//!
//! A fast peak follower pulls the gain down when a frame would exceed the
//! threshold (0.5 ms attack, 120 ms release). Anything the follower misses
//! on the very first sample of a transient is caught by a smooth soft-clip
//! curve, so the output can never reach 0 dBFS. There is no look-ahead,
//! so it adds no latency.

use crate::db_to_gain;

/// -0.3 dBFS: where gain reduction starts.
pub const THRESHOLD_DB: f64 = -0.3;
const ATTACK_SECONDS: f64 = 0.0005;
const RELEASE_SECONDS: f64 = 0.120;

#[derive(Clone, Copy, Debug)]
pub struct Limiter {
    threshold: f64,
    attack: f64,
    release: f64,
    env: f64,
}

impl Limiter {
    pub fn new(sample_rate: f64) -> Self {
        let mut limiter = Limiter { threshold: db_to_gain(THRESHOLD_DB), attack: 0.0, release: 0.0, env: 1.0 };
        limiter.set_sample_rate(sample_rate);
        limiter
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let fs = sample_rate.max(1000.0);
        self.attack = (-1.0 / (ATTACK_SECONDS * fs)).exp();
        self.release = (-1.0 / (RELEASE_SECONDS * fs)).exp();
    }

    pub fn reset(&mut self) {
        self.env = 1.0;
    }

    /// Current gain factor (1.0 = not limiting).
    pub fn gain(&self) -> f64 {
        self.env
    }

    /// Current gain reduction in dB (0 = not limiting).
    pub fn gain_reduction_db(&self) -> f64 {
        -crate::gain_to_db(self.env)
    }

    /// Processes one frame (one sample per channel) in place. When
    /// `enabled` is false the gain is released smoothly back to unity and
    /// no clipping is applied, so switching the limiter off never clicks.
    #[inline]
    pub fn frame(&mut self, frame: &mut [f64], enabled: bool) {
        let mut peak = 0.0f64;
        for s in frame.iter() {
            peak = peak.max(s.abs());
        }
        let target = if enabled && peak > self.threshold { self.threshold / peak } else { 1.0 };
        let coef = if target < self.env { self.attack } else { self.release };
        self.env = target + (self.env - target) * coef;
        if self.env > 0.999_999 && target == 1.0 {
            self.env = 1.0;
        }

        if self.env != 1.0 {
            for s in frame.iter_mut() {
                *s *= self.env;
            }
        }
        if enabled {
            for s in frame.iter_mut() {
                *s = soft_clip(*s, self.threshold);
            }
        }
    }
}

/// Leaves samples below `threshold` alone and bends anything above it
/// towards (but never reaching) 1.0.
#[inline(always)]
fn soft_clip(x: f64, threshold: f64) -> f64 {
    let a = x.abs();
    if a <= threshold {
        x
    } else {
        let knee = 1.0 - threshold;
        // tanh rounds to exactly 1.0 for big inputs, so cap just below
        // full scale (-0.001 dBFS) to keep the "never reaches 1.0" promise.
        let bent = (threshold + knee * ((a - threshold) / knee).tanh()).min(0.9999);
        bent.copysign(x)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soft_clip_is_bounded_and_continuous() {
        let t = db_to_gain(THRESHOLD_DB);
        assert_eq!(soft_clip(0.5, t), 0.5);
        assert!(soft_clip(100.0, t) < 1.0);
        assert!(soft_clip(-100.0, t) > -1.0);
        assert!((soft_clip(t + 1e-9, t) - t).abs() < 1e-6);
    }

    #[test]
    fn disabled_does_nothing_when_settled() {
        let mut l = Limiter::new(48_000.0);
        let mut frame = [1.7, -0.2];
        l.frame(&mut frame, false);
        assert_eq!(frame, [1.7, -0.2]);
    }
}
