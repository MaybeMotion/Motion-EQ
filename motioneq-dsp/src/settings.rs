//! One complete EQ setting: preamp, filters, bypass and limiter.
//!
//! This is a fixed-size `Copy` type (no `Vec`) so it can be copied in and out
//! of shared memory and applied on the audio thread without allocating.

use crate::filter::FilterParams;
use crate::{response, MAX_FILTERS};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqSettings {
    /// Gain applied before the filters, in dB (usually negative).
    pub preamp_db: f32,
    /// Only the first `filter_count` entries are used.
    pub filters: [FilterParams; MAX_FILTERS],
    pub filter_count: usize,
    /// True = audio passes through untouched (crossfaded, never clicks).
    pub bypass: bool,
    /// Clipping protection on the output.
    pub limiter: bool,
}

impl Default for EqSettings {
    fn default() -> Self {
        Self::FLAT
    }
}

impl EqSettings {
    /// No filters, 0 dB preamp, limiter on.
    pub const FLAT: EqSettings = EqSettings {
        preamp_db: 0.0,
        filters: [FilterParams {
            kind: crate::FilterKind::Peak,
            freq_hz: 1000.0,
            gain_db: 0.0,
            q: 1.0,
            enabled: false,
        }; MAX_FILTERS],
        filter_count: 0,
        bypass: false,
        limiter: true,
    };

    /// Builds settings from a list of filters (extra filters past
    /// [`MAX_FILTERS`] are dropped).
    pub fn with_filters(preamp_db: f32, filters: &[FilterParams]) -> Self {
        let mut s = Self::FLAT;
        s.preamp_db = preamp_db;
        for f in filters.iter().take(MAX_FILTERS) {
            s.push(*f);
        }
        s
    }

    /// The filters in use.
    pub fn active_filters(&self) -> &[FilterParams] {
        &self.filters[..self.filter_count.min(MAX_FILTERS)]
    }

    /// Adds a filter; returns false when full.
    pub fn push(&mut self, filter: FilterParams) -> bool {
        if self.filter_count >= MAX_FILTERS {
            return false;
        }
        self.filters[self.filter_count] = filter;
        self.filter_count += 1;
        true
    }

    /// Removes the filter at `index` (later filters move up).
    pub fn remove(&mut self, index: usize) {
        let count = self.filter_count.min(MAX_FILTERS);
        if index >= count {
            return;
        }
        self.filters.copy_within(index + 1..count, index);
        self.filters[count - 1] = FilterParams::default();
        self.filter_count = count - 1;
    }

    /// Every value clamped into range; safe to feed to the processor even
    /// if it came from a corrupt file.
    pub fn sanitized(&self) -> Self {
        let mut s = *self;
        s.preamp_db = if self.preamp_db.is_finite() { self.preamp_db.clamp(-30.0, 30.0) } else { 0.0 };
        s.filter_count = self.filter_count.min(MAX_FILTERS);
        for f in s.filters.iter_mut() {
            *f = f.sanitized();
        }
        s
    }

    /// Highest boost the filters produce anywhere from 20 Hz to 20 kHz, in
    /// dB (0 if they only cut).
    pub fn peak_boost_db(&self) -> f32 {
        response::peak_gain_db(self.active_filters(), response::GRAPH_SAMPLE_RATE).max(0.0) as f32
    }

    /// The preamp that exactly cancels the biggest boost, so a full-scale
    /// signal cannot clip (0 or negative).
    pub fn suggested_preamp_db(&self) -> f32 {
        let p = -self.peak_boost_db();
        // Round down to the next 0.1 dB so the suggestion looks tidy and
        // still leaves no positive headroom.
        (p * 10.0).floor() / 10.0
    }

    /// Peak gain including the preamp: above 0 means loud material can clip
    /// (the limiter will catch it, but the warning should show).
    pub fn headroom_db(&self) -> f32 {
        self.peak_boost_db() + self.preamp_db
    }

    /// True when loud material can clip.
    pub fn may_clip(&self) -> bool {
        self.headroom_db() > 0.05
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_and_remove() {
        let mut s = EqSettings::FLAT;
        assert!(s.push(FilterParams::peak(100.0, 3.0, 1.0)));
        assert!(s.push(FilterParams::peak(200.0, 3.0, 1.0)));
        assert!(s.push(FilterParams::peak(300.0, 3.0, 1.0)));
        s.remove(1);
        assert_eq!(s.filter_count, 2);
        assert_eq!(s.filters[0].freq_hz, 100.0);
        assert_eq!(s.filters[1].freq_hz, 300.0);
        s.remove(9);
        assert_eq!(s.filter_count, 2);

        let mut full = EqSettings::FLAT;
        for _ in 0..MAX_FILTERS {
            assert!(full.push(FilterParams::peak(1000.0, 0.0, 1.0)));
        }
        assert!(!full.push(FilterParams::peak(1000.0, 0.0, 1.0)));
    }

    #[test]
    fn suggested_preamp_cancels_boost() {
        let s = EqSettings::with_filters(0.0, &[FilterParams::peak(1000.0, 6.0, 1.0)]);
        assert!((s.peak_boost_db() - 6.0).abs() < 0.05);
        assert!(s.suggested_preamp_db() <= -6.0 + 1e-3);
        assert!(s.may_clip());

        let mut safe = s;
        safe.preamp_db = s.suggested_preamp_db();
        assert!(!safe.may_clip());

        let cut = EqSettings::with_filters(0.0, &[FilterParams::peak(1000.0, -6.0, 1.0)]);
        assert_eq!(cut.suggested_preamp_db(), 0.0);
    }
}
