//! Named presets: five built in (Flat, Bass Boost, Vocal, Treble, Loudness)
//! plus the user's own, each a small JSON file in
//! `%APPDATA%\Motion\MotionEQ\presets\`. The same JSON is what Export writes
//! and Import reads, so presets can be shared.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::settings::{next_id, EqConfig, EqMode, ParamFilter, Settings};

/// The file format's version (`"motioneq_preset": 1`).
const FORMAT: u32 = 1;

/// The sound of a preset: everything about the EQ except on/off and
/// clipping protection, which stay global.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PresetEq {
    pub mode: EqMode,
    pub bands: u8,
    pub gains10: Vec<f32>,
    pub gains31: Vec<f32>,
    pub filters: Vec<ParamFilter>,
    pub preamp_db: f32,
    pub auto_preamp: bool,
}

impl Default for PresetEq {
    fn default() -> Self {
        PresetEq::from_config(&EqConfig::default())
    }
}

impl PresetEq {
    pub fn from_config(c: &EqConfig) -> Self {
        PresetEq {
            mode: c.mode,
            bands: c.bands,
            gains10: c.gains10.clone(),
            gains31: c.gains31.clone(),
            filters: c.filters.clone(),
            preamp_db: c.preamp_db,
            auto_preamp: c.auto_preamp,
        }
    }

    /// Puts this sound into `c`, keeping its on/off and protection.
    pub fn apply_to(&self, c: &mut EqConfig, name: &str) {
        c.mode = self.mode;
        c.bands = self.bands;
        c.gains10 = self.gains10.clone();
        c.gains31 = self.gains31.clone();
        c.filters = self.filters.clone();
        c.preamp_db = self.preamp_db;
        c.auto_preamp = self.auto_preamp;
        c.preset = Some(name.to_string());
        c.tidy();
        c.renumber();
    }

    /// The sound as a full EqConfig (for comparing with the current EQ).
    pub fn as_config(&self) -> EqConfig {
        let mut c = EqConfig::default();
        self.apply_to(&mut c, "");
        c
    }
}

#[derive(Serialize, Deserialize)]
struct PresetFile {
    motioneq_preset: u32,
    name: String,
    eq: PresetEq,
}

#[derive(Clone, Debug)]
pub struct Preset {
    pub name: String,
    pub eq: PresetEq,
    pub builtin: bool,
    path: Option<PathBuf>,
}

/// Built-ins first (in a fixed order), then the user's presets by name.
pub struct Library {
    pub presets: Vec<Preset>,
}

pub fn dir() -> PathBuf {
    Settings::dir().join("presets")
}

impl Library {
    pub fn load() -> Self {
        let mut presets = builtins();
        let mut own = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dir()) {
            for e in entries.flatten() {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) != Some("json") {
                    continue;
                }
                if let Ok(mut preset) = std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
                    if presets.iter().any(|b: &Preset| b.name.eq_ignore_ascii_case(&preset.name)) {
                        continue; // never shadow a built-in
                    }
                    preset.path = Some(p);
                    own.push(preset);
                }
            }
        }
        own.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        presets.extend(own);
        Library { presets }
    }

    pub fn get(&self, name: &str) -> Option<&Preset> {
        self.presets.iter().find(|p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn names(&self) -> Vec<String> {
        self.presets.iter().map(|p| p.name.clone()).collect()
    }

    /// The preset after/before `current` (wrapping), for hotkeys and the tray.
    pub fn neighbour(&self, current: Option<&str>, step: i32) -> Option<&Preset> {
        let n = self.presets.len() as i32;
        if n == 0 {
            return None;
        }
        let i = current.and_then(|c| self.presets.iter().position(|p| p.name.eq_ignore_ascii_case(c)));
        let next = match i {
            Some(i) => (i as i32 + step).rem_euclid(n),
            None => {
                if step >= 0 {
                    0
                } else {
                    n - 1
                }
            }
        };
        self.presets.get(next as usize)
    }

    /// A name not used yet: "Name", "Name 2", "Name 3"...
    pub fn unique_name(&self, base: &str) -> String {
        let base = clean_name(base);
        let base = if base.is_empty() { "My preset".to_string() } else { base };
        if self.get(&base).is_none() {
            return base;
        }
        (2..).map(|n| format!("{base} {n}")).find(|c| self.get(c).is_none()).unwrap_or(base)
    }

    /// Saves (creates or overwrites) a user preset.
    pub fn save(&mut self, name: &str, eq: &EqConfig) -> Result<String, String> {
        let name = clean_name(name);
        if name.is_empty() {
            return Err("A preset needs a name.".into());
        }
        if self.get(&name).is_some_and(|p| p.builtin) {
            return Err(format!("\"{name}\" is a built-in preset; pick another name."));
        }
        let preset = Preset { name: name.clone(), eq: PresetEq::from_config(eq), builtin: false, path: None };
        let path = write(&preset, None)?;
        self.presets.retain(|p| !p.name.eq_ignore_ascii_case(&name));
        self.presets.push(Preset { path: Some(path), ..preset });
        self.resort();
        Ok(name)
    }

    pub fn rename(&mut self, old: &str, new: &str) -> Result<String, String> {
        let new = clean_name(new);
        if new.is_empty() {
            return Err("A preset needs a name.".into());
        }
        let Some(i) = self.presets.iter().position(|p| p.name.eq_ignore_ascii_case(old)) else {
            return Err(format!("There's no preset called \"{old}\"."));
        };
        if self.presets[i].builtin {
            return Err("Built-in presets can't be renamed; duplicate it first.".into());
        }
        if !new.eq_ignore_ascii_case(old) && self.get(&new).is_some() {
            return Err(format!("There's already a preset called \"{new}\"."));
        }
        let mut p = self.presets.remove(i);
        let old_path = p.path.take();
        p.name = new.clone();
        let path = write(&p, None)?;
        if let Some(op) = old_path.filter(|op| *op != path) {
            let _ = std::fs::remove_file(op);
        }
        p.path = Some(path);
        self.presets.push(p);
        self.resort();
        Ok(new)
    }

    /// Copies a preset under a new name; returns the name.
    pub fn duplicate(&mut self, name: &str) -> Result<String, String> {
        let src = self.get(name).ok_or_else(|| format!("There's no preset called \"{name}\"."))?.clone();
        let new = self.unique_name(&format!("{} copy", src.name));
        self.save(&new, &src.eq.as_config())
    }

    pub fn delete(&mut self, name: &str) -> Result<(), String> {
        let Some(i) = self.presets.iter().position(|p| p.name.eq_ignore_ascii_case(name)) else {
            return Ok(());
        };
        if self.presets[i].builtin {
            return Err("Built-in presets can't be deleted.".into());
        }
        if let Some(path) = &self.presets[i].path {
            std::fs::remove_file(path).map_err(|e| format!("Couldn't delete the preset file: {e}"))?;
        }
        self.presets.remove(i);
        Ok(())
    }

    /// Writes a preset to any file (Export).
    pub fn export(&self, name: &str, to: &Path) -> Result<(), String> {
        let p = self.get(name).ok_or_else(|| format!("There's no preset called \"{name}\"."))?;
        write(p, Some(to)).map(|_| ())
    }

    /// Adds a preset from exported JSON (renamed if the name is taken).
    pub fn import_json(&mut self, text: &str) -> Result<String, String> {
        let p = parse(text)?;
        let name = self.unique_name(&p.name);
        self.save(&name, &p.eq.as_config())
    }

    fn resort(&mut self) {
        let (mut b, mut own): (Vec<Preset>, Vec<Preset>) = self.presets.drain(..).partition(|p| p.builtin);
        own.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        b.extend(own);
        self.presets = b;
    }
}

/// True if `text` looks like a MotionEQ preset (rather than an EQ text file).
pub fn looks_like_preset(text: &str) -> bool {
    let t = text.trim_start_matches('\u{feff}').trim_start();
    t.starts_with('{') && t.contains("motioneq_preset")
}

fn parse(text: &str) -> Result<Preset, String> {
    let file: PresetFile =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("not a MotionEQ preset ({e})"))?;
    if file.motioneq_preset > FORMAT {
        return Err("this preset was made by a newer MotionEQ".into());
    }
    let mut eq = file.eq;
    let mut c = EqConfig::default();
    eq.apply_to(&mut c, &file.name);
    eq = PresetEq::from_config(&c); // tidied
    Ok(Preset { name: clean_name(&file.name), eq, builtin: false, path: None })
}

fn write(p: &Preset, to: Option<&Path>) -> Result<PathBuf, String> {
    let path = match to {
        Some(t) => t.to_path_buf(),
        None => {
            std::fs::create_dir_all(dir()).map_err(|e| format!("Couldn't create the presets folder: {e}"))?;
            dir().join(format!("{}.json", file_stem(&p.name)))
        }
    };
    let file = PresetFile { motioneq_preset: FORMAT, name: p.name.clone(), eq: p.eq.clone() };
    let text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("Couldn't save the preset: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("Couldn't save the preset: {e}"))?;
    Ok(path)
}

fn clean_name(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(60).collect()
}

/// A safe file name for a preset name.
fn file_stem(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c })
        .collect();
    let s = s.trim_end_matches(['.', ' ']).to_string();
    if s.is_empty() {
        "preset".into()
    } else {
        s
    }
}

fn builtins() -> Vec<Preset> {
    motioneq_dsp::presets::BUILTIN_NAMES
        .iter()
        .map(|name| {
            let eq = if *name == "Flat" {
                // Flat: the graphic EQ with every slider at 0.
                PresetEq { mode: EqMode::Graphic, ..PresetEq::default() }
            } else {
                let s = motioneq_dsp::presets::builtin(name).unwrap_or_default();
                PresetEq {
                    mode: EqMode::Parametric,
                    filters: s.active_filters().iter().map(|f| ParamFilter::from_dsp(f, next_id())).collect(),
                    auto_preamp: true,
                    ..PresetEq::default()
                }
            };
            Preset { name: name.to_string(), eq, builtin: true, path: None }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_and_neighbours() {
        let lib = Library { presets: builtins() };
        assert_eq!(lib.names(), vec!["Flat", "Bass Boost", "Vocal", "Treble", "Loudness"]);
        assert_eq!(lib.get("bass boost").unwrap().eq.mode, EqMode::Parametric);
        assert_eq!(lib.get("Flat").unwrap().eq.mode, EqMode::Graphic);
        assert_eq!(lib.neighbour(Some("Flat"), 1).unwrap().name, "Bass Boost");
        assert_eq!(lib.neighbour(Some("Flat"), -1).unwrap().name, "Loudness");
        assert_eq!(lib.neighbour(None, 1).unwrap().name, "Flat");
        assert_eq!(lib.unique_name("Flat"), "Flat 2");
        assert_eq!(lib.unique_name("  "), "My preset");
    }

    #[test]
    fn json_round_trip_and_detection() {
        let mut eq = EqConfig::default();
        eq.mode = EqMode::Parametric;
        eq.filters = vec![ParamFilter { freq: 3000.0, gain: 4.0, q: 1.4, ..Default::default() }];
        let p = Preset { name: "Mine".into(), eq: PresetEq::from_config(&eq), builtin: false, path: None };
        let text = serde_json::to_string_pretty(&PresetFile { motioneq_preset: 1, name: p.name.clone(), eq: p.eq.clone() }).unwrap();
        assert!(looks_like_preset(&text));
        assert!(!looks_like_preset("Preamp: -3 dB"));
        let back = parse(&text).unwrap();
        assert_eq!(back.name, "Mine");
        assert!(back.eq.as_config().same_sound(&eq));
        assert!(parse("{\"motioneq_preset\": 99, \"name\": \"x\", \"eq\": {}}").is_err());
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_stem("HD 650: AutoEQ / v2?"), "HD 650_ AutoEQ _ v2_");
        assert_eq!(file_stem("..."), "preset");
        assert_eq!(clean_name("  Tab\tname  "), "Tabname");
    }
}
