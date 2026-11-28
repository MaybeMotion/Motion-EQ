//! Linear parameter ramps: the reason value changes never click.

/// Moves a value to its target in a straight line over a set number of
/// samples. Setting the same target again does not restart the ramp, so the
/// app can resend unchanged settings freely.
#[derive(Clone, Copy, Debug)]
pub struct Ramp {
    current: f64,
    target: f64,
    step: f64,
    remaining: u32,
}

impl Ramp {
    pub const fn new(value: f64) -> Self {
        Ramp { current: value, target: value, step: 0.0, remaining: 0 }
    }

    /// Starts moving towards `target` over `samples` samples (0 = jump).
    pub fn set_target(&mut self, target: f64, samples: u32) {
        if target == self.target {
            return;
        }
        self.target = target;
        if samples == 0 || target == self.current {
            self.jump(target);
        } else {
            self.step = (target - self.current) / samples as f64;
            self.remaining = samples;
        }
    }

    /// Sets the value immediately, cancelling any ramp.
    pub fn jump(&mut self, value: f64) {
        self.current = value;
        self.target = value;
        self.step = 0.0;
        self.remaining = 0;
    }

    /// Advances one sample and returns the new value.
    #[inline(always)]
    pub fn next(&mut self) -> f64 {
        if self.remaining > 0 {
            self.remaining -= 1;
            if self.remaining == 0 {
                self.current = self.target;
            } else {
                self.current += self.step;
            }
        }
        self.current
    }

    /// Advances `n` samples at once and returns the new value.
    #[inline]
    pub fn advance(&mut self, n: u32) -> f64 {
        if self.remaining > n {
            self.remaining -= n;
            self.current += self.step * n as f64;
        } else if self.remaining > 0 {
            self.remaining = 0;
            self.current = self.target;
        }
        self.current
    }

    #[inline]
    pub fn value(&self) -> f64 {
        self.current
    }

    #[inline]
    pub fn target(&self) -> f64 {
        self.target
    }

    #[inline]
    pub fn is_ramping(&self) -> bool {
        self.remaining > 0
    }

    /// At rest on exactly zero.
    #[inline]
    pub fn is_silent(&self) -> bool {
        self.remaining == 0 && self.current == 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaches_target_exactly() {
        let mut r = Ramp::new(0.0);
        r.set_target(1.0, 4);
        let values: Vec<f64> = (0..6).map(|_| r.next()).collect();
        assert_eq!(values, vec![0.25, 0.5, 0.75, 1.0, 1.0, 1.0]);
        assert!(!r.is_ramping());
    }

    #[test]
    fn same_target_does_not_restart() {
        let mut r = Ramp::new(0.0);
        r.set_target(1.0, 10);
        for _ in 0..5 {
            r.next();
        }
        r.set_target(1.0, 10);
        assert!((r.value() - 0.5).abs() < 1e-12);
        r.advance(5);
        assert_eq!(r.value(), 1.0);
    }

    #[test]
    fn retarget_mid_ramp_starts_from_current() {
        let mut r = Ramp::new(0.0);
        r.set_target(1.0, 10);
        r.advance(5);
        r.set_target(0.0, 5);
        assert!((r.next() - 0.4).abs() < 1e-12);
        r.advance(100);
        assert!(r.is_silent());
    }
}
