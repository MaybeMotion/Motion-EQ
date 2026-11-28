//! Built-in presets. The app wraps these in its own preset files (names,
//! JSON); the DSP only knows the sound. Each one gets a preamp that exactly
//! cancels its biggest boost, so none of them can clip.

use crate::filter::{FilterParams, Q_BUTTERWORTH};
use crate::settings::EqSettings;

pub const BUILTIN_NAMES: [&str; 5] = ["Flat", "Bass Boost", "Vocal", "Treble", "Loudness"];

/// Looks up a built-in by name. Case, spaces and dashes are ignored, so
/// "bass-boost" and "Bass Boost" both work.
pub fn builtin(name: &str) -> Option<EqSettings> {
    let filters: &[FilterParams] = if same_name(name, "Flat") {
        &[]
    } else if same_name(name, "Bass Boost") {
        &[FilterParams::low_shelf(105.0, 6.0, Q_BUTTERWORTH)]
    } else if same_name(name, "Vocal") {
        &[
            FilterParams::low_shelf(150.0, -2.0, Q_BUTTERWORTH),
            FilterParams::peak(1000.0, 1.5, 1.0),
            FilterParams::peak(3000.0, 3.0, 1.0),
            FilterParams::high_shelf(10000.0, -1.0, Q_BUTTERWORTH),
        ]
    } else if same_name(name, "Treble") {
        &[FilterParams::high_shelf(5000.0, 5.0, Q_BUTTERWORTH)]
    } else if same_name(name, "Loudness") {
        &[
            FilterParams::low_shelf(80.0, 6.0, Q_BUTTERWORTH),
            FilterParams::high_shelf(10000.0, 4.0, Q_BUTTERWORTH),
        ]
    } else {
        return None;
    };
    let mut s = EqSettings::with_filters(0.0, filters);
    s.preamp_db = s.suggested_preamp_db();
    Some(s)
}

fn same_name(a: &str, b: &str) -> bool {
    let squash = |s: &str| {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(|c| c.to_lowercase())
            .collect::<String>()
    };
    squash(a) == squash(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_exists_and_cannot_clip() {
        for name in BUILTIN_NAMES {
            let s = builtin(name).unwrap_or_else(|| panic!("{name} missing"));
            assert!(!s.may_clip(), "{name} can clip");
        }
        assert!(builtin("bass-boost").is_some());
        assert!(builtin("LOUDNESS").is_some());
        assert!(builtin("nope").is_none());
    }
}
