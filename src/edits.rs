//! Manual edits of the tablature.
//!
//! The notes of the built tablature are stored in `notes.json` with two stacks (undo /
//! redo). An edit applies to a whole *beat slot*: for each of the six strings, the
//! wanted fret (or nothing). That covers changing a fret, moving a note to another
//! string, adding one and removing one.
//!
//! Rebuilding the tablature with other settings starts again from the analysis: edits
//! are then lost.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::codes::{Message, EDIT_EMPTY, EDIT_FRET_RANGE, EDIT_SLOT_RANGE, EDIT_STRING_COUNT};
use crate::fingering::{Grid, Guitar, Role, TabNote};

pub const FILE: &str = "notes.json";
const MAX_UNDO: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MelodyFrom {
    #[serde(rename = "vocals", alias = "chant")]
    Vocals,
    #[serde(rename = "instruments", alias = "mélodie des instruments")]
    Instruments,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BassFrom {
    #[serde(rename = "track", alias = "basse du morceau")]
    Track,
    #[serde(rename = "harmony", alias = "notes graves de l'accompagnement")]
    Harmony,
}

/// How the tablature was made, as stored in `notes.json` (keys of the original format).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Voices {
    #[serde(default, rename = "melodie", skip_serializing_if = "Option::is_none")]
    pub melody_from: Option<MelodyFrom>,
    #[serde(default, rename = "basse", skip_serializing_if = "Option::is_none")]
    pub bass_from: Option<BassFrom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub octave: Option<i64>,
    #[serde(default, rename = "notes_melodie", skip_serializing_if = "Option::is_none")]
    pub melody_notes: Option<u64>,
    #[serde(default, rename = "notes_basse", skip_serializing_if = "Option::is_none")]
    pub bass_notes: Option<u64>,
    #[serde(default, rename = "allegees", skip_serializing_if = "Option::is_none")]
    pub dropped: Option<i64>,
    #[serde(default, rename = "liaisons", skip_serializing_if = "Option::is_none")]
    pub slurs: Option<u64>,
    #[serde(default, rename = "glisses", skip_serializing_if = "Option::is_none")]
    pub slides: Option<u64>,
    #[serde(default, rename = "frappes", skip_serializing_if = "Option::is_none")]
    pub dead_notes: Option<u64>,
    #[serde(default, rename = "principale", skip_serializing_if = "Option::is_none")]
    pub lead_notes: Option<u64>,
    #[serde(default, rename = "accords_roules", skip_serializing_if = "Option::is_none")]
    pub rolled_chords: Option<u64>,
    #[serde(default, rename = "harmoniques", skip_serializing_if = "Option::is_none")]
    pub harmonics: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EditState {
    pub notes: Vec<TabNote>,
    #[serde(default)]
    pub undo: Vec<Vec<TabNote>>,
    #[serde(default)]
    pub redo: Vec<Vec<TabNote>>,
    #[serde(default)]
    pub edits: i64,
    #[serde(default)]
    pub voices: Option<Voices>,
    #[serde(default)]
    pub tuning: Option<String>,
}

/// A change to the edited notes.
#[derive(Clone, Debug)]
pub enum Change {
    /// Replace the notes of `slot` by `frets` (string 6 to string 1; None = silent
    /// string). `upper`: voice of a note added on an empty slot.
    Set {
        slot: i32,
        frets: Vec<Option<i32>>,
        upper: bool,
    },
    Undo,
    Redo,
}

impl EditState {
    /// State of a freshly built tablature (no edit).
    pub fn fresh(notes: Vec<TabNote>, voices: Voices, tuning: &str) -> Self {
        EditState {
            notes,
            undo: Vec::new(),
            redo: Vec::new(),
            edits: 0,
            voices: Some(voices),
            tuning: Some(tuning.to_string()),
        }
    }

    pub fn load(job_dir: &Path) -> Option<EditState> {
        serde_json::from_slice(&std::fs::read(job_dir.join(FILE)).ok()?).ok()
    }

    pub fn save(&self, job_dir: &Path) -> std::io::Result<()> {
        std::fs::write(job_dir.join(FILE), serde_json::to_vec(self)?)
    }

    /// Frets played on a slot, from string 6 (low) to string 1 (high).
    pub fn beat(&self, slot: i32) -> [Option<i32>; 6] {
        let mut frets = [None; 6];
        for n in &self.notes {
            if n.slot == slot && (1..=6).contains(&n.string) && !n.dead {
                frets[(6 - n.string) as usize] = Some(n.fret);
            }
        }
        frets
    }

    pub fn apply(self, change: &Change, guitar: &Guitar, grid: &Grid) -> Result<EditState, Message> {
        match change {
            Change::Set { slot, frets, upper } => self.set_beat(*slot, frets, guitar, grid, *upper),
            Change::Undo => Ok(self.undo()),
            Change::Redo => Ok(self.redo()),
        }
    }

    /// The previous state is pushed on the undo stack.
    fn set_beat(
        mut self,
        slot: i32,
        frets: &[Option<i32>],
        guitar: &Guitar,
        grid: &Grid,
        upper_voice: bool,
    ) -> Result<EditState, Message> {
        if frets.len() != 6 {
            return Err(Message::new(EDIT_STRING_COUNT));
        }
        if frets.iter().flatten().any(|f| !(0 <= *f && *f <= guitar.frets())) {
            return Err(Message::with(EDIT_FRET_RANGE, json!({ "max_fret": guitar.frets() })));
        }
        if slot < 0 {
            return Err(Message::new(EDIT_SLOT_RANGE));
        }
        let current = &self.notes;
        // hits (X) of the same slot are kept, unless a note is written on their string
        let mut here: Vec<TabNote> = Vec::new();
        for n in current.iter().filter(|n| n.slot == slot && !n.dead) {
            match here.iter_mut().find(|m| m.string == n.string) {
                Some(m) => *m = *n,
                None => here.push(*n),
            }
        }
        let taken = |string: i32| (1..=6).contains(&string) && frets[(6 - string) as usize].is_some();
        let mut result: Vec<TabNote> = current
            .iter()
            .filter(|n| n.slot != slot || (n.dead && !taken(n.string)))
            .copied()
            .collect();
        let two_voices = current
            .iter()
            .any(|n| matches!(n.role, Role::Melody | Role::Bass | Role::Chord));

        // duration of an added note: that of its neighbours on the slot, else up to the next onset
        let following = result
            .iter()
            .filter(|n| n.slot > slot)
            .map(|n| n.slot)
            .min()
            .unwrap_or(slot + grid.per_beat);
        let default_duration = (following - slot).min(grid.per_beat).max(1);

        let open = guitar.open();
        let mut changed = false;
        for (index, fret) in frets.iter().enumerate() {
            let string = 6 - index as i32;
            let old = here.iter().find(|n| n.string == string).copied();
            let Some(fret) = *fret else {
                changed |= old.is_some();
                continue;
            };
            let pitch = open[index] + fret;
            if let Some(mut old) = old {
                if old.fret != fret {
                    changed = true;
                    old.fret = fret;
                    old.pitch = pitch;
                    old.harmonic = false;
                }
                result.push(old);
                continue;
            }
            changed = true;
            let mut closest: Option<&TabNote> = None;
            for n in &here {
                if closest.is_none_or(|m| (n.string - string).abs() < (m.string - string).abs()) {
                    closest = Some(n);
                }
            }
            let (mut role, duration, velocity) = match closest {
                Some(model) => (model.role, model.duration, model.velocity),
                None => {
                    let role = match (two_voices, upper_voice) {
                        (false, _) => Role::Plain,
                        (true, true) => Role::Melody,
                        (true, false) => Role::Chord,
                    };
                    (role, default_duration, 0.8)
                }
            };
            if role == Role::Lead {
                role = Role::Plain;
            }
            let mut note = TabNote::new(slot, duration, pitch, role, velocity);
            note.string = string;
            note.fret = fret;
            result.push(note);
        }
        if !changed {
            return Ok(self);
        }
        if result.is_empty() {
            return Err(Message::new(EDIT_EMPTY));
        }
        result.sort_by_key(|n| (n.slot, n.string));
        let previous = std::mem::replace(&mut self.notes, result);
        self.undo.push(previous);
        if self.undo.len() > MAX_UNDO {
            let extra = self.undo.len() - MAX_UNDO;
            self.undo.drain(..extra);
        }
        self.redo.clear();
        self.edits += 1;
        Ok(self)
    }

    fn undo(mut self) -> EditState {
        if let Some(previous) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.notes, previous));
            self.edits = (self.edits - 1).max(0);
        }
        self
    }

    fn redo(mut self) -> EditState {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.notes, next));
            self.edits += 1;
        }
        self
    }
}
