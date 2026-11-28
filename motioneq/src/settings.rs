//! MotionEQ's settings, kept in `%APPDATA%\Motion\MotionEQ\settings.toml`.
//! Unknown or missing values fall back to defaults, so the file can be edited
//! by hand and older files keep working as settings are added.

use motioneq_dsp::{EqSettings, GraphicLayout};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Slider range of the graphic EQ, in dB.
pub const GRAPHIC_RANGE_DB: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Animations {
    /// Follow Windows' "Animation effects" setting.
    #[default]
    Auto,
    Full,
    Reduced,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Theme id, e.g. "midnight" (themes in `%APPDATA%\Motion\themes` work too).
    pub theme: String,
    pub animations: Animations,
    /// Windows 11's Mica backdrop (dark themes, Transparency effects on).
    pub glass: bool,
    /// Use the theme and motion setting shared in `%APPDATA%\Motion\suite.toml`.
    pub follow_suite: bool,
    pub eq: EqConfig,
}

/// The EQ as the user set it up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqConfig {
    /// 10 or 31.
    pub bands: u8,
    pub gains10: Vec<f32>,
    pub gains31: Vec<f32>,
    pub preamp_db: f32,
    /// Keep the preamp at exactly the level that prevents clipping.
    pub auto_preamp: bool,
    pub bypass: bool,
    /// Clipping protection in the engine.
    pub limiter: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: motion_theme::DEFAULT_THEME.to_string(),
            animations: Animations::Auto,
            glass: true,
            follow_suite: true,
            eq: EqConfig::default(),
        }
    }
}

impl Default for EqConfig {
    fn default() -> Self {
        Self {
            bands: 10,
            gains10: vec![0.0; 10],
            gains31: vec![0.0; 31],
            preamp_db: 0.0,
            auto_preamp: true,
            bypass: false,
            limiter: true,
        }
    }
}

impl EqConfig {
    pub fn layout(&self) -> GraphicLayout {
        if self.bands == 31 {
            GraphicLayout::ThirtyOne
        } else {
            GraphicLayout::Ten
        }
    }

    pub fn gains(&self) -> &[f32] {
        match self.layout() {
            GraphicLayout::Ten => &self.gains10,
            GraphicLayout::ThirtyOne => &self.gains31,
        }
    }

    pub fn gains_mut(&mut self) -> &mut Vec<f32> {
        match self.layout() {
            GraphicLayout::Ten => &mut self.gains10,
            GraphicLayout::ThirtyOne => &mut self.gains31,
        }
    }

    /// Fixes lengths and ranges after loading a hand-edited file.
    fn tidy(&mut self) {
        if self.bands != 31 {
            self.bands = 10;
        }
        for (gains, n) in [(&mut self.gains10, 10), (&mut self.gains31, 31)] {
            gains.resize(n, 0.0);
            for g in gains.iter_mut() {
                *g = if g.is_finite() { g.clamp(-GRAPHIC_RANGE_DB, GRAPHIC_RANGE_DB) } else { 0.0 };
            }
        }
        if !self.preamp_db.is_finite() {
            self.preamp_db = 0.0;
        }
        self.preamp_db = self.preamp_db.clamp(-24.0, 6.0);
    }

    /// The preamp the engine should use (automatic or the user's).
    pub fn effective_preamp(&self) -> f32 {
        if self.auto_preamp {
            self.layout().settings(self.gains(), 0.0).suggested_preamp_db()
        } else {
            self.preamp_db
        }
    }

    /// What the engine runs.
    pub fn to_engine(&self) -> EqSettings {
        let mut s = self.layout().settings(self.gains(), self.effective_preamp());
        s.bypass = self.bypass;
        s.limiter = self.limiter;
        s
    }
}

impl Settings {
    pub fn dir() -> PathBuf {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        base.join("Motion").join("MotionEQ")
    }

    pub fn path() -> PathBuf {
        Self::dir().join("settings.toml")
    }

    pub fn load() -> Self {
        let mut s: Settings = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|text| toml::from_str(text.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();
        s.eq.tidy();
        s
    }

    /// Saves without ever leaving a half-written file.
    pub fn save(&self) {
        let Ok(body) = toml::to_string_pretty(self) else { return };
        let text = format!("# MotionEQ settings. Changes made in the app are saved here automatically.\n\n{body}");
        let path = Self::path();
        let _ = std::fs::create_dir_all(Self::dir());
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    pub fn reduced_motion(&self) -> bool {
        match self.animations {
            Animations::Auto => !motion_ui::winprefs::animations_enabled(),
            Animations::Full => false,
            Animations::Reduced => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_values_use_defaults_and_bad_ones_are_fixed() {
        let mut s: Settings = toml::from_str("theme = \"ember\"\n[eq]\nbands = 7\ngains10 = [3.0, 99.0]").unwrap();
        s.eq.tidy();
        assert_eq!(s.theme, "ember");
        assert_eq!(s.eq.bands, 10);
        assert_eq!(s.eq.gains10.len(), 10);
        assert_eq!(s.eq.gains10[1], GRAPHIC_RANGE_DB);
        assert_eq!(s.eq.gains31.len(), 31);
        assert!(s.follow_suite && s.eq.limiter && s.eq.auto_preamp);
    }

    #[test]
    fn auto_preamp_prevents_clipping() {
        let mut eq = EqConfig::default();
        eq.gains10[2] = 9.0;
        let s = eq.to_engine();
        assert!(!s.may_clip());
        assert!(s.preamp_db <= -8.9);
        eq.auto_preamp = false;
        eq.preamp_db = 0.0;
        assert!(eq.to_engine().may_clip());
    }
}
