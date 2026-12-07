//! Guitar, rhythmic grid and fingering (string/fret) selection.
//!
//! Fingering is computed the way a guitarist thinks: the left hand holds a *position*
//! (fret of the index finger) and covers four frets plus the open strings. A Viterbi
//! search over hand positions plays every note with the fewest shifts.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use serde::{Deserialize, Serialize};

use crate::note::Note;
use crate::num::{argmin, diff, floordiv, fmod, interp, median, round_i};

/// Tunings from string 6 (low) to string 1 (high), as MIDI numbers.
pub const TUNINGS: [(&str, [i32; 6]); 8] = [
    ("standard", [40, 45, 50, 55, 59, 64]),
    ("drop_d", [38, 45, 50, 55, 59, 64]),
    ("demi_ton", [39, 44, 49, 54, 58, 63]),
    ("ton", [38, 43, 48, 53, 57, 62]),
    ("dadgad", [38, 45, 50, 55, 57, 62]),
    ("open_g", [38, 43, 50, 55, 59, 62]),
    ("open_d", [38, 45, 50, 54, 57, 62]),
    ("baryton", [35, 40, 45, 50, 54, 59]),
];
pub const STANDARD_TUNING: [i32; 6] = TUNINGS[0].1;

pub fn tuning(id: &str) -> Option<[i32; 6]> {
    TUNINGS
        .iter()
        .find(|(name, _)| *name == id)
        .map(|(_, strings)| *strings)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Role {
    #[serde(rename = "melodie")]
    Melody,
    #[serde(rename = "basse")]
    Bass,
    #[serde(rename = "accord")]
    Chord,
    #[serde(rename = "note")]
    Plain,
    /// Melody note of an exact transcription.
    #[serde(rename = "principale")]
    Lead,
}

impl Role {
    pub fn melodic(self) -> bool {
        matches!(self, Role::Melody | Role::Lead)
    }

    fn drop_order(self) -> u8 {
        match self {
            Role::Chord => 0,
            Role::Plain => 1,
            Role::Bass => 2,
            Role::Melody | Role::Lead => 3,
        }
    }

    /// Penalty per string 1..6: bass under the thumb on low strings, melody on high
    /// strings, accompaniment in the middle.
    fn penalty(self, string: u8) -> f64 {
        const BASS: [f64; 6] = [4.0, 3.0, 2.0, 0.0, 0.0, 0.0];
        const MELODY: [f64; 6] = [0.0, 0.0, 0.3, 1.2, 3.0, 4.0];
        const CHORD: [f64; 6] = [1.0, 0.0, 0.0, 0.0, 0.6, 2.5];
        let i = (string - 1) as usize;
        match self {
            Role::Bass => BASS[i],
            Role::Melody => MELODY[i],
            Role::Chord => CHORD[i],
            Role::Plain | Role::Lead => 0.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Link {
    #[default]
    #[serde(rename = "")]
    None,
    #[serde(rename = "h")]
    Slur,
    #[serde(rename = "sl")]
    Slide,
}

impl Link {
    pub fn as_str(self) -> &'static str {
        match self {
            Link::None => "",
            Link::Slur => "h",
            Link::Slide => "sl",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Guitar {
    pub tuning: [i32; 6],
    pub capo: i32,
    /// Last fret of the instrument, counted from the nut.
    pub last_fret: i32,
    /// Beyond it (counted from the capo) fingering is penalised.
    pub comfort_fret: i32,
    /// Largest gap between fretted notes.
    pub reach: i32,
}

impl Guitar {
    /// Open-string pitches, capo included (string 6 to string 1).
    pub fn open(&self) -> [i32; 6] {
        self.tuning.map(|p| p + self.capo)
    }

    /// Usable frets above the capo.
    pub fn frets(&self) -> i32 {
        self.last_fret - self.capo
    }

    pub fn low(&self) -> i32 {
        self.tuning[0] + self.capo
    }

    pub fn high(&self) -> i32 {
        self.tuning[5] + self.capo + self.frets()
    }

    pub fn fit(&self, pitch: i32) -> i32 {
        self.fit_in(pitch, self.low(), self.high())
    }

    /// Brings a pitch into range by octaves.
    pub fn fit_in(&self, mut pitch: i32, low: i32, high: i32) -> i32 {
        while pitch < low {
            pitch += 12;
        }
        while pitch > high {
            pitch -= 12;
        }
        pitch.max(self.low())
    }
}

fn default_velocity() -> f64 {
    0.8
}
fn default_fret() -> i32 {
    -1
}
fn default_attack() -> f64 {
    1.0
}
fn default_role() -> Role {
    Role::Plain
}

/// One note of the tablature. Field names and order are the `notes.json` format.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct TabNote {
    /// Onset, in sixteenths from the start.
    pub slot: i32,
    /// In sixteenths.
    pub duration: i32,
    pub pitch: i32,
    #[serde(default = "default_role")]
    pub role: Role,
    #[serde(default = "default_velocity")]
    pub velocity: f64,
    /// 1 (high) .. 6 (low).
    #[serde(default)]
    pub string: i32,
    /// Counted from the capo.
    #[serde(default = "default_fret")]
    pub fret: i32,
    /// Rolled chord: +1 low to high, -1 high to low.
    #[serde(default)]
    pub rolled: i32,
    #[serde(default)]
    pub harmonic: bool,
    /// Percussive hit or muted note (X).
    #[serde(default)]
    pub dead: bool,
    /// Heard attack strength (1 = median of the piece).
    #[serde(default = "default_attack")]
    pub attack: f64,
    #[serde(default)]
    pub arrival: f64,
    #[serde(default)]
    pub wobble: f64,
    #[serde(default)]
    pub rise: f64,
    /// Towards the next note on the same string.
    #[serde(default)]
    pub link: Link,
    #[serde(default)]
    pub vibrato: bool,
    /// In quarter tones.
    #[serde(default)]
    pub bend: i32,
}

impl TabNote {
    pub fn new(slot: i32, duration: i32, pitch: i32, role: Role, velocity: f64) -> Self {
        TabNote {
            slot,
            duration,
            pitch,
            role,
            velocity,
            string: 0,
            fret: -1,
            rolled: 0,
            harmonic: false,
            dead: false,
            attack: 1.0,
            arrival: 0.0,
            wobble: 0.0,
            rise: 0.0,
            link: Link::None,
            vibrato: false,
            bend: 0,
        }
    }

    pub fn voice(&self) -> u8 {
        if matches!(self.role, Role::Bass | Role::Chord) {
            2
        } else {
            1
        }
    }
}

/// How well onsets sit on beats cut in four and in six: (binary, ternary), each 0 for a
/// perfect fit and 1 for onsets that ignore the division. None with too few onsets.
pub fn division_fit(beats: &[f64], onsets: &[f64]) -> Option<(f64, f64)> {
    if beats.len() < 4 {
        return None;
    }
    let index: Vec<f64> = (0..beats.len()).map(|i| i as f64).collect();
    let (first, last) = (beats[0], beats[beats.len() - 1]);
    // notes struck together count once
    let mut heard: Vec<i64> = onsets
        .iter()
        .filter(|t| **t > first && **t < last)
        .map(|t| (t * 100.0).round() as i64)
        .collect();
    heard.sort_unstable();
    heard.dedup();
    if heard.len() < 80 {
        return None;
    }
    let inside: Vec<f64> = heard
        .iter()
        .map(|t| fmod(interp(*t as f64 / 100.0, beats, &index), 1.0))
        .collect();
    let fit = |parts: f64| -> f64 {
        // the detection lags a little behind the playing: judged once that lag is removed
        let turn = std::f64::consts::TAU * parts;
        let (sin, cos) = inside
            .iter()
            .fold((0.0, 0.0), |(s, c), f| (s + (f * turn).sin(), c + (f * turn).cos()));
        let lag = sin.atan2(cos) / turn;
        let off: f64 = inside
            .iter()
            .map(|f| {
                let x = (f - lag) * parts;
                (x - x.round()).abs()
            })
            .sum();
        4.0 * off / inside.len() as f64
    };
    Some((fit(4.0), fit(6.0)))
}

/// Maps real time (seconds) to the grid of sixteenths, following the detected beats.
/// A beat is 4 sixteenths in binary metre and 6 in ternary metre.
#[derive(Clone, Debug)]
pub struct Grid {
    times: Vec<f64>,
    index: Vec<f64>,
    pub ternary: bool,
    pub per_beat: i32,
    pub beats_per_bar: i32,
    pub bar: i32,
    offset: i32,
    latency: f64,
    resolution: Option<Resolution>,
}

/// How finely onsets are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Resolution {
    /// Always the nearest eighth.
    Eighths,
    /// The nearest sixteenth when the onset clearly sits on it, the eighth otherwise.
    Clear,
    /// Always the nearest sixteenth.
    Sixteenths,
}

/// How close to a sixteenth (in sixteenths) an onset must be to be written there.
const CLEAR_SIXTEENTH: f64 = 0.35;

impl Grid {
    /// `beats` needs at least two strictly increasing times.
    pub fn new(beats: &[f64], end_time: f64, beats_per_bar: i32, first_downbeat: i32, ternary: bool) -> Self {
        let period = median(diff(beats));
        let (first, last) = (beats[0], beats[beats.len() - 1]);
        let n_before = (first.max(0.0) / period).ceil() as i64;
        let n_after = ((end_time - last).max(0.0) / period).ceil() as i64 + 2;
        let mut times = Vec::with_capacity(beats.len() + (n_before + n_after).max(0) as usize);
        for k in (1..=n_before).rev() {
            times.push(first - period * k as f64);
        }
        times.extend_from_slice(beats);
        for k in 1..=n_after {
            times.push(last + period * k as f64);
        }
        let index = (0..times.len() as i64)
            .map(|i| (i - n_before - first_downbeat as i64) as f64)
            .collect();
        let per_beat = if ternary { 6 } else { 4 };
        Grid {
            times,
            index,
            ternary,
            per_beat,
            beats_per_bar,
            bar: beats_per_bar * per_beat,
            offset: 0,
            latency: 0.0,
            resolution: None,
        }
    }

    pub fn signature(&self) -> (i32, i32) {
        if self.ternary {
            (self.beats_per_bar * 3, 8)
        } else {
            (self.beats_per_bar, 4)
        }
    }

    /// Continuous position, in sixteenths.
    pub fn position(&self, t: f64) -> f64 {
        let beat = interp(t, &self.times, &self.index);
        beat * self.per_beat as f64 + self.offset as f64 - self.latency
    }

    /// Prepares a "musical" quantisation: removes the systematic lag between detected
    /// onsets and the grid, and sets how finely onsets are written. `resolution`: auto
    /// (a sixteenth where one is clearly played), croche (never) or double (always).
    pub fn calibrate(&mut self, onsets: &[f64], resolution: &str) {
        self.resolution = Some(match resolution {
            "double" => Resolution::Sixteenths,
            "croche" => Resolution::Eighths,
            _ => Resolution::Clear,
        });
        if onsets.is_empty() {
            return;
        }
        let lag = median(
            onsets
                .iter()
                .map(|t| fmod(self.position(*t) + 0.5, 1.0) - 0.5)
                .collect(),
        );
        if lag.abs() < 0.4 {
            self.latency += lag;
        }
    }

    /// Onset slot. Snapping every onset to the eighth moved a third of them by more
    /// than 60 ms on real recordings; a played sixteenth is written wherever it is clear.
    pub fn slot(&self, t: f64) -> i32 {
        let u = self.position(t);
        let nearest = round_i(u);
        let clear = (u - nearest as f64).abs() <= CLEAR_SIXTEENTH;
        match self.resolution {
            None | Some(Resolution::Sixteenths) => nearest as i32,
            Some(Resolution::Clear) if clear => nearest as i32,
            _ => (2 * round_i(u / 2.0)) as i32,
        }
    }

    pub fn slot_end(&self, t: f64) -> i32 {
        round_i(self.position(t)) as i32
    }

    pub fn time(&self, slot: i32) -> f64 {
        let beat = ((slot - self.offset) as f64 + self.latency) / self.per_beat as f64;
        interp(beat, &self.index, &self.times)
    }

    /// Makes the score start on the bar holding the first note.
    pub fn align(&mut self, first_time: f64) {
        let first_bar = floordiv(self.position(first_time) - self.offset as f64 + 0.5, self.bar as f64) as i32;
        self.offset = -first_bar * self.bar;
    }
}

/// Rolled chords: at least three notes struck a few hundredths of a second apart, in
/// string order, that then ring together. Returns (note indices, direction).
pub fn rolled_chords(notes: &[Note]) -> Vec<(Vec<usize>, i32)> {
    let mut ordered: Vec<usize> = (0..notes.len()).collect();
    ordered.sort_by(|a, b| notes[*a].start.total_cmp(&notes[*b].start));
    let mut found = Vec::new();
    let mut i = 0;
    while i < ordered.len() {
        let mut j = i + 1;
        while j < ordered.len() && notes[ordered[j]].start - notes[ordered[j - 1]].start <= 0.075 {
            j += 1;
        }
        let chain = &ordered[i..j];
        i = j;
        let last_start = notes[chain[chain.len() - 1]].start;
        let span = last_start - notes[chain[0]].start;
        if !((3..=6).contains(&chain.len()) && (0.045..=0.3).contains(&span)) {
            continue;
        }
        let gaps: Vec<f64> = chain
            .windows(2)
            .map(|w| notes[w[1]].start - notes[w[0]].start)
            .collect();
        if gaps.iter().filter(|g| **g >= 0.012).count() < 2 {
            continue;
        }
        if chain.iter().any(|n| notes[*n].end < last_start + 0.05) {
            continue;
        }
        let steps: Vec<i32> = chain
            .windows(2)
            .zip(&gaps)
            .filter(|(_, g)| **g >= 0.012)
            .map(|(w, _)| notes[w[1]].pitch - notes[w[0]].pitch)
            .collect();
        if steps.iter().all(|d| *d > 0) {
            found.push((chain.to_vec(), 1));
        } else if steps.iter().all(|d| *d < 0) {
            found.push((chain.to_vec(), -1));
        }
    }
    found
}

/// Exact transcription: every note, snapped to the grid.
/// `lead[i]`: note i belongs to the main melody. `rolls`: look for rolled chords.
/// `hints[i]`: (attack, arrival, rise, wobble) heard for note i.
pub fn quantize(
    notes: &[Note],
    grid: &Grid,
    guitar: &Guitar,
    lead: &[bool],
    rolls: bool,
    hints: Option<&[Vec<f64>]>,
) -> Vec<TabNote> {
    let mut rolled: HashMap<usize, (i32, i32)> = HashMap::new();
    if rolls {
        for (chain, direction) in rolled_chords(notes) {
            let slot = grid.slot(notes[chain[chain.len() / 2]].start);
            for n in chain {
                rolled.insert(n, (slot, direction));
            }
        }
    }
    let mut roll_at: HashMap<i32, i32> = HashMap::new();
    // slot -> [(pitch, note)] in first-seen order
    let mut groups: BTreeMap<i32, Vec<(i32, usize)>> = BTreeMap::new();
    for (i, n) in notes.iter().enumerate() {
        let mut slot = grid.slot(n.start);
        if let Some((s, direction)) = rolled.get(&i) {
            slot = *s;
            roll_at.insert(slot, *direction);
        }
        let pitch = guitar.fit(n.pitch);
        let group = groups.entry(slot).or_default();
        match group.iter_mut().find(|(p, _)| *p == pitch) {
            None => group.push((pitch, i)),
            Some(entry) => {
                let best = &notes[entry.1];
                if (lead[i], n.velocity) > (lead[entry.1], best.velocity) {
                    entry.1 = i;
                }
            }
        }
    }
    let slots: Vec<i32> = groups.keys().copied().collect();
    let mut out = Vec::new();
    for (k, (slot, group)) in groups.iter().enumerate() {
        let mut kept = group.clone();
        kept.sort_by(|a, b| {
            (!lead[a.1], -notes[a.1].velocity)
                .partial_cmp(&(!lead[b.1], -notes[b.1].velocity))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        kept.truncate(6);
        let end = kept
            .iter()
            .map(|(_, n)| grid.slot_end(notes[*n].end))
            .max()
            .unwrap_or(*slot);
        let mut dur = (end - slot).max(1);
        if k + 1 < slots.len() {
            dur = dur.min(slots[k + 1] - slot);
        }
        let roll = if kept.iter().filter(|(_, n)| rolled.contains_key(n)).count() >= 3 {
            roll_at.get(slot).copied().unwrap_or(0)
        } else {
            0
        };
        for (p, n) in kept {
            let role = if lead[n] { Role::Lead } else { Role::Plain };
            let mut note = TabNote::new(*slot, dur, p, role, notes[n].velocity);
            note.rolled = roll;
            if let Some(row) = hints.and_then(|h| h.get(n)) {
                if p == notes[n].pitch && row.len() == 4 {
                    note.attack = row[0];
                    note.arrival = row[1];
                    note.rise = row[2];
                    note.wobble = row[3];
                }
            }
            out.push(note);
        }
    }
    out
}

/// Gives notes readable durations. Within each voice, a note covering most of the gap
/// to the next onset is held up to it; otherwise it gets a simple value and a rest follows.
pub fn tidy_durations(notes: &mut [TabNote], grid: &Grid) {
    let nice: &[i32] = if grid.ternary {
        &[12, 6, 4, 2, 1]
    } else {
        &[16, 12, 8, 6, 4, 3, 2, 1]
    };
    let bar = grid.bar;
    for voice in [1, 2] {
        let mut groups: BTreeMap<i32, Vec<usize>> = BTreeMap::new();
        for (i, n) in notes.iter().enumerate() {
            if n.voice() == voice {
                groups.entry(n.slot).or_default().push(i);
            }
        }
        let slots: Vec<i32> = groups.keys().copied().collect();
        for (i, slot) in slots.iter().enumerate() {
            let group = &groups[slot];
            let to_bar_end = bar - slot.rem_euclid(bar);
            let gap = if i + 1 < slots.len() {
                slots[i + 1] - slot
            } else {
                to_bar_end
            };
            let mut dur = group.iter().map(|n| notes[*n].duration).max().unwrap_or(1);
            if dur as f64 >= 0.6 * gap as f64 || gap - dur <= 1 || gap <= grid.per_beat {
                dur = gap;
            } else {
                dur = nice.iter().copied().find(|v| *v <= dur).unwrap_or(1);
            }
            if dur > to_bar_end && dur - to_bar_end < 2 {
                dur = to_bar_end;
            }
            dur = dur.min(bar).max(1);
            for n in group {
                notes[*n].duration = dur;
            }
        }
    }
}

/// Makes the part playable at the target level: at most `max_together` notes struck
/// together, and at least `min_gap` seconds between two onsets (of two onsets that are
/// too close, the more important one is kept).
pub fn simplify(notes: Vec<TabNote>, grid: &Grid, min_gap: f64, max_together: usize) -> Vec<TabNote> {
    let mut by_slot: BTreeMap<i32, Vec<TabNote>> = BTreeMap::new();
    for n in notes {
        by_slot.entry(n.slot).or_default().push(n);
    }

    let trim = |group: Vec<TabNote>| -> Vec<TabNote> {
        if group.len() <= max_together {
            return group;
        }
        let mut ordered: Vec<usize> = (0..group.len()).collect();
        ordered.sort_by_key(|i| group[*i].pitch);
        let mut keep = vec![false; group.len()];
        keep[ordered[0]] = true;
        keep[ordered[ordered.len() - 1]] = true;
        for i in &ordered {
            if group[*i].role.melodic() {
                keep[*i] = true;
            }
        }
        let mut count = keep.iter().filter(|k| **k).count();
        let mut middle = ordered[1..ordered.len() - 1].to_vec();
        middle.sort_by(|a, b| group[*b].velocity.total_cmp(&group[*a].velocity));
        for i in middle {
            if count >= max_together {
                break;
            }
            if !keep[i] {
                keep[i] = true;
                count += 1;
            }
        }
        let mut chosen: Vec<TabNote> = group.iter().zip(&keep).filter(|(_, k)| **k).map(|(n, _)| *n).collect();
        chosen.sort_by_key(|n| !n.role.melodic());
        chosen.truncate(max_together);
        chosen
    };

    let weight = |slot: i32, group: &[TabNote]| -> f64 {
        let mut w = group.iter().map(|n| n.velocity).fold(f64::NEG_INFINITY, f64::max);
        if slot.rem_euclid(grid.bar) == 0 {
            w += 3.0;
        } else if slot.rem_euclid(grid.per_beat) == 0 {
            w += 2.0;
        }
        if group.iter().any(|n| n.role.melodic()) {
            w += 4.0;
        } else if group.iter().any(|n| n.role == Role::Plain) {
            w += 2.0;
        }
        if group.iter().any(|n| n.role == Role::Bass) {
            w += 1.0;
        }
        w
    };

    let mut kept: Vec<(i32, Vec<TabNote>)> = Vec::new();
    for (slot, group) in by_slot {
        let group = trim(group);
        if let Some((prev_slot, prev_group)) = kept.last() {
            if grid.time(slot) - grid.time(*prev_slot) < min_gap - 1e-3 {
                let before = if kept.len() > 1 {
                    Some(kept[kept.len() - 2].0)
                } else {
                    None
                };
                let replaces = weight(slot, &group) > weight(*prev_slot, prev_group)
                    && before.is_none_or(|b| grid.time(slot) - grid.time(b) >= min_gap - 1e-3);
                if !replaces {
                    continue;
                }
                kept.pop();
            }
        }
        kept.push((slot, group));
    }
    kept.into_iter().flat_map(|(_, group)| group).collect()
}

/// Below this attack (1 = median attack of the piece) the note was not plucked.
const LEGATO_ATTACK: f64 = 0.6;

/// Marks slurred notes once strings are chosen, from the heard attack strength: a lone
/// note following a still-ringing note on the same string with a weak attack was produced
/// by the left hand. To an open string or one fret away: slur; two frets or more: slide.
/// Returns (slurs, slides).
pub fn mark_techniques(notes: &mut [TabNote], grid: &Grid) -> (usize, usize) {
    let mut alone: HashMap<i32, usize> = HashMap::new();
    for n in notes.iter().filter(|n| !n.dead) {
        *alone.entry(n.slot).or_default() += 1;
    }
    let mut order: Vec<usize> = (0..notes.len()).collect();
    order.sort_by_key(|i| notes[*i].slot);
    let mut strings: BTreeMap<i32, Vec<usize>> = BTreeMap::new();
    for i in order {
        if !notes[i].dead {
            strings.entry(notes[i].string).or_default().push(i);
        }
    }
    let (mut slurs, mut slides) = (0, 0);
    for line in strings.values() {
        for w in line.windows(2) {
            let (a, b) = (notes[w[0]], notes[w[1]]);
            let step = (b.fret - a.fret).abs();
            let apart = b.slot - a.slot;
            if step == 0
                || step > 5
                || a.harmonic
                || b.harmonic
                || b.attack >= LEGATO_ATTACK
                || alone.get(&b.slot).copied().unwrap_or(0) != 1
                || !(0 < apart && apart <= 2 * grid.per_beat)
                || a.slot + a.duration < b.slot - 1
            {
                continue;
            }
            if step >= 2 && a.fret > 0 && b.fret > 0 {
                notes[w[0]].link = Link::Slide;
                slides += 1;
            } else {
                notes[w[0]].link = Link::Slur;
                slurs += 1;
            }
        }
    }
    (slurs, slides)
}

/// Kick drum and low toms: struck with the palm or the thumb.
const LOW_HITS: [i32; 6] = [35, 36, 41, 43, 45, 47];

/// Adds the percussive hits of a guitar (tapped body, muted strings) as dead notes "X".
/// A low hit goes on the low strings, a bright one in the middle; it takes a string that
/// is free at that instant, or is left out when there is none.
pub fn add_percussion(notes: Vec<TabNote>, hits: &[Note], grid: &Grid, guitar: &Guitar) -> Vec<TabNote> {
    let mut used: HashMap<i32, u8> = HashMap::new();
    for n in &notes {
        *used.entry(n.slot).or_default() |= 1u8.checked_shl(n.string as u32).unwrap_or(0);
    }
    let first = notes.iter().map(|n| n.slot).min().unwrap_or(0);
    let last = notes.iter().map(|n| n.slot + n.duration).max().unwrap_or(0);
    let mut seen: HashSet<i32> = HashSet::new();
    let open = guitar.open();
    let mut out = notes;
    for hit in hits {
        let slot = round_i(grid.position(hit.start)) as i32;
        if seen.contains(&slot) || !(first <= slot && slot < last) {
            continue;
        }
        seen.insert(slot);
        let busy = used.get(&slot).copied().unwrap_or(0);
        let strings: [i32; 3] = if LOW_HITS.contains(&hit.pitch) {
            [6, 5, 4]
        } else {
            [4, 3, 5]
        };
        for string in strings {
            if busy & (1 << string) == 0 {
                let mut note = TabNote::new(slot, 1, open[(6 - string) as usize], Role::Plain, hit.velocity);
                note.string = string;
                note.fret = 0;
                note.dead = true;
                out.push(note);
                break;
            }
        }
    }
    out.sort_by_key(|n| (n.slot, n.string));
    out
}

// ---------------------------------------------------------------- fingering

// Natural harmonics: touching the string above fret 7 or 5 sounds 19 or 24 semitones
// above the open string. In a shape a harmonic is coded as its fret + HARM.
const HARM: u8 = 100;

fn fret_of(code: u8) -> i32 {
    (if code >= HARM { code - HARM } else { code }) as i32
}

fn sounding(open_pitch: i32, code: u8) -> i32 {
    open_pitch
        + match code {
            107 => 19,
            105 => 24,
            _ => code as i32,
        }
}

/// One (string, code) per note of a group.
#[derive(Clone, Copy)]
struct Shape {
    len: u8,
    at: [(u8, u8); 6],
}

impl Shape {
    fn places(&self) -> &[(u8, u8)] {
        &self.at[..self.len as usize]
    }
}

/// Every playable shape: distinct strings, fretted notes within the hand, four fingers
/// at most (the index may barre). A harmonic only goes with open strings or other
/// harmonics at the same fret. Order is that of the cartesian product of the places.
fn all_shapes(pitches: &[i32], guitar: &Guitar, harmonics: bool) -> Vec<Shape> {
    let open = guitar.open();
    let frets = guitar.frets();
    let mut options: Vec<Vec<(u8, u8)>> = Vec::with_capacity(pitches.len());
    for p in pitches {
        let mut places = Vec::with_capacity(8);
        for (i, o) in open.iter().enumerate() {
            let d = p - o;
            if 0 <= d && d <= frets {
                places.push((6 - i as u8, d as u8));
            }
        }
        if harmonics {
            for (i, o) in open.iter().enumerate() {
                let touched = match p - o {
                    19 => 7,
                    24 => 5,
                    _ => continue,
                };
                if touched <= frets {
                    places.push((6 - i as u8, touched as u8 + HARM));
                }
            }
        }
        if places.is_empty() {
            return Vec::new();
        }
        options.push(places);
    }

    fn valid(shape: &[(u8, u8)], reach: i32) -> bool {
        let mut touched = 0u8;
        let mut fretted_plain = false;
        let (mut low, mut high) = (i32::MAX, i32::MIN);
        for (_, code) in shape {
            if *code >= HARM {
                if touched != 0 && touched != *code {
                    return false;
                }
                touched = *code;
            } else if *code > 0 {
                fretted_plain = true;
            }
            if *code > 0 {
                let f = fret_of(*code);
                low = low.min(f);
                high = high.max(f);
            }
        }
        if touched != 0 && fretted_plain {
            return false;
        }
        if low <= high {
            if high - low > reach {
                return false;
            }
            if shape.iter().filter(|(_, c)| *c > 0 && fret_of(*c) > low).count() > 3 {
                return false;
            }
        }
        true
    }

    fn walk(
        depth: usize,
        options: &[Vec<(u8, u8)>],
        strings: u8,
        current: &mut [(u8, u8); 6],
        reach: i32,
        out: &mut Vec<Shape>,
    ) {
        if depth == options.len() {
            if valid(&current[..depth], reach) {
                out.push(Shape {
                    len: depth as u8,
                    at: *current,
                });
            }
            return;
        }
        for place in &options[depth] {
            let bit = 1u8 << place.0;
            if strings & bit != 0 {
                continue;
            }
            current[depth] = *place;
            walk(depth + 1, options, strings | bit, current, reach, out);
        }
    }

    let mut out = Vec::new();
    if options.len() <= 6 {
        walk(0, &options, 0, &mut [(0, 0); 6], guitar.reach, &mut out);
    }
    out
}

// Position choice settings, tuned on recordings where the played string is known.
const POSITION_CENTER: i32 = 5;
const POSITION_WEIGHT: f64 = 0.07;
const OPEN_COST: f64 = 0.0;
const SHIFT_BASE: f64 = 2.0;
const SHIFT_PER_FRET: f64 = 0.8;

fn shape_cost(shape: &Shape, roles: &[Role], guitar: &Guitar) -> f64 {
    let mut cost = 0.0;
    for ((string, code), role) in shape.places().iter().zip(roles) {
        let fret = fret_of(*code);
        cost += role.penalty(*string);
        if *code >= HARM {
            cost += 1.2;
        } else if *code == 0 {
            cost += OPEN_COST;
        }
        if fret > guitar.comfort_fret {
            cost += 0.3 * (fret - guitar.comfort_fret) as f64;
        }
    }
    // crossed voicing: a higher note placed on a lower string
    let open = guitar.open();
    let mut ordered = [(0u8, 0u8); 6];
    let n = shape.len as usize;
    ordered[..n].copy_from_slice(shape.places());
    ordered[..n].sort_by_key(|sf| sf.0);
    let mut crossed = 0;
    for w in ordered[..n].windows(2) {
        let a = sounding(open[6 - w[0].0 as usize], w[0].1);
        let b = sounding(open[6 - w[1].0 as usize], w[1].1);
        crossed += (b > a) as i32;
    }
    cost + 1.0 * crossed as f64
}

/// One way to play a group: which notes are kept (bit i = note i of the group) and where.
struct Choice {
    kept: u8,
    shape: Shape,
    base: f64,
    fretted: bool,
    low: i32,
    high: i32,
    strings: u8,
}

impl Choice {
    /// Cost with the index finger at fret `pos` (infinite when out of reach).
    fn at_position(&self, pos: i32, reach: i32, center: i32) -> f64 {
        if !self.fretted {
            return self.base;
        }
        if self.low < pos || self.high > pos + reach {
            return f64::INFINITY;
        }
        let stretch = self
            .shape
            .places()
            .iter()
            .filter(|(_, c)| *c > 0 && fret_of(*c) == pos + 4)
            .count();
        self.base + 0.9 * stretch as f64 + POSITION_WEIGHT * (pos - center).abs() as f64
    }
}

/// Emission costs of a group per hand position, and the choice made at each.
struct Row {
    emission: Vec<f64>,
    pick: Vec<u32>,
}

struct Choices {
    list: Vec<Choice>,
    rows: RefCell<Vec<(i32, Rc<Row>)>>,
}

struct Group {
    slot: i32,
    notes: Vec<TabNote>,
    choices: Rc<Choices>,
}

type PitchKey = (u8, [i32; 6], bool);
type GroupKey = (u8, [(i32, Role); 6], bool);

/// Fingering solver for one guitar. Shapes and per-chord costs are cached, so repeated
/// chords and repeated passes over the same notes cost almost nothing.
pub struct Fingerer {
    guitar: Guitar,
    drop_cost: Option<f64>,
    harmonic_gap: Option<i32>,
    pace: Option<(f64, f64)>,
    shapes: HashMap<PitchKey, Rc<Vec<Shape>>>,
    choices: HashMap<GroupKey, Rc<Choices>>,
}

impl Fingerer {
    /// `drop_cost`: price of a sacrificed accompaniment note; when given, a chord may be
    /// thinned (never its melody nor its lowest note) to spare the hand a round trip.
    /// `harmonic_gap`: free sixteenths required before and after a natural harmonic
    /// (None = never). `pace`: (seconds per sixteenth, time needed for a shift of more
    /// than four frets); such a shift between onsets that are too close is chosen only
    /// when nothing else can play the passage.
    pub fn new(guitar: Guitar, drop_cost: Option<f64>, harmonic_gap: Option<i32>, pace: Option<(f64, f64)>) -> Self {
        Fingerer {
            guitar,
            drop_cost,
            harmonic_gap,
            pace,
            shapes: HashMap::new(),
            choices: HashMap::new(),
        }
    }

    fn shapes(&mut self, pitches: &[i32], harmonics: bool) -> Rc<Vec<Shape>> {
        let mut key = (pitches.len() as u8, [0; 6], harmonics);
        key.1[..pitches.len()].copy_from_slice(pitches);
        if let Some(found) = self.shapes.get(&key) {
            return found.clone();
        }
        let shapes = Rc::new(all_shapes(pitches, &self.guitar, harmonics));
        self.shapes.insert(key, shapes.clone());
        shapes
    }

    /// The full chord, or the chord thinned by one or two accompaniment notes.
    fn choices(&mut self, group: &[TabNote], harmonics: bool) -> Rc<Choices> {
        let n = group.len();
        let mut key: GroupKey = (n as u8, [(0, Role::Plain); 6], harmonics);
        for (i, note) in group.iter().enumerate() {
            key.1[i] = (note.pitch, note.role);
        }
        if let Some(found) = self.choices.get(&key) {
            return found.clone();
        }
        let full = ((1u16 << n) - 1) as u8;
        let mut variants: Vec<(u8, f64)> = vec![(full, 0.0)];
        if let (Some(drop_cost), true) = (self.drop_cost, n >= 3) {
            let droppable: Vec<usize> = (1..n)
                .filter(|i| matches!(group[*i].role, Role::Plain | Role::Chord))
                .collect();
            for a in &droppable {
                variants.push((full & !(1 << a), drop_cost * 1.0));
            }
            // at least two notes must remain
            if n >= 4 {
                for (i, a) in droppable.iter().enumerate() {
                    for b in &droppable[i + 1..] {
                        variants.push((full & !(1 << a) & !(1 << b), drop_cost * 2.0));
                    }
                }
            }
        }
        let mut list = Vec::new();
        for (kept, penalty) in variants {
            let mut pitches = [0; 6];
            let mut roles = [Role::Plain; 6];
            let mut len = 0;
            for (i, note) in group.iter().enumerate() {
                if kept & (1 << i) != 0 {
                    pitches[len] = note.pitch;
                    roles[len] = note.role;
                    len += 1;
                }
            }
            let shapes = self.shapes(&pitches[..len], harmonics);
            for shape in shapes.iter() {
                let (mut low, mut high, mut strings) = (i32::MAX, i32::MIN, 0u8);
                for (string, code) in shape.places() {
                    strings |= 1 << string;
                    if *code > 0 {
                        low = low.min(fret_of(*code));
                        high = high.max(fret_of(*code));
                    }
                }
                list.push(Choice {
                    kept,
                    shape: *shape,
                    base: shape_cost(shape, &roles[..len], &self.guitar) + penalty,
                    fretted: low <= high,
                    low,
                    high,
                    strings,
                });
            }
        }
        let choices = Rc::new(Choices {
            list,
            rows: RefCell::new(Vec::new()),
        });
        self.choices.insert(key, choices.clone());
        choices
    }

    fn positions(&self) -> usize {
        ((self.guitar.frets() - self.guitar.reach + 2).max(2) - 1) as usize
    }

    fn row(&self, choices: &Choices, center: i32) -> Rc<Row> {
        if let Some((_, row)) = choices.rows.borrow().iter().find(|(c, _)| *c == center) {
            return row.clone();
        }
        let n_pos = self.positions();
        let mut emission = Vec::with_capacity(n_pos);
        let mut pick = Vec::with_capacity(n_pos);
        for j in 0..n_pos {
            let pos = j as i32 + 1;
            let (mut best, mut k) = (f64::INFINITY, 0);
            for (i, choice) in choices.list.iter().enumerate() {
                let cost = choice.at_position(pos, self.guitar.reach, center);
                if cost < best {
                    best = cost;
                    k = i;
                }
            }
            emission.push(best);
            pick.push(k as u32);
        }
        if !emission.iter().any(|e| e.is_finite()) {
            emission.fill(50.0);
        }
        let row = Rc::new(Row { emission, pick });
        choices.rows.borrow_mut().push((center, row.clone()));
        row
    }

    /// Groups notes by onset and removes what cannot be played at all (accompaniment first).
    fn groups(&mut self, notes: &[TabNote]) -> Vec<Group> {
        let guitar = self.guitar;
        let mut by_slot: BTreeMap<i32, Vec<TabNote>> = BTreeMap::new();
        for n in notes {
            let mut n = *n;
            if !(guitar.low() <= n.pitch && n.pitch <= guitar.high()) {
                n.pitch = guitar.fit(n.pitch);
            }
            let group = by_slot.entry(n.slot).or_default();
            if group.iter().all(|m| m.pitch != n.pitch) {
                group.push(n);
            }
        }
        let slots: Vec<i32> = by_slot.keys().copied().collect();
        let priority = |n: &TabNote| (n.role.drop_order(), n.velocity);
        let by_priority = |a: &TabNote, b: &TabNote| {
            priority(a)
                .partial_cmp(&priority(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        };
        let mut groups = Vec::with_capacity(slots.len());
        for (k, (slot, mut group)) in by_slot.into_iter().enumerate() {
            let before = if k > 0 { slot - slots[k - 1] } else { 99 };
            let after = if k + 1 < slots.len() { slots[k + 1] - slot } else { 99 };
            let allowed = self.harmonic_gap.is_some_and(|gap| before.min(after) >= gap);
            group.sort_by_key(|n| n.pitch);
            if group.len() > 6 {
                group.sort_by(by_priority);
                group.drain(..group.len() - 6);
                group.sort_by_key(|n| n.pitch);
            }
            let pitches = |g: &[TabNote]| g.iter().map(|n| n.pitch).collect::<Vec<i32>>();
            let mut playable = !self.shapes(&pitches(&group), allowed).is_empty();
            while !playable && group.len() > 1 {
                let mut order: Vec<usize> = (0..group.len()).collect();
                order.sort_by(|a, b| by_priority(&group[*a], &group[*b]));
                let mut victim = order[0];
                for candidate in &order {
                    let mut rest = group.clone();
                    rest.remove(*candidate);
                    if !self.shapes(&pitches(&rest), allowed).is_empty() {
                        victim = *candidate;
                        playable = true;
                        break;
                    }
                }
                group.remove(victim);
            }
            if !playable {
                continue;
            }
            let choices = self.choices(&group, allowed);
            groups.push(Group {
                slot,
                notes: group,
                choices,
            });
        }
        groups
    }

    /// Viterbi over hand positions with the hand resting around `center`.
    fn solve(&self, groups: &[Group], center: i32) -> Vec<TabNote> {
        if groups.is_empty() {
            return Vec::new();
        }
        let reach = self.guitar.reach;
        let n_pos = self.positions();
        let rows: Vec<Rc<Row>> = groups.iter().map(|g| self.row(&g.choices, center)).collect();

        let mut shift = vec![0.0f64; n_pos * n_pos];
        for b in 0..n_pos {
            for a in 0..n_pos {
                let jump = (b as i32 - a as i32).abs();
                shift[b * n_pos + a] = if jump == 0 {
                    0.0
                } else {
                    SHIFT_BASE + SHIFT_PER_FRET * jump as f64
                };
            }
        }

        let mut total = rows[0].emission.clone();
        let mut next = vec![0.0f64; n_pos];
        let mut back = vec![0u8; groups.len() * n_pos];
        let mut extra = vec![0.0f64; n_pos * n_pos];
        let mut held: Vec<Vec<(u8, u8)>> = vec![Vec::new(); n_pos];
        for i in 1..groups.len() {
            let (prev, here) = (&groups[i - 1], &groups[i]);
            let gap = here.slot - prev.slot;
            let ease = if gap >= 4 { 0.6 } else { 1.0 };
            let rushed = self
                .pace
                .is_some_and(|(slot_seconds, needed)| gap as f64 * slot_seconds < needed - 1e-3);
            // notes of the previous group still ringing: do not reuse their string and
            // keep them under the fingers
            let ringing = prev.notes.iter().any(|n| n.slot + n.duration > here.slot);
            if ringing {
                extra.fill(0.0);
                for (a, list) in held.iter_mut().enumerate() {
                    list.clear();
                    if !total[a].is_finite() {
                        continue;
                    }
                    let choice = &prev.choices.list[rows[i - 1].pick[a] as usize];
                    let mut places = choice.shape.places().iter();
                    for (k, n) in prev.notes.iter().enumerate() {
                        if choice.kept & (1 << k) == 0 {
                            continue;
                        }
                        let Some(place) = places.next() else { break };
                        if n.slot + n.duration > here.slot {
                            list.push(*place);
                        }
                    }
                }
                for b in 0..n_pos {
                    if !rows[i].emission[b].is_finite() {
                        continue;
                    }
                    let used = here.choices.list[rows[i].pick[b] as usize].strings;
                    let pos = b as i32 + 1;
                    for (a, list) in held.iter().enumerate() {
                        let mut sum = 0.0;
                        for (string, code) in list {
                            let fret = fret_of(*code);
                            if used & (1 << string) != 0 {
                                sum += 1.5;
                            } else if *code >= HARM {
                                continue;
                            } else if fret > 0 && !(pos <= fret && fret <= pos + reach) {
                                sum += 1.0;
                            }
                        }
                        extra[b * n_pos + a] = sum;
                    }
                }
            }
            for b in 0..n_pos {
                let (mut best, mut arg) = (f64::INFINITY, 0);
                for a in 0..n_pos {
                    let mut trans = shift[b * n_pos + a] * ease;
                    if rushed {
                        trans += if (b as i32 - a as i32).abs() > 4 { 1000.0 } else { 0.0 };
                    }
                    if ringing {
                        trans += extra[b * n_pos + a];
                    }
                    let cand = trans + total[a];
                    if a == 0 || cand < best {
                        best = cand;
                        arg = a;
                    }
                }
                back[i * n_pos + b] = arg as u8;
                next[b] = best + rows[i].emission[b];
            }
            std::mem::swap(&mut total, &mut next);
        }

        let mut j = argmin(&total);
        let mut kept = Vec::with_capacity(groups.iter().map(|g| g.notes.len()).sum());
        for i in (0..groups.len()).rev() {
            let group = &groups[i];
            let choice = &group.choices.list[rows[i].pick[j] as usize];
            let mut places = choice.shape.places().iter();
            for (k, n) in group.notes.iter().enumerate() {
                if choice.kept & (1 << k) == 0 {
                    continue;
                }
                let Some((string, code)) = places.next() else { break };
                let mut note = *n;
                note.string = *string as i32;
                note.fret = fret_of(*code);
                note.harmonic = *code >= HARM;
                kept.push(note);
            }
            j = back[i * n_pos + j] as usize;
        }
        kept.sort_by_key(|n| (n.slot, n.string));
        kept
    }

    /// Fills string/fret of every note and returns the notes kept (notes of a physically
    /// unplayable chord are removed).
    ///
    /// Guitarists mostly stay around fret 5, but many fingerstyle arrangements sit at the
    /// bottom of the neck with open strings. Both are tried: the middle position is the
    /// default, and the bottom of the neck wins only when clearly easier.
    pub fn assign(&mut self, notes: &[TabNote]) -> Vec<TabNote> {
        let groups = self.groups(notes);
        let default = POSITION_CENTER.min(self.guitar.frets().div_euclid(2));
        let middle = self.solve(&groups, default);
        if default <= 1 || notes.len() < 8 {
            return middle;
        }
        let low = self.solve(&groups, 1);
        if hand_effort(&low, notes.len()) < 0.7 * hand_effort(&middle, notes.len()) - 2.0 {
            low
        } else {
            middle
        }
    }
}

/// Left-hand difficulty of a fingering: frets travelled by shifts of more than two
/// frets, plus a flat rate per sacrificed note.
fn hand_effort(tab: &[TabNote], before: usize) -> f64 {
    let mut by_slot: BTreeMap<i32, i32> = BTreeMap::new();
    for n in tab {
        if n.fret > 0 && !n.dead {
            let hand = by_slot.entry(n.slot).or_insert(n.fret);
            *hand = (*hand).min(n.fret);
        }
    }
    let hands: Vec<i32> = by_slot.into_values().collect();
    let travel: i32 = hands.windows(2).map(|w| (w[0] - w[1]).abs()).filter(|d| *d > 2).sum();
    travel as f64 + 3.0 * (before as f64 - tab.len() as f64)
}
