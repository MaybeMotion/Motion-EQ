//! Filter types and their user-facing parameters.

/// Lowest centre/corner frequency a filter may use.
pub const FREQ_MIN: f32 = 10.0;
/// Highest centre/corner frequency (clamped further to just below Nyquist).
pub const FREQ_MAX: f32 = 24_000.0;
/// Gain range for peak and shelf filters, in dB.
pub const GAIN_MIN: f32 = -30.0;
pub const GAIN_MAX: f32 = 30.0;
/// Q range.
pub const Q_MIN: f32 = 0.1;
pub const Q_MAX: f32 = 30.0;
/// Butterworth Q, the usual default for shelves and passes.
pub const Q_BUTTERWORTH: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// The filter shapes MotionEQ supports. `repr(u8)` so the value can be
/// shared with the APO over shared memory as a single byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FilterKind {
    Peak = 0,
    LowShelf = 1,
    HighShelf = 2,
    LowPass = 3,
    HighPass = 4,
    Notch = 5,
}

impl FilterKind {
    pub const ALL: [FilterKind; 6] = [
        FilterKind::Peak,
        FilterKind::LowShelf,
        FilterKind::HighShelf,
        FilterKind::LowPass,
        FilterKind::HighPass,
        FilterKind::Notch,
    ];

    /// Decodes the byte form; unknown values give `None`.
    pub fn from_u8(value: u8) -> Option<Self> {
        Self::ALL.get(value as usize).copied()
    }

    /// Whether the gain control means anything for this shape.
    pub fn uses_gain(self) -> bool {
        matches!(self, FilterKind::Peak | FilterKind::LowShelf | FilterKind::HighShelf)
    }

    /// Display name.
    pub fn name(self) -> &'static str {
        match self {
            FilterKind::Peak => "Peak",
            FilterKind::LowShelf => "Low shelf",
            FilterKind::HighShelf => "High shelf",
            FilterKind::LowPass => "Low pass",
            FilterKind::HighPass => "High pass",
            FilterKind::Notch => "Notch",
        }
    }
}

/// One filter as the user sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilterParams {
    pub kind: FilterKind,
    pub freq_hz: f32,
    /// Ignored by low/high pass and notch.
    pub gain_db: f32,
    pub q: f32,
    pub enabled: bool,
}

impl Default for FilterParams {
    /// A disabled, neutral peak at 1 kHz (used for empty slots).
    fn default() -> Self {
        FilterParams {
            kind: FilterKind::Peak,
            freq_hz: 1000.0,
            gain_db: 0.0,
            q: 1.0,
            enabled: false,
        }
    }
}

impl FilterParams {
    pub const fn new(kind: FilterKind, freq_hz: f32, gain_db: f32, q: f32) -> Self {
        FilterParams { kind, freq_hz, gain_db, q, enabled: true }
    }

    pub const fn peak(freq_hz: f32, gain_db: f32, q: f32) -> Self {
        Self::new(FilterKind::Peak, freq_hz, gain_db, q)
    }

    pub const fn low_shelf(freq_hz: f32, gain_db: f32, q: f32) -> Self {
        Self::new(FilterKind::LowShelf, freq_hz, gain_db, q)
    }

    pub const fn high_shelf(freq_hz: f32, gain_db: f32, q: f32) -> Self {
        Self::new(FilterKind::HighShelf, freq_hz, gain_db, q)
    }

    pub const fn low_pass(freq_hz: f32, q: f32) -> Self {
        Self::new(FilterKind::LowPass, freq_hz, 0.0, q)
    }

    pub const fn high_pass(freq_hz: f32, q: f32) -> Self {
        Self::new(FilterKind::HighPass, freq_hz, 0.0, q)
    }

    pub const fn notch(freq_hz: f32, q: f32) -> Self {
        Self::new(FilterKind::Notch, freq_hz, 0.0, q)
    }

    /// Clamps every value into its legal range. NaN or infinite values (from
    /// a corrupt file or shared memory) are replaced with safe defaults.
    pub fn sanitized(self) -> Self {
        FilterParams {
            kind: self.kind,
            freq_hz: clean(self.freq_hz, FREQ_MIN, FREQ_MAX, 1000.0),
            gain_db: if self.kind.uses_gain() {
                clean(self.gain_db, GAIN_MIN, GAIN_MAX, 0.0)
            } else {
                0.0
            },
            q: clean(self.q, Q_MIN, Q_MAX, Q_BUTTERWORTH),
            enabled: self.enabled,
        }
    }

    /// True when the filter has no audible effect.
    pub fn is_identity(&self) -> bool {
        !self.enabled || (self.kind.uses_gain() && self.gain_db.abs() < 1e-4)
    }
}

fn clean(value: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(lo, hi)
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_byte_round_trip() {
        for kind in FilterKind::ALL {
            assert_eq!(FilterKind::from_u8(kind as u8), Some(kind));
        }
        assert_eq!(FilterKind::from_u8(200), None);
    }

    #[test]
    fn sanitize_replaces_garbage() {
        let bad = FilterParams {
            kind: FilterKind::Peak,
            freq_hz: f32::NAN,
            gain_db: 900.0,
            q: f32::INFINITY,
            enabled: true,
        }
        .sanitized();
        assert_eq!(bad.freq_hz, 1000.0);
        assert_eq!(bad.gain_db, GAIN_MAX);
        assert_eq!(bad.q, Q_BUTTERWORTH);

        let pass = FilterParams::new(FilterKind::LowPass, 2.0, 6.0, 0.01).sanitized();
        assert_eq!(pass.freq_hz, FREQ_MIN);
        assert_eq!(pass.gain_db, 0.0, "passes ignore gain");
        assert_eq!(pass.q, Q_MIN);
    }
}
