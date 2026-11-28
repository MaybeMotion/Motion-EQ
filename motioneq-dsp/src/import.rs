//! Reads EQ settings in Equalizer APO's text format: what Peace imports, and
//! what AutoEQ (autoeq.app and the AutoEq project) publishes for headphones.
//!
//! Supported:
//! * `Preamp: -6.4 dB` (several lines add up)
//! * `Filter 1: ON PK Fc 105 Hz Gain 4.5 dB Q 0.70` and `Filter: ...`;
//!   types PK/PEQ (peak), LS/LSC/LS 6dB/LS 12dB (low shelf), HS/HSC/... (high
//!   shelf), LP/LPQ (low pass), HP/HPQ (high pass), NO (notch); `Q x` or
//!   `BW Oct x`; `OFF` filters come in switched off
//! * `GraphicEQ: 20 -1.2; 21 -1.1; ...` (AutoEQ's GraphicEQ.txt)
//!
//! Everything else (comments, devices, channels, delays, convolution, ...)
//! is skipped and listed in `notes`, so nothing disappears silently.

use crate::filter::{FilterKind, FilterParams, Q_BUTTERWORTH};
use crate::graphic::THIRTY_ONE_BAND_HZ;
use crate::MAX_FILTERS;

#[derive(Clone, Debug, PartialEq)]
pub enum ImportedEq {
    /// A list of filters for parametric mode.
    Parametric(Vec<FilterParams>),
    /// Frequency/gain points of a GraphicEQ line.
    Graphic(Vec<(f32, f32)>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Imported {
    pub eq: ImportedEq,
    /// Sum of the file's preamp lines, if it had any.
    pub preamp_db: Option<f32>,
    /// Lines that were skipped or adjusted, for the user.
    pub notes: Vec<String>,
}

/// Parses an EQ file. Fails only when nothing in it could be used.
pub fn parse(text: &str) -> Result<Imported, String> {
    let mut filters: Vec<FilterParams> = Vec::new();
    let mut graphic: Option<Vec<(f32, f32)>> = None;
    let mut preamp: Option<f32> = None;
    let mut notes = Vec::new();
    let mut skipped_kinds: Vec<String> = Vec::new();

    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, rest)) = line.split_once(':') else {
            notes.push(format!("line {}: not understood (\"{}\")", n + 1, short(line)));
            continue;
        };
        let key_lower = key.trim().to_ascii_lowercase();
        let rest = rest.trim();
        if key_lower == "preamp" {
            match number_before(rest, "db").or_else(|| first_number(rest)) {
                Some(v) => *preamp.get_or_insert(0.0) += v,
                None => notes.push(format!("line {}: preamp value not understood", n + 1)),
            }
        } else if key_lower == "filter" || key_lower.starts_with("filter ") {
            match parse_filter(rest) {
                Ok(f) => filters.push(f),
                Err(e) => notes.push(format!("line {}: {e}", n + 1)),
            }
        } else if key_lower == "graphiceq" {
            let points = parse_graphic(rest);
            if points.len() < 2 {
                notes.push(format!("line {}: GraphicEQ has too few points", n + 1));
            } else {
                graphic = Some(points);
            }
        } else {
            let k = key.trim().to_string();
            if !skipped_kinds.contains(&k) {
                skipped_kinds.push(k);
            }
        }
    }

    if !skipped_kinds.is_empty() {
        notes.push(format!("skipped what MotionEQ doesn't do: {}", skipped_kinds.join(", ")));
    }

    let eq = if !filters.is_empty() {
        if graphic.is_some() {
            notes.push("the file also had a GraphicEQ line; the filters were used".into());
        }
        if filters.len() > MAX_FILTERS {
            notes.push(format!("kept the first {MAX_FILTERS} of {} filters", filters.len()));
            filters.truncate(MAX_FILTERS);
        }
        ImportedEq::Parametric(filters)
    } else if let Some(points) = graphic {
        ImportedEq::Graphic(points)
    } else if preamp.is_some() {
        ImportedEq::Parametric(Vec::new())
    } else {
        return Err("no EQ settings found (expected lines like \"Filter 1: ON PK Fc 100 Hz Gain 3 dB Q 1.0\")".into());
    };
    Ok(Imported { eq, preamp_db: preamp, notes })
}

fn parse_filter(rest: &str) -> Result<FilterParams, String> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let mut i = 0;
    let mut enabled = true;
    if let Some(w) = words.first() {
        match w.to_ascii_uppercase().as_str() {
            "ON" => i = 1,
            "OFF" => {
                enabled = false;
                i = 1;
            }
            _ => {}
        }
    }
    let Some(kind_word) = words.get(i) else { return Err("filter type missing".into()) };
    let kind_upper = kind_word.to_ascii_uppercase();
    let kind = match kind_upper.as_str() {
        "PK" | "PEQ" | "MODAL" => FilterKind::Peak,
        "LS" | "LSC" => FilterKind::LowShelf,
        "HS" | "HSC" => FilterKind::HighShelf,
        "LP" | "LPQ" => FilterKind::LowPass,
        "HP" | "HPQ" => FilterKind::HighPass,
        "NO" => FilterKind::Notch,
        "AP" => return Err("all-pass filters aren't supported (skipped)".into()),
        "BP" => return Err("band-pass filters aren't supported (skipped)".into()),
        other => return Err(format!("filter type \"{other}\" isn't supported (skipped)")),
    };
    let text = words[i + 1..].join(" ").to_ascii_lowercase();
    let freq = value_after(&text, "fc").ok_or("filter frequency (Fc) missing")?;
    let gain = value_after(&text, "gain").unwrap_or(0.0);
    let q = if let Some(q) = value_after(&text, "q") {
        q
    } else if let Some(bw) = value_after(&text, "bw oct") {
        // Bandwidth in octaves to Q.
        let r = 2f32.powf(bw.max(0.01));
        r.sqrt() / (r - 1.0)
    } else {
        Q_BUTTERWORTH
    };
    if kind.uses_gain() && value_after(&text, "gain").is_none() {
        return Err("filter gain missing".into());
    }
    Ok(FilterParams { kind, freq_hz: freq, gain_db: if kind.uses_gain() { gain } else { 0.0 }, q, enabled }.sanitized())
}

/// The number following `key` (as whole words), e.g. "fc 105 hz" -> 105.
fn value_after(text: &str, key: &str) -> Option<f32> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let key_words: Vec<&str> = key.split_whitespace().collect();
    for start in 0..words.len() {
        if words[start..].starts_with(&key_words) {
            return words.get(start + key_words.len()).and_then(|w| parse_num(w));
        }
    }
    None
}

fn number_before(text: &str, unit: &str) -> Option<f32> {
    let lower = text.to_ascii_lowercase();
    let pos = lower.find(unit)?;
    first_number(&lower[..pos])
}

fn first_number(text: &str) -> Option<f32> {
    text.split_whitespace().find_map(parse_num)
}

fn parse_num(w: &str) -> Option<f32> {
    let w = w.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == ';' || c == ',');
    let v: f32 = w.parse().ok()?;
    v.is_finite().then_some(v)
}

fn parse_graphic(rest: &str) -> Vec<(f32, f32)> {
    let mut points: Vec<(f32, f32)> = rest
        .split(';')
        .filter_map(|pair| {
            let mut it = pair.split_whitespace().filter_map(parse_num);
            let f = it.next()?;
            let g = it.next()?;
            (f > 0.0).then_some((f, g))
        })
        .collect();
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    points
}

/// A GraphicEQ curve as 31-band graphic slider positions: the curve's value
/// at each band's centre (interpolated in log frequency), within ±`range`.
pub fn graphic_to_31(points: &[(f32, f32)], range: f32) -> Vec<f32> {
    let at = |f: f32| -> f32 {
        if points.is_empty() {
            return 0.0;
        }
        if f <= points[0].0 {
            return points[0].1;
        }
        for w in points.windows(2) {
            if f <= w[1].0 {
                let t = (f / w[0].0).ln() / (w[1].0 / w[0].0).ln();
                return w[0].1 + (w[1].1 - w[0].1) * t;
            }
        }
        points[points.len() - 1].1
    };
    THIRTY_ONE_BAND_HZ.iter().map(|f| at(*f).clamp(-range, range)).collect()
}

fn short(s: &str) -> String {
    let mut out: String = s.chars().take(40).collect();
    if s.chars().count() > 40 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of an AutoEQ ParametricEQ.txt (values made up).
    const AUTOEQ: &str = "\
Preamp: -6.2 dB
Filter 1: ON LSC Fc 105 Hz Gain 5.6 dB Q 0.70
Filter 2: ON PK Fc 154 Hz Gain -3.1 dB Q 0.47
Filter 3: ON PK Fc 2738 Hz Gain 4.3 dB Q 1.33
Filter 4: ON PK Fc 5431 Hz Gain -2.4 dB Q 3.36
Filter 5: ON HSC Fc 10000 Hz Gain -1.8 dB Q 0.70
Filter 6: OFF PK Fc 8000 Hz Gain 2.0 dB Q 2.00
";

    #[test]
    fn reads_autoeq_parametric() {
        let r = parse(AUTOEQ).unwrap();
        assert_eq!(r.preamp_db, Some(-6.2));
        let ImportedEq::Parametric(f) = r.eq else { panic!("expected filters") };
        assert_eq!(f.len(), 6);
        assert_eq!(f[0], FilterParams::low_shelf(105.0, 5.6, 0.70));
        assert_eq!(f[1], FilterParams::peak(154.0, -3.1, 0.47));
        assert_eq!(f[4].kind, FilterKind::HighShelf);
        assert!(!f[5].enabled, "OFF filters come in switched off");
        assert!(r.notes.is_empty(), "{:?}", r.notes);
    }

    #[test]
    fn reads_variants_and_reports_the_rest() {
        let text = "\
# a comment
Device: Speakers
Channel: L
preamp: -3 db
Preamp: -1.5 dB
Filter: ON HP Fc 30 Hz
Filter: ON LPQ Fc 18000 Hz Q 0.5
Filter: ON NO Fc 60 Hz Q 10
Filter: ON PK Fc 1000 Hz Gain 2 dB BW Oct 1.0
Filter: ON LS 6dB Fc 100 Hz Gain 3 dB
Filter: ON AP Fc 100 Hz Q 1
Delay: 5 ms
Convolution: room.wav
nonsense line
";
        let r = parse(text).unwrap();
        assert_eq!(r.preamp_db, Some(-4.5));
        let ImportedEq::Parametric(f) = &r.eq else { panic!() };
        assert_eq!(f.len(), 5);
        assert_eq!(f[0].kind, FilterKind::HighPass);
        assert!((f[0].q - Q_BUTTERWORTH).abs() < 1e-6);
        assert_eq!((f[1].kind, f[1].q), (FilterKind::LowPass, 0.5));
        assert_eq!(f[2].kind, FilterKind::Notch);
        assert!((f[3].q - 1.414).abs() < 0.01, "BW Oct 1 is Q √2, got {}", f[3].q);
        assert_eq!(f[4].kind, FilterKind::LowShelf);
        let notes = r.notes.join(" | ");
        assert!(notes.contains("all-pass"), "{notes}");
        assert!(notes.contains("not understood"), "{notes}");
        assert!(notes.contains("Device") && notes.contains("Delay") && notes.contains("Convolution"), "{notes}");
    }

    #[test]
    fn reads_graphiceq_and_maps_to_31_bands() {
        let text = "GraphicEQ: 20 6.0; 1000 0.0; 20000 -6.0";
        let r = parse(text).unwrap();
        let ImportedEq::Graphic(points) = &r.eq else { panic!() };
        assert_eq!(points.len(), 3);
        let bands = graphic_to_31(points, 12.0);
        assert_eq!(bands.len(), 31);
        assert!((bands[0] - 6.0).abs() < 0.01);
        assert!(bands[17].abs() < 0.01, "1 kHz band, got {}", bands[17]);
        assert!((bands[30] + 6.0).abs() < 0.01);
        // Half-way in log frequency between 20 Hz and 1 kHz is ~141 Hz.
        let at_125 = bands[8];
        assert!(at_125 > 2.5 && at_125 < 3.5, "{at_125}");
    }

    #[test]
    fn rejects_files_with_nothing_usable() {
        assert!(parse("").is_err());
        assert!(parse("hello world\nDevice: x").is_err());
        // Bad numbers are reported, not fatal, when something else is usable.
        let r = parse("Filter 1: ON PK Fc abc Hz Gain 1 dB Q 1\nFilter 2: ON PK Fc 100 Hz Gain 1 dB Q 1").unwrap();
        let ImportedEq::Parametric(f) = r.eq else { panic!() };
        assert_eq!(f.len(), 1);
        assert_eq!(r.notes.len(), 1);
    }

    #[test]
    fn caps_at_the_filter_limit_and_clamps_values() {
        let mut text = String::new();
        for i in 0..40 {
            text.push_str(&format!("Filter {i}: ON PK Fc {} Hz Gain 99 dB Q 0.001\n", 100 + i));
        }
        let r = parse(&text).unwrap();
        let ImportedEq::Parametric(f) = r.eq else { panic!() };
        assert_eq!(f.len(), MAX_FILTERS);
        assert!(f.iter().all(|x| x.gain_db <= 30.0 && x.q >= 0.1));
        assert!(r.notes.iter().any(|n| n.contains("first 32")));
    }
}
