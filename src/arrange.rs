//! Fingerstyle arrangement: from the voices of a piece (melody, bass, harmony), builds a
//! part for a single guitar.
//!
//! - the melody is played on the high strings, moved to a comfortable register;
//! - the bass falls on the strong beats, under the thumb, on the low strings;
//! - in between, notes of the current chord fill the offbeats.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::edits::{BassFrom, MelodyFrom};
use crate::fingering::{Grid, Guitar, Role, TabNote};
use crate::melody::main_line;
use crate::note::Note;

pub const BEGINNER: &str = "debutant";
pub const MEDIUM: &str = "intermediaire";
pub const ADVANCED: &str = "avance";

pub struct Arrangement {
    pub notes: Vec<TabNote>,
    pub melody_from: MelodyFrom,
    pub bass_from: BassFrom,
    pub octave: i32,
    pub melody_notes: usize,
    pub bass_notes: usize,
}

/// (start slot, end slot, note) for every note.
fn on_grid<'a>(notes: impl Iterator<Item = &'a Note>, grid: &Grid) -> Vec<(i32, i32, &'a Note)> {
    notes
        .map(|n| {
            let a = grid.slot(n.start);
            (a, (a + 1).max(grid.slot_end(n.end)), n)
        })
        .collect()
}

/// Octave transposition of a whole line. With `playable` (vocals): first the one that
/// fits the most notes in the playable range, then the one placing the most in the
/// comfortable zone. Without (instrument): the original pitch is only left for a clear
/// gain, unless asked (`eager`).
fn best_octave(pitches: &[i32], comfort: (i32, i32), eager: bool, playable: Option<(i32, i32)>) -> i32 {
    const SHIFTS: [i32; 5] = [-24, -12, 0, 12, 24];
    let count = |range: (i32, i32), k: i32| {
        pitches
            .iter()
            .filter(|p| range.0 <= **p + k && **p + k <= range.1)
            .count()
    };
    let inside = SHIFTS.map(|k| count(comfort, k));
    let mut best = 0;
    if let Some(range) = playable {
        let fits = SHIFTS.map(|k| count(range, k));
        for i in 1..5 {
            if (fits[i], inside[i], -SHIFTS[i].abs()) > (fits[best], inside[best], -SHIFTS[best].abs()) {
                best = i;
            }
        }
        return SHIFTS[best];
    }
    for i in 1..5 {
        if (inside[i], -SHIFTS[i].abs()) > (inside[best], -SHIFTS[best].abs()) {
            best = i;
        }
    }
    let margin = if eager { 0.0 } else { 0.15 * pitches.len() as f64 };
    if inside[best] as f64 > inside[2] as f64 + margin {
        SHIFTS[best]
    } else {
        0
    }
}

/// The main melody played by the instruments, on the grid: slot -> (pitch, end, velocity).
fn instrument_line(lead: &[Note], grid: &Grid, floor: i32) -> BTreeMap<i32, (i32, i32, f64)> {
    let mut top: BTreeMap<i32, (i32, i32, f64)> = BTreeMap::new();
    let line = main_line(lead, Some(floor));
    for (a, b, n) in on_grid(line.iter().map(|i| &lead[*i]), grid) {
        if top.get(&a).is_none_or(|t| n.velocity > t.2) {
            top.insert(a, (n.pitch, b, n.velocity));
        }
    }
    top
}

/// `octave`: forced shift of the melody in octaves (None = automatic).
/// `key`: (tonic, major?); short sung notes outside it are moved to the neighbouring
/// scale note (all of them with `snap_all`: melody judged unreliable).
/// `lead`: notes among which to look for the instruments' melody (default: harmony).
#[allow(clippy::too_many_arguments)]
pub fn arrange_fingerstyle(
    melody: Option<&[Note]>,
    bass: Option<&[Note]>,
    harmony: &[Note],
    grid: &Grid,
    guitar: &Guitar,
    level: &str,
    octave: Option<i32>,
    key: Option<(i32, bool)>,
    snap_all: bool,
    lead: &[Note],
) -> Arrangement {
    let melody = melody.filter(|m| !m.is_empty());
    let bass = bass.filter(|b| !b.is_empty());
    let harmony_q = on_grid(harmony.iter(), grid);
    let (bar, per_bar, per_beat) = (grid.bar, grid.beats_per_bar, grid.per_beat);
    // strong beats where the bass always plays: 1 and 3 in 4/4, only 1 in 3/4
    let even = per_bar % 2 == 0;
    let strong_beat = |beat: i32| beat % per_bar == 0 || (even && beat % per_bar == per_bar / 2);
    let chord_span = if even { bar / 2 } else { bar };
    let offbeat = if grid.ternary { 4 } else { 2 };

    // ranges, relative to the instrument (tuning and capo included)
    let o = guitar.open();
    let (melody_low, melody_high) = (o[1] + 2, guitar.high());
    let comfort = (o[3], o[5] + if level == BEGINNER { 5 } else { 8 });
    let bass_low = guitar.low();
    let (fill_low, fill_high) = (o[2], o[2] + 17);
    let bass_ceiling = o[3] + 2;

    // ------------------------------------------------------------ melody
    let mut mel: BTreeMap<i32, (i32, i32, f64)> = BTreeMap::new();
    let sky = instrument_line(if lead.is_empty() { harmony } else { lead }, grid, melody_low);
    let shift;
    let melody_from;
    if let Some(melody) = melody {
        shift = match octave {
            Some(k) => 12 * k,
            None => {
                let pitches: Vec<i32> = melody.iter().map(|n| n.pitch).collect();
                best_octave(&pitches, comfort, level == BEGINNER, Some((melody_low, melody_high)))
            }
        };
        let scale: Option<Vec<i32>> = key.map(|(tonic, major)| {
            let steps: [i32; 7] = if major {
                [0, 2, 4, 5, 7, 9, 11]
            } else {
                [0, 2, 3, 5, 7, 8, 10]
            };
            steps.iter().map(|s| (tonic + s) % 12).collect()
        });
        // a sung note outside the scale is almost always a badly rounded pitch
        let in_key = |pitch: i32, short: bool| -> i32 {
            match &scale {
                Some(scale) if !scale.contains(&pitch.rem_euclid(12)) && (short || snap_all) => {
                    if scale.contains(&(pitch - 1).rem_euclid(12)) {
                        pitch - 1
                    } else {
                        pitch + 1
                    }
                }
                _ => pitch,
            }
        };
        for (a, b, n) in on_grid(melody.iter(), grid) {
            if mel.get(&a).is_none_or(|m| n.velocity > m.2) {
                let pitch = in_key(n.pitch, n.end - n.start < 0.3);
                mel.insert(
                    a,
                    (guitar.fit_in(pitch + shift, melody_low, melody_high), b, n.velocity),
                );
            }
        }
        melody_from = MelodyFrom::Vocals;
        // stretches without vocals (intro, solo): follow the instruments there
        let mut covered: HashSet<i32> = HashSet::new();
        for (a, (_, b, _)) in &mel {
            covered.extend(a - chord_span..b + chord_span);
        }
        for (a, (p, b, v)) in &sky {
            if !covered.contains(a) {
                mel.insert(*a, (guitar.fit_in(*p, melody_low, melody_high), *b, *v));
            }
        }
    } else {
        shift = match octave {
            Some(k) => 12 * k,
            None if !sky.is_empty() => {
                let pitches: Vec<i32> = sky.values().map(|t| t.0).collect();
                best_octave(&pitches, comfort, level == BEGINNER, None)
            }
            None => 0,
        };
        for (a, (p, b, v)) in &sky {
            mel.insert(*a, (guitar.fit_in(p + shift, melody_low, melody_high), *b, *v));
        }
        melody_from = MelodyFrom::Instruments;

        // Line drawn from the instruments: an isolated, weak note far above its
        // neighbours is most often an overtone taken for a note; it is removed.
        let ordered: Vec<i32> = mel.keys().copied().collect();
        for (i, a) in ordered.iter().enumerate() {
            let window = &ordered[i.saturating_sub(6)..(i + 7).min(ordered.len())];
            let around: Vec<(i32, i32, f64)> = window
                .iter()
                .filter(|b| *b != a)
                .filter_map(|b| mel.get(b).copied())
                .collect();
            if around.len() < 4 {
                continue;
            }
            let mut pitches: Vec<i32> = around.iter().map(|t| t.0).collect();
            pitches.sort_unstable();
            let mut louds: Vec<f64> = around.iter().map(|t| t.2).collect();
            louds.sort_by(f64::total_cmp);
            let center = pitches[around.len() / 2];
            let loud = louds[around.len() / 2];
            let here = mel[a];
            if here.0 - center > 9 && here.2 < 0.8 * loud {
                mel.remove(a);
            }
        }
    }

    let mel_slots: Vec<i32> = mel.keys().copied().collect();
    let mut notes: Vec<TabNote> = Vec::new();
    let mut sounding_melody: HashMap<i32, i32> = HashMap::new();
    for (i, a) in mel_slots.iter().enumerate() {
        let (p, b, v) = mel[a];
        let end = if i + 1 < mel_slots.len() {
            b.min(mel_slots[i + 1])
        } else {
            b
        };
        let dur = (end - a).min(bar).max(1);
        notes.push(TabNote::new(*a, dur, p, Role::Melody, v));
        for s in *a..a + dur {
            sounding_melody.insert(s, p);
        }
    }

    // ------------------------------------------------------------ bass
    let bass_q: Vec<(i32, i32, &Note)>;
    let bass_from;
    if let Some(bass) = bass {
        bass_q = on_grid(bass.iter(), grid);
        bass_from = BassFrom::Track;
    } else {
        let mut lowest: Vec<(i32, i32, &Note)> = Vec::new();
        let mut at: HashMap<i32, usize> = HashMap::new();
        for (a, b, n) in &harmony_q {
            if n.pitch > bass_ceiling {
                continue;
            }
            match at.get(a) {
                None => {
                    at.insert(*a, lowest.len());
                    lowest.push((*a, *b, n));
                }
                Some(i) if n.pitch < lowest[*i].2.pitch => lowest[*i] = (*a, *b, n),
                _ => {}
            }
        }
        bass_q = lowest;
        bass_from = BassFrom::Harmony;
    }

    let last_slot = notes
        .iter()
        .map(|n| n.slot + n.duration)
        .chain(bass_q.iter().map(|q| q.1))
        .fold(0, i32::max);
    let mut bass_at: BTreeMap<i32, i32> = BTreeMap::new();
    let mut last_pc: Option<i32> = None;
    for beat in 0..last_slot.div_euclid(per_beat) + 1 {
        let slot = beat * per_beat;
        let strong = strong_beat(beat);
        // loudest of the bass notes struck here, else of those still ringing
        let loudest = |pick: &dyn Fn(i32, i32) -> bool| -> Option<Note> {
            let mut best: Option<Note> = None;
            for (a, b, n) in &bass_q {
                if pick(*a, *b) && best.is_none_or(|m| n.velocity > m.velocity) {
                    best = Some(**n);
                }
            }
            best
        };
        let fresh = loudest(&|a, _| (a - slot).abs() <= 1);
        let mut source = fresh.or_else(|| loudest(&|a, b| a < slot && slot < b));
        if source.is_none() && strong {
            // bass not detected on a strong beat: the lowest accompaniment note
            for (a, _, n) in &harmony_q {
                if (a - slot).abs() <= 1 && n.pitch <= bass_ceiling && source.is_none_or(|m| n.pitch < m.pitch) {
                    source = Some(**n);
                }
            }
        }
        let Some(source) = source else { continue };
        let pc = source.pitch.rem_euclid(12);
        let play = if level == BEGINNER {
            strong
        } else if level == ADVANCED {
            strong || fresh.is_some()
        } else {
            strong || (fresh.is_some() && Some(pc) != last_pc)
        };
        if play {
            bass_at.insert(slot, bass_low + (pc - bass_low).rem_euclid(12));
            last_pc = Some(pc);
        }
    }

    // ------------------------------------------------------------ chords
    // window -> [(pitch class, weight)] in first-seen order
    let mut weights: HashMap<i32, Vec<(i32, f64)>> = HashMap::new();
    let mut add = |window: i32, pc: i32, x: f64| {
        let w = weights.entry(window).or_default();
        match w.iter_mut().find(|e| e.0 == pc) {
            Some(e) => e.1 += x,
            None => w.push((pc, 0.0 + x)),
        }
    };
    for (a, b, n) in &harmony_q {
        for window in a.div_euclid(chord_span)..(b - 1).div_euclid(chord_span) + 1 {
            let overlap = (*b).min((window + 1) * chord_span) - (*a).max(window * chord_span);
            add(window, n.pitch.rem_euclid(12), overlap as f64 * n.velocity);
        }
    }
    for (slot, p) in &bass_at {
        add(slot.div_euclid(chord_span), p.rem_euclid(12), 3.0);
    }
    let mut tones_cache: HashMap<i32, Vec<i32>> = HashMap::new();
    let mut chord_tones = |window: i32| -> Vec<i32> {
        tones_cache
            .entry(window)
            .or_insert_with(|| {
                let Some(w) = weights.get(&window) else {
                    return Vec::new();
                };
                let top = w.iter().map(|e| e.1).fold(f64::NEG_INFINITY, f64::max);
                let mut sorted = w.clone();
                sorted.sort_by(|x, y| (-x.1).total_cmp(&-y.1));
                sorted
                    .into_iter()
                    .filter(|e| e.1 >= 0.3 * top)
                    .map(|e| e.0)
                    .take(4)
                    .collect()
            })
            .clone()
    };

    // ------------------------------------------------------------ fills
    let mel_onsets: HashSet<i32> = mel_slots.iter().copied().collect();
    let mut fills: BTreeMap<i32, i32> = BTreeMap::new();
    let mut current_bass: Option<i32> = None;
    for slot in 0..last_slot + 1 {
        if let Some(p) = bass_at.get(&slot) {
            current_bass = Some(*p);
        }
        let Some(current) = current_bass else { continue };
        if level == BEGINNER || mel_onsets.contains(&slot) {
            continue;
        }
        let in_beat = slot % per_beat;
        let on_free_beat = level == ADVANCED && in_beat == 0 && !bass_at.contains_key(&slot);
        if in_beat != offbeat && !on_free_beat {
            continue;
        }
        let low = fill_low.max(current + 3);
        let high = fill_high.min(sounding_melody.get(&slot).copied().unwrap_or(127) - 2);
        let tones = chord_tones(slot / chord_span);
        let mut options: Vec<i32> = Vec::new();
        for pc in &tones {
            options.extend((low..high + 1).filter(|p| p.rem_euclid(12) == *pc));
        }
        options.sort_unstable();
        if !options.is_empty() {
            let turn = slot / per_beat + on_free_beat as i32;
            fills.insert(slot, options[turn as usize % options.len()]);
        }
    }

    // accompaniment voice: each note rings until the next one
    let mut accompaniment: Vec<(i32, i32, Role)> = bass_at
        .iter()
        .map(|(s, p)| (*s, *p, Role::Bass))
        .chain(fills.iter().map(|(s, p)| (*s, *p, Role::Chord)))
        .collect();
    accompaniment.sort_by_key(|(slot, pitch, role)| (*slot, *pitch, *role == Role::Bass));
    for (i, (slot, pitch, role)) in accompaniment.iter().enumerate() {
        let next = if i + 1 < accompaniment.len() {
            accompaniment[i + 1].0
        } else {
            slot + per_beat
        };
        let dur = (next - slot).min(chord_span).max(1);
        if sounding_melody.get(slot) == Some(pitch) {
            continue;
        }
        notes.push(TabNote::new(
            *slot,
            dur,
            *pitch,
            *role,
            if *role == Role::Bass { 0.75 } else { 0.55 },
        ));
    }

    Arrangement {
        notes,
        melody_from,
        bass_from,
        octave: shift.div_euclid(12),
        melody_notes: mel_slots.len(),
        bass_notes: bass_at.len(),
    }
}
