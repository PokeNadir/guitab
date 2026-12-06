//! Build settings (all changeable after the analysis). Wire values are those stored
//! in existing `meta.json` files.

use serde::Serialize;
use serde_json::Value;

use crate::arrange::{ADVANCED, BEGINNER, MEDIUM};
use crate::fingering::TUNINGS;

pub const AUTO: &str = "auto";
pub const FINGERSTYLE: &str = "fingerstyle";
pub const FAITHFUL: &str = "fidele";

/// Metre -> (beats per bar, ternary).
pub const METERS: [(&str, (i32, bool)); 6] = [
    ("2/4", (2, false)),
    ("3/4", (3, false)),
    ("4/4", (4, false)),
    ("6/8", (2, true)),
    ("9/8", (3, true)),
    ("12/8", (4, true)),
];

/// Instrument families the track model can report.
pub const TRACK_NAMES: [&str; 15] = [
    "Singing Voice",
    "Singing Voice (chorus)",
    "Guitar (clean)",
    "Guitar (distortion)",
    "Bass",
    "Acoustic Piano",
    "Electric Piano",
    "Organ",
    "Strings",
    "Brass",
    "Reed",
    "Pipe",
    "Synth Lead",
    "Synth Pad",
    "Chromatic Percussion",
];

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Options {
    /// auto | fingerstyle | fidele
    pub mode: String,
    /// debutant | intermediaire | avance
    pub level: String,
    /// A tuning id, or auto (best fit for the piece).
    pub tuning: String,
    /// auto | 0..9
    pub capo: String,
    /// auto | 2/4 | 3/4 | 4/4 | 6/8 | 9/8 | 12/8
    pub meter: String,
    /// auto | double | moitie
    pub tempo: String,
    /// auto | croche | double
    pub grid: String,
    /// auto | -1 | 0 | 1 (melody)
    pub octave: String,
    /// Exact mode: remove vocals, bass and drums.
    pub separate: bool,
    /// auto | guitare | piano | ensemble: where notes come from.
    pub source: String,
    /// Instruments to keep, separated by `|`; empty = all.
    pub tracks: String,
    /// Solo guitar: write percussive hits and muted notes (X).
    pub percussion: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            mode: AUTO.into(),
            level: MEDIUM.into(),
            tuning: "standard".into(),
            capo: "0".into(),
            meter: AUTO.into(),
            tempo: AUTO.into(),
            grid: AUTO.into(),
            octave: AUTO.into(),
            separate: true,
            source: AUTO.into(),
            tracks: String::new(),
            percussion: true,
        }
    }
}

/// Text of a loosely typed value, as the reference implementation's `str()` gave it.
fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Null => "None".into(),
        other => other.to_string(),
    }
}

fn flag(value: Option<&Value>, default: bool) -> bool {
    match value {
        None => default,
        Some(Value::Bool(b)) => *b,
        Some(other) => matches!(text(other).to_lowercase().as_str(), "1" | "true" | "on" | "oui"),
    }
}

impl Options {
    /// Validates settings coming from outside; any unknown value falls back to the default.
    pub fn from_value(data: &Value) -> Options {
        let mut d = Options::default();
        let get = |key: &str| data.get(key);
        let pick = |key: &str, current: &mut String, allowed: &dyn Fn(&str) -> bool| {
            if let Some(v) = get(key) {
                let value = text(v).trim().to_lowercase();
                if allowed(&value) {
                    *current = value;
                }
            }
        };
        pick("mode", &mut d.mode, &|v| [AUTO, FINGERSTYLE, FAITHFUL].contains(&v));
        pick("level", &mut d.level, &|v| [BEGINNER, MEDIUM, ADVANCED].contains(&v));
        pick("tuning", &mut d.tuning, &|v| {
            v == AUTO || TUNINGS.iter().any(|t| t.0 == v)
        });
        pick("capo", &mut d.capo, &|v| {
            v == AUTO || (v.len() == 1 && v.as_bytes()[0].is_ascii_digit())
        });
        pick("meter", &mut d.meter, &|v| v == AUTO || METERS.iter().any(|m| m.0 == v));
        pick("tempo", &mut d.tempo, &|v| [AUTO, "double", "moitie"].contains(&v));
        pick("grid", &mut d.grid, &|v| [AUTO, "croche", "double"].contains(&v));
        pick("octave", &mut d.octave, &|v| [AUTO, "-1", "0", "1"].contains(&v));
        pick("source", &mut d.source, &|v| {
            [AUTO, "guitare", "piano", "ensemble"].contains(&v)
        });
        let tracks = get("tracks").map(text).unwrap_or_default();
        d.tracks = tracks
            .split('|')
            .map(str::trim)
            .filter(|t| TRACK_NAMES.contains(t))
            .collect::<Vec<_>>()
            .join("|");
        d.percussion = flag(get("percussion"), d.percussion);
        d.separate = flag(get("separate"), d.separate);
        d
    }

    /// From form fields (every value is text).
    pub fn from_pairs<'a>(pairs: impl Iterator<Item = (&'a String, &'a String)>) -> Options {
        let map = pairs.map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
        Options::from_value(&Value::Object(map))
    }

    pub fn meter(&self) -> Option<(i32, bool)> {
        METERS.iter().find(|m| m.0 == self.meter).map(|m| m.1)
    }
}
