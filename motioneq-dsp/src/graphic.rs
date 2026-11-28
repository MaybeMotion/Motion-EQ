//! Graphic EQ layouts: fixed bands that become ordinary peak filters.

use crate::filter::FilterParams;
use crate::settings::EqSettings;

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

    /// Q matching each band's width: one octave (√2) or a third of an
    /// octave (≈4.32).
    pub fn q(self) -> f32 {
        match self {
            GraphicLayout::Ten => std::f32::consts::SQRT_2,
            GraphicLayout::ThirtyOne => {
                let r = 2f32.powf(1.0 / 3.0);
                r.sqrt() / (r - 1.0)
            }
        }
    }

    /// Turns slider positions (dB, one per band; missing ones count as 0)
    /// into settings the processor can run.
    pub fn settings(self, gains_db: &[f32], preamp_db: f32) -> EqSettings {
        let q = self.q();
        let mut s = EqSettings::FLAT;
        s.preamp_db = preamp_db;
        for (i, freq) in self.frequencies().iter().enumerate() {
            let gain = gains_db.get(i).copied().unwrap_or(0.0);
            s.push(FilterParams::peak(*freq, gain, q));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_FILTERS;

    #[test]
    fn layouts_fit_and_have_sane_q() {
        assert!(GraphicLayout::ThirtyOne.band_count() <= MAX_FILTERS);
        assert!((GraphicLayout::Ten.q() - 1.414).abs() < 0.01);
        assert!((GraphicLayout::ThirtyOne.q() - 4.32).abs() < 0.01);
    }

    #[test]
    fn flat_sliders_are_identity() {
        let s = GraphicLayout::ThirtyOne.settings(&[0.0; 31], 0.0);
        assert_eq!(s.filter_count, 31);
        assert!(s.active_filters().iter().all(|f| f.is_identity()));
    }
}
