//! Model of `analysis.json`, the result of the (Python) audio analysis.

use std::collections::HashMap;
use std::fmt;
use std::marker::PhantomData;
use std::path::Path;

use serde::de::{Deserializer, MapAccess, Visitor};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::codes::{Message, WARN_LEGACY};
use crate::note::Note;

pub const FILE: &str = "analysis.json";
const VERSIONS: [i64; 3] = [2, 3, 4];

/// A JSON object kept in document order.
#[derive(Clone, Debug)]
pub struct Ordered<V>(pub Vec<(String, V)>);

impl<V> Default for Ordered<V> {
    fn default() -> Self {
        Ordered(Vec::new())
    }
}

impl<V> Ordered<V> {
    pub fn get(&self, key: &str) -> Option<&V> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
}

impl<'de, V: Deserialize<'de>> Deserialize<'de> for Ordered<V> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Entries<V>(PhantomData<V>);
        impl<'de, V: Deserialize<'de>> Visitor<'de> for Entries<V> {
            type Value = Ordered<V>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out: Vec<(String, V)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, V>()? {
                    match out.iter_mut().find(|(k, _)| *k == key) {
                        Some(entry) => entry.1 = value,
                        None => out.push((key, value)),
                    }
                }
                Ok(Ordered(out))
            }
        }
        d.deserialize_map(Entries(PhantomData))
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Beats {
    #[serde(default)]
    pub times: Vec<f64>,
    #[serde(default)]
    pub downbeats: Vec<i64>,
    #[serde(default)]
    pub per_bar: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum StoredWarning {
    Text(String),
    Coded(Message),
}

fn warnings<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Message>, D::Error> {
    let stored = <Option<Vec<StoredWarning>>>::deserialize(d)?.unwrap_or_default();
    Ok(stored
        .into_iter()
        .map(|w| match w {
            StoredWarning::Text(text) => Message::with(WARN_LEGACY, json!({ "text": text })),
            StoredWarning::Coded(message) => message,
        })
        .collect())
}

fn truthy<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Bool(b) => b,
        Value::Null => false,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    })
}

fn or_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(<Option<T>>::deserialize(d)?.unwrap_or_default())
}

#[derive(Clone, Debug, Deserialize)]
pub struct Analysis {
    #[serde(default)]
    pub version: i64,
    #[serde(default)]
    pub duration: f64,
    #[serde(default, deserialize_with = "or_default")]
    pub beats: Beats,
    #[serde(default, deserialize_with = "truthy")]
    pub separated: bool,
    /// Energy share of each separated stem.
    #[serde(default)]
    pub shares: Option<HashMap<String, f64>>,
    #[serde(default)]
    pub melody_confidence: Option<f64>,
    /// Note count per recognised instrument (plus "Drums").
    #[serde(default)]
    pub instruments: Option<Ordered<f64>>,
    #[serde(default, deserialize_with = "or_default")]
    pub tracks: Ordered<Option<Vec<Note>>>,
    /// True when the velocity of the tracks' notes is how much they stand out in the
    /// recording (older analyses give every note the same).
    #[serde(default, deserialize_with = "truthy")]
    pub salience: bool,
    #[serde(default, deserialize_with = "or_default")]
    pub percussion: Vec<Note>,
    /// Per solo-guitar note: attack, arrival, rise, wobble.
    #[serde(default, deserialize_with = "or_default")]
    pub guitar_features: Vec<Vec<f64>>,
    /// Keys: tout, accompagnement, melodie, basse, chant, guitare, piano.
    #[serde(default, deserialize_with = "or_default")]
    pub notes: HashMap<String, Option<Vec<Note>>>,
    #[serde(default, deserialize_with = "warnings")]
    pub warnings: Vec<Message>,
}

impl Analysis {
    /// Stored notes of a source; None when absent or empty.
    pub fn stored(&self, key: &str) -> Option<&[Note]> {
        match self.notes.get(key) {
            Some(Some(notes)) if !notes.is_empty() => Some(notes),
            _ => None,
        }
    }
}

/// Reads `job_dir/analysis.json`; None when missing, unreadable or of an unknown version.
pub fn load(job_dir: &Path) -> Option<Analysis> {
    load_file(&job_dir.join(FILE))
}

pub fn load_file(path: &Path) -> Option<Analysis> {
    let bytes = std::fs::read(path).ok()?;
    let analysis: Analysis = serde_json::from_slice(&bytes).ok()?;
    VERSIONS.contains(&analysis.version).then_some(analysis)
}
