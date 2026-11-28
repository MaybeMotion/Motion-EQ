//! MotionEQ's settings, kept in `%APPDATA%\Motion\MotionEQ\settings.toml`.
//! Unknown or missing values fall back to defaults, so the file can be edited
//! by hand and older files keep working as settings are added.

use motioneq_dsp::filter::{FilterKind, FilterParams};
use motioneq_dsp::{EqSettings, GraphicLayout, MAX_FILTERS};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT_ID: AtomicU32 = AtomicU32::new(1);

/// A new identity for a parametric filter (for the UI only).
pub fn next_id() -> u32 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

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
    /// The EQ being edited: the current device's.
    pub eq: EqConfig,
    /// Closing the window keeps MotionEQ in the tray.
    pub close_to_tray: bool,
    /// The "still running in the tray" note has been shown once.
    pub tray_hint_shown: bool,
    /// Each playback device keeps its own EQ, switched automatically.
    pub per_device: bool,
    /// The device `eq` belongs to ("{guid}").
    pub current_device: Option<String>,
    /// Every device's EQ, by device GUID.
    pub devices: std::collections::BTreeMap<String, DeviceProfile>,
    pub hotkeys: HotkeySettings,
    /// Parametric EQ shown as sliders (one per filter) instead of the curve.
    pub param_sliders: bool,
}

/// One playback device's EQ.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceProfile {
    pub name: String,
    pub eq: EqConfig,
}

impl Default for DeviceProfile {
    fn default() -> Self {
        DeviceProfile { name: String::new(), eq: EqConfig::default() }
    }
}

/// A global keyboard shortcut, e.g. Ctrl+Alt+E.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shortcut {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// egui's key name, e.g. "E", "PageDown", "F9".
    pub key: String,
}

impl Default for Shortcut {
    fn default() -> Self {
        Shortcut { ctrl: true, alt: true, shift: false, win: false, key: String::new() }
    }
}

impl Shortcut {
    pub fn new(ctrl: bool, alt: bool, shift: bool, key: &str) -> Self {
        Shortcut { ctrl, alt, shift, win: false, key: key.to_string() }
    }

    /// "Ctrl+Alt+E".
    pub fn label(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.win {
            parts.push("Win");
        }
        let key = match self.key.as_str() {
            "PageUp" => "Page Up",
            "PageDown" => "Page Down",
            "OpenBracket" => "[",
            "CloseBracket" => "]",
            k => k,
        };
        parts.push(key);
        parts.join("+")
    }
}

/// The global shortcuts (None = off).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeySettings {
    pub toggle: Option<Shortcut>,
    pub next_preset: Option<Shortcut>,
    pub prev_preset: Option<Shortcut>,
}

impl Default for HotkeySettings {
    fn default() -> Self {
        HotkeySettings {
            toggle: Some(Shortcut::new(true, true, false, "E")),
            next_preset: Some(Shortcut::new(true, true, false, "PageDown")),
            prev_preset: Some(Shortcut::new(true, true, false, "PageUp")),
        }
    }
}

/// Graphic sliders or freely placed filters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EqMode {
    #[default]
    Graphic,
    Parametric,
}

/// Filter shapes, as written in the settings file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Peak,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
    Notch,
}

impl Kind {
    pub const ALL: [Kind; 6] = [Kind::Peak, Kind::LowShelf, Kind::HighShelf, Kind::LowPass, Kind::HighPass, Kind::Notch];

    pub fn dsp(self) -> FilterKind {
        match self {
            Kind::Peak => FilterKind::Peak,
            Kind::LowShelf => FilterKind::LowShelf,
            Kind::HighShelf => FilterKind::HighShelf,
            Kind::LowPass => FilterKind::LowPass,
            Kind::HighPass => FilterKind::HighPass,
            Kind::Notch => FilterKind::Notch,
        }
    }

    pub fn from_dsp(k: FilterKind) -> Self {
        Kind::ALL.into_iter().find(|x| x.dsp() == k).unwrap_or(Kind::Peak)
    }

    pub fn name(self) -> &'static str {
        self.dsp().name()
    }

    pub fn uses_gain(self) -> bool {
        self.dsp().uses_gain()
    }
}

/// One parametric filter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ParamFilter {
    pub kind: Kind,
    pub freq: f32,
    pub gain: f32,
    pub q: f32,
    pub enabled: bool,
    /// Identity for the UI (selection, animation); not saved.
    #[serde(skip)]
    pub id: u32,
}

impl Default for ParamFilter {
    fn default() -> Self {
        ParamFilter { kind: Kind::Peak, freq: 1000.0, gain: 0.0, q: 1.0, enabled: true, id: 0 }
    }
}

impl ParamFilter {
    pub fn to_dsp(&self) -> FilterParams {
        FilterParams { kind: self.kind.dsp(), freq_hz: self.freq, gain_db: self.gain, q: self.q, enabled: self.enabled }.sanitized()
    }

    pub fn from_dsp(f: &FilterParams, id: u32) -> Self {
        ParamFilter { kind: Kind::from_dsp(f.kind), freq: f.freq_hz, gain: f.gain_db, q: f.q, enabled: f.enabled, id }
    }
}

/// The EQ as the user set it up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqConfig {
    pub mode: EqMode,
    /// Graphic mode: 10 or 31.
    pub bands: u8,
    pub gains10: Vec<f32>,
    pub gains31: Vec<f32>,
    /// Parametric mode's filters (at most `MAX_FILTERS`).
    pub filters: Vec<ParamFilter>,
    pub preamp_db: f32,
    /// Keep the preamp at exactly the level that prevents clipping.
    pub auto_preamp: bool,
    pub bypass: bool,
    /// Clipping protection in the engine.
    pub limiter: bool,
    /// The preset this EQ came from (None = custom).
    pub preset: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: motion_theme::DEFAULT_THEME.to_string(),
            animations: Animations::Auto,
            glass: true,
            follow_suite: true,
            eq: EqConfig::default(),
            close_to_tray: true,
            tray_hint_shown: false,
            per_device: true,
            current_device: None,
            devices: Default::default(),
            hotkeys: HotkeySettings::default(),
            param_sliders: false,
        }
    }
}

impl Default for EqConfig {
    fn default() -> Self {
        Self {
            mode: EqMode::Graphic,
            bands: 10,
            gains10: vec![0.0; 10],
            gains31: vec![0.0; 31],
            filters: Vec::new(),
            preamp_db: 0.0,
            auto_preamp: true,
            bypass: false,
            limiter: true,
            preset: None,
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

    /// True when two EQs sound the same (ignores on/off, protection, the
    /// preset name and UI identities).
    pub fn same_sound(&self, other: &EqConfig) -> bool {
        let filters_eq = self.filters.len() == other.filters.len()
            && self.filters.iter().zip(&other.filters).all(|(a, b)| {
                a.kind == b.kind && a.freq == b.freq && a.gain == b.gain && a.q == b.q && a.enabled == b.enabled
            });
        self.mode == other.mode
            && self.auto_preamp == other.auto_preamp
            && (self.auto_preamp || self.preamp_db == other.preamp_db)
            && match self.mode {
                EqMode::Graphic => self.bands == other.bands && self.gains() == other.gains(),
                EqMode::Parametric => filters_eq,
            }
    }

    /// Fixes lengths and ranges after loading a hand-edited file.
    pub fn tidy(&mut self) {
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
        self.filters.truncate(MAX_FILTERS);
        for f in self.filters.iter_mut() {
            let clean = f.to_dsp();
            f.freq = clean.freq_hz;
            f.gain = clean.gain_db;
            f.q = clean.q;
        }
        self.renumber();
    }

    /// Gives every filter a fresh UI identity.
    pub fn renumber(&mut self) {
        for f in self.filters.iter_mut() {
            f.id = next_id();
        }
    }

    /// The filters (no preamp) for the current mode.
    pub fn filters_only(&self) -> EqSettings {
        match self.mode {
            EqMode::Graphic => self.layout().settings(self.gains(), 0.0),
            EqMode::Parametric => {
                let list: Vec<FilterParams> = self.filters.iter().map(|f| f.to_dsp()).collect();
                EqSettings::with_filters(0.0, &list)
            }
        }
    }

    /// The preamp that exactly prevents clipping for the current mode.
    pub fn suggested_preamp(&self) -> f32 {
        self.filters_only().suggested_preamp_db()
    }

    /// The preamp the engine should use (automatic or the user's).
    pub fn effective_preamp(&self) -> f32 {
        if self.auto_preamp {
            self.suggested_preamp()
        } else {
            self.preamp_db
        }
    }

    /// What the engine runs.
    pub fn to_engine(&self) -> EqSettings {
        let mut s = self.filters_only();
        s.preamp_db = self.effective_preamp();
        s.bypass = self.bypass;
        s.limiter = self.limiter;
        s
    }
}

impl Settings {
    /// `%APPDATA%\Motion\MotionEQ`. Automated checks point
    /// `MOTIONEQ_SETTINGS_DIR` at a scratch folder so they never touch the
    /// user's real settings or presets.
    pub fn dir() -> PathBuf {
        if let Some(d) = std::env::var_os("MOTIONEQ_SETTINGS_DIR") {
            return PathBuf::from(d);
        }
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
        for d in s.devices.values_mut() {
            d.eq.tidy();
        }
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

    #[test]
    fn parametric_mode_round_trips_through_the_file() {
        let mut s = Settings::default();
        s.eq.mode = EqMode::Parametric;
        s.eq.filters = vec![
            ParamFilter { kind: Kind::LowShelf, freq: 105.0, gain: 5.6, q: 0.7, ..Default::default() },
            ParamFilter { kind: Kind::Notch, freq: 60.0, gain: 0.0, q: 8.0, enabled: false, ..Default::default() },
        ];
        let text = toml::to_string_pretty(&s).unwrap();
        assert!(text.contains("low_shelf") && text.contains("parametric"), "{text}");
        let mut back: Settings = toml::from_str(&text).unwrap();
        back.eq.tidy();
        assert_eq!(back.eq.mode, EqMode::Parametric);
        assert_eq!(back.eq.filters.len(), 2);
        assert_eq!(back.eq.filters[1].kind, Kind::Notch);
        assert!(!back.eq.filters[1].enabled);
        assert_ne!(back.eq.filters[0].id, back.eq.filters[1].id);
        let engine = back.eq.to_engine();
        assert_eq!(engine.filter_count, 2);
        assert!(engine.preamp_db <= -5.5, "auto preamp covers the shelf");
    }
}
