//! MotionEQ's DSP library.
//!
//! Everything here is plain Rust with no Windows code and no dependencies, so
//! it can be tested on its own and then linked into the APO DLL unchanged.
//!
//! Real-time rules: [`Processor::process_interleaved`], [`Processor::apply`]
//! and the response helpers never allocate, lock, block, do I/O or log. A test
//! (`tests/no_alloc.rs`) enforces the "never allocate" part with a counting
//! allocator.

#![forbid(unsafe_code)]

pub mod biquad;
pub mod filter;
pub mod graphic;
pub mod import;
pub mod limiter;
pub mod presets;
pub mod processor;
pub mod ramp;
pub mod response;
pub mod settings;

pub use biquad::{BiquadState, Coeffs};
pub use filter::{FilterKind, FilterParams};
pub use graphic::GraphicLayout;
pub use limiter::Limiter;
pub use processor::{Processor, Stats};
pub use ramp::Ramp;
pub use settings::EqSettings;

/// Most filters one EQ can hold. 31 covers a 31-band graphic EQ; AutoEQ
/// files use at most 10-15.
pub const MAX_FILTERS: usize = 32;

/// Most channels processed. Extra channels (rare beyond 7.1) pass through
/// untouched.
pub const MAX_CHANNELS: usize = 16;

/// Converts decibels to a linear gain factor.
#[inline]
pub fn db_to_gain(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// Converts a linear gain factor to decibels (silence maps to -240 dB).
#[inline]
pub fn gain_to_db(gain: f64) -> f64 {
    20.0 * gain.abs().max(1e-12).log10()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_round_trip() {
        for db in [-30.0, -6.0, 0.0, 3.5, 12.0] {
            assert!((gain_to_db(db_to_gain(db)) - db).abs() < 1e-9);
        }
        assert!((db_to_gain(-6.0206) - 0.5).abs() < 1e-4);
    }
}
