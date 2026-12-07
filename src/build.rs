//! Builds the tablature from an analysis and the settings. Instant compared to the
//! analysis: changing a setting (tuning, capo, level, metre...) only reruns this.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use serde::Serialize;

use crate::analysis::{Analysis, Ordered};
use crate::arrange::{self, arrange_fingerstyle, BEGINNER};
use crate::codes::{Message, NO_PLAYABLE_NOTES, NO_USABLE_NOTES, WARN_BELOW_TUNING, WARN_FEW_NOTES, WARN_SHAKY_MELODY};
use crate::edits::{BassFrom, Change, EditState, MelodyFrom, Voices};
use crate::fingering::{self, Fingerer, Grid, Guitar, Role, TabNote, STANDARD_TUNING, TUNINGS};
use crate::lead::lead_notes;
use crate::melody::main_line;
use crate::note::{credible_melody, estimate_key, Note};
use crate::num::{bar_length, common_phase, diff, median, round_n, steady_beats};
use crate::options::{Options, AUTO, FAITHFUL, FINGERSTYLE};
use crate::render;

/// Beyond this, the user is asked to pick an excerpt.
pub const MAX_MINUTES: u32 = 12;
pub const SCHEMA: u32 = 3;

const GUITAR: &str = "guitare";
const PIANO: &str = "piano";
const ENSEMBLE: &str = "ensemble";
const SINGING: &str = "Singing Voice";

/// What a level allows.
struct Limits {
    /// Last fret, counted from the capo.
    frets: i32,
    reach: i32,
    /// Shortest delay between two onsets (s).
    gap: f64,
    /// Notes struck together.
    together: usize,
    /// Price of an accompaniment note sacrificed to spare a hand shift.
    drop: f64,
    /// Time (s) the hand needs for a shift of more than four frets.
    shift: f64,
}

fn limits(level: &str) -> Limits {
    match level {
        arrange::BEGINNER => Limits {
            frets: 5,
            reach: 3,
            gap: 0.30,
            together: 2,
            drop: 1.5,
            shift: 1.0,
        },
        arrange::ADVANCED => Limits {
            frets: 14,
            reach: 4,
            gap: 0.13,
            together: 5,
            drop: 4.0,
            shift: 0.3,
        },
        _ => Limits {
            frets: 9,
            reach: 4,
            gap: 0.20,
            together: 3,
            drop: 2.5,
            shift: 0.5,
        },
    }
}

// ------------------------------------------------------------------ result

#[derive(Clone, Debug, Serialize)]
pub struct TuningInfo {
    pub id: String,
    pub strings: [i32; 6],
    pub auto: bool,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct KeyInfo {
    pub tonic: i32,
    pub major: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Difficulty {
    /// 0 easy, 1 medium, 2 hard.
    pub level: u8,
    pub attacks_per_second: f64,
    pub big_jumps: usize,
    pub fast_moves: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Instrument {
    pub name: String,
    pub notes: usize,
    pub selected: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct VoicesInfo {
    pub melody_from: Option<MelodyFrom>,
    pub bass_from: Option<BassFrom>,
    pub octave: Option<i64>,
    pub melody_notes: u64,
    pub bass_notes: u64,
    pub lead_notes: u64,
    pub rolled_chords: u64,
    pub harmonics: u64,
    pub dead_notes: u64,
    pub slurs: u64,
    pub slides: u64,
    pub dropped: i64,
}

impl From<&Voices> for VoicesInfo {
    fn from(v: &Voices) -> Self {
        VoicesInfo {
            melody_from: v.melody_from,
            bass_from: v.bass_from,
            octave: v.octave,
            melody_notes: v.melody_notes.unwrap_or(0),
            bass_notes: v.bass_notes.unwrap_or(0),
            lead_notes: v.lead_notes.unwrap_or(0),
            rolled_chords: v.rolled_chords.unwrap_or(0),
            harmonics: v.harmonics.unwrap_or(0),
            dead_notes: v.dead_notes.unwrap_or(0),
            slurs: v.slurs.unwrap_or(0),
            slides: v.slides.unwrap_or(0),
            dropped: v.dropped.unwrap_or(0),
        }
    }
}

/// `result.json`, also returned by the API.
#[derive(Clone, Debug, Serialize)]
pub struct BuildResult {
    pub schema: u32,
    pub title: String,
    pub options: Options,
    pub bpm: f64,
    pub ternary: bool,
    pub meter: String,
    pub capo: i32,
    pub tuning: TuningInfo,
    pub key: Option<KeyInfo>,
    pub notes: usize,
    pub bars: i32,
    pub highest_fret: i32,
    pub difficulty: Difficulty,
    pub start_time: f64,
    /// When each beat of the score falls in the recording (s), from the first bar on.
    pub beat_times: Vec<f64>,
    pub separated: bool,
    pub source: &'static str,
    pub mode_used: &'static str,
    pub has_percussion: bool,
    pub instruments: Vec<Instrument>,
    pub voices: VoicesInfo,
    pub edits: i64,
    pub can_undo: bool,
    pub can_redo: bool,
    pub bar_slots: i32,
    pub max_fret: i32,
    pub warnings: Vec<Message>,
    pub ascii: String,
    pub alphatex: String,
}

pub struct Built {
    pub result: BuildResult,
    pub state: EditState,
    pub midi: Vec<u8>,
}

impl Built {
    /// Writes tab.txt, tab.alphatex, tab.mid and notes.json into `dir`.
    pub fn write(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        self.state.save(dir)?;
        std::fs::write(dir.join("tab.txt"), &self.result.ascii)?;
        std::fs::write(dir.join("tab.alphatex"), &self.result.alphatex)?;
        std::fs::write(dir.join("tab.mid"), &self.midi)
    }
}

// ------------------------------------------------------------------ sources

fn pitched(instruments: &Ordered<f64>) -> f64 {
    instruments
        .0
        .iter()
        .filter(|(name, _)| name != "Drums")
        .map(|(_, n)| *n)
        .sum()
}

fn has_singing(instruments: Option<&Ordered<f64>>) -> bool {
    let Some(instruments) = instruments else { return false };
    let sung = instruments.get(SINGING).copied().unwrap_or(0.0);
    sung >= 24.0 && sung >= 0.03 * pitched(instruments)
}

/// True when the piece is played on guitar (one or two), without vocals. The model
/// sometimes takes a classical guitar for a piano or strings, so the guitar only has
/// to dominate clearly. "Drum" hits alone do not count: percussive guitar playing makes
/// some. A band led by a guitar gives itself away otherwise: a real bass line under a
/// drum kit, or a good share of distorted guitar.
fn is_solo_guitar(instruments: &Ordered<f64>) -> bool {
    let total = pitched(instruments);
    let count = |name: &str| instruments.get(name).copied().unwrap_or(0.0);
    let guitar: f64 = instruments
        .0
        .iter()
        .filter(|(name, _)| name.contains("Guitar") || name == "Bass")
        .map(|(_, n)| *n)
        .sum();
    let rhythm_section = count("Bass") >= 0.05 * total && count("Drums") >= 300.0;
    let electric = count("Guitar (distortion)") >= 0.12 * total;
    total >= 20.0 && guitar >= 0.6 * total && !has_singing(Some(instruments)) && !rhythm_section && !electric
}

fn is_solo_piano(instruments: &Ordered<f64>) -> bool {
    let total = pitched(instruments);
    let piano: f64 = instruments
        .0
        .iter()
        .filter(|(name, _)| name.contains("Piano"))
        .map(|(_, n)| *n)
        .sum();
    total >= 20.0 && piano >= 0.6 * total && !has_singing(Some(instruments))
}

struct Sources<'a> {
    source: &'static str,
    separated: bool,
    confidence: Option<f64>,
    instruments: Vec<Instrument>,
    everything: Cow<'a, [Note]>,
    harmony: Cow<'a, [Note]>,
    bass: Option<Cow<'a, [Note]>>,
    melody: Option<Cow<'a, [Note]>>,
    /// Notes of the instrument leading each passage, when the analysis can tell.
    lead: Option<Vec<Note>>,
    exact: Cow<'a, [Note]>,
}

fn by_time(notes: &mut [Note]) {
    notes.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.pitch.cmp(&b.pitch)));
}

/// Chooses where notes come from, given what plays in the piece and the settings:
/// - solo guitar or solo piano: the specialised model; melody and bass are voices of
///   the same instrument;
/// - several instruments: separated vocals, bass and accompaniment; when the user
///   picked instruments, only their notes are kept.
fn sources<'a>(analysis: &'a Analysis, opts: &Options) -> Sources<'a> {
    let stored = |key: &str| analysis.stored(key);
    let separated = analysis.separated;
    let instruments = analysis.instruments.as_ref();
    let track = |name: &str| -> &'a [Note] { analysis.tracks.get(name).and_then(|t| t.as_deref()).unwrap_or(&[]) };

    let mut source = ENSEMBLE;
    if opts.source == GUITAR && stored(GUITAR).is_some() {
        source = GUITAR;
    } else if opts.source == PIANO && stored(PIANO).is_some() {
        source = PIANO;
    } else if opts.source == AUTO {
        match instruments.filter(|i| !i.0.is_empty()) {
            Some(instruments) => {
                if is_solo_guitar(instruments) && stored(GUITAR).is_some() {
                    source = GUITAR;
                } else if is_solo_piano(instruments) && stored(PIANO).is_some() {
                    source = PIANO;
                }
            }
            None if stored(GUITAR).is_some() => {
                if let Some(shares) = analysis.shares.as_ref().filter(|s| !s.is_empty()) {
                    let melody = shares.get("melodie").copied().unwrap_or(1.0);
                    let accompaniment = shares.get("accompagnement").copied().unwrap_or(0.0);
                    if melody < 0.05 && accompaniment > 0.9 {
                        source = GUITAR;
                    }
                }
            }
            None => {}
        }
    }

    let chosen: Vec<&str> = if source == ENSEMBLE {
        opts.tracks
            .split('|')
            .filter(|name| analysis.tracks.get(name).is_some())
            .collect()
    } else {
        Vec::new()
    };
    let mut listing: Vec<(&str, usize)> = analysis
        .tracks
        .0
        .iter()
        .map(|(name, found)| (name.as_str(), found.as_ref().map_or(0, Vec::len)))
        .collect();
    listing.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let instruments_out = listing
        .into_iter()
        .filter(|(_, count)| *count >= 5)
        .map(|(name, notes)| Instrument {
            name: name.to_string(),
            notes,
            selected: chosen.is_empty() || chosen.contains(&name),
        })
        .collect();
    let mut out = Sources {
        source,
        separated,
        confidence: None,
        instruments: instruments_out,
        everything: Cow::Borrowed(&[]),
        harmony: Cow::Borrowed(&[]),
        bass: None,
        melody: None,
        lead: None,
        exact: Cow::Borrowed(&[]),
    };

    if source != ENSEMBLE {
        let notes = stored(source).unwrap_or(&[]);
        out.everything = Cow::Borrowed(notes);
        out.harmony = Cow::Borrowed(notes);
        out.exact = Cow::Borrowed(notes);
        return out;
    }

    if !chosen.is_empty() {
        let sung = Some(track(SINGING)).filter(|t| chosen.contains(&SINGING) && t.len() >= 12);
        let bass = Some(track("Bass")).filter(|t| chosen.contains(&"Bass") && t.len() >= 4);
        let mut pool: Vec<Note> = Vec::new();
        for name in chosen.iter().filter(|name| **name != SINGING && **name != "Bass") {
            pool.extend_from_slice(track(name));
        }
        by_time(&mut pool);
        let mut exact = pool.clone();
        exact.extend_from_slice(bass.unwrap_or(&[]));
        exact.extend_from_slice(sung.unwrap_or(&[]));
        by_time(&mut exact);
        let main = if pool.is_empty() { exact.clone() } else { pool };
        out.everything = Cow::Owned(main.clone());
        out.harmony = Cow::Owned(main);
        out.bass = bass.map(Cow::Borrowed);
        out.melody = sung.map(Cow::Borrowed);
        out.exact = Cow::Owned(exact);
        return out;
    }

    let everything = stored("tout").unwrap_or(&[]);
    let harmony = match stored("accompagnement") {
        Some(notes) if separated => notes,
        _ => everything,
    };
    let raw = |key: &str| analysis.notes.get(key).and_then(|n| n.as_deref());
    let bass = if separated { raw("basse") } else { None };
    // Sung melody: that of the model that recognises vocals. Without it (older
    // analyses), the line drawn from the "vocals" stem is only kept when it looks like
    // a melody; otherwise the melody is looked for among the instruments.
    let melody = if stored("chant").is_some() && has_singing(instruments) {
        stored("chant")
    } else if instruments.is_some() {
        None
    } else {
        out.confidence = analysis.melody_confidence;
        let melody = if separated { raw("melodie") } else { None };
        melody.filter(|m| m.is_empty() || credible_melody(m))
    };
    let first = if opts.separate && separated {
        harmony
    } else {
        everything
    };
    let exact = [first, everything, harmony]
        .into_iter()
        .find(|n| !n.is_empty())
        .unwrap_or(harmony);
    if analysis.salience {
        // the tune of the instruments: that of whichever leads each passage
        let candidates: Vec<&[Note]> = analysis
            .tracks
            .0
            .iter()
            .filter(|(name, _)| name != "Bass" && name != "Drums")
            .filter_map(|(_, notes)| notes.as_deref())
            .filter(|notes| notes.len() >= 5)
            .collect();
        let lead = lead_notes(&candidates, everything, analysis.duration);
        out.lead = (lead.len() >= 8).then_some(lead);
    }
    out.everything = Cow::Borrowed(everything);
    out.harmony = Cow::Borrowed(harmony);
    out.bass = bass.map(Cow::Borrowed);
    out.melody = melody.map(Cow::Borrowed);
    out.exact = Cow::Borrowed(exact);
    out
}

// ------------------------------------------------------------------ rhythm

const FRIENDLY_MAJOR: [i32; 5] = [0, 7, 2, 9, 4];
const FRIENDLY_MINOR: [i32; 3] = [9, 4, 2];

/// Smallest capo bringing the key back to open-chord positions.
fn auto_capo(key: Option<(i32, bool)>, tuning: &[i32; 6]) -> i32 {
    let Some((tonic, major)) = key else { return 0 };
    let relative = (tonic - (tuning[0] - 40)).rem_euclid(12);
    let friendly: &[i32] = if major { &FRIENDLY_MAJOR } else { &FRIENDLY_MINOR };
    (0..8)
        .find(|capo| friendly.contains(&(relative - capo).rem_euclid(12)))
        .unwrap_or(0)
}

struct Rhythm {
    times: Vec<f64>,
    per_bar: i32,
    phase: i32,
    ternary: bool,
    bpm: f64,
}

/// Whether beats divide in three. Judged on every set of notes the analysis holds (the
/// solo guitar reading, the bass, each instrument), because a triplet feel that is plain
/// on one clean line drowns in the onsets of a whole mix.
fn ternary_feel(analysis: &Analysis, beats: &[f64], used: &[f64]) -> bool {
    let starts = |notes: &[Note]| notes.iter().map(|n| n.start).collect::<Vec<f64>>();
    let mut sets = vec![used.to_vec()];
    sets.extend(
        [GUITAR, "basse"]
            .iter()
            .filter_map(|key| analysis.stored(key))
            .map(starts),
    );
    sets.extend(
        analysis
            .tracks
            .0
            .iter()
            .filter_map(|(_, notes)| notes.as_deref())
            .filter(|notes| notes.len() >= 150)
            .map(starts),
    );
    let (mut binary, mut ternary) = (f64::INFINITY, f64::INFINITY);
    for set in &sets {
        let Some((two, three)) = fingering::division_fit(beats, set) else {
            continue;
        };
        if three <= 0.7 && three <= 0.75 * two {
            ternary = ternary.min(three);
        }
        if two <= 0.7 && two <= 0.75 * three {
            binary = binary.min(two);
        }
    }
    ternary < binary
}

/// Seconds; past this, three tracked beats are a bar of 3/4, not one beat of 6/8.
const SLOWEST_TERNARY_BEAT: f64 = 1.0;

/// Beats, beats per bar, first downbeat and ternary feel, from the detection and the
/// corrections asked for.
fn resolve_rhythm(analysis: &Analysis, opts: &Options, onsets: &[f64]) -> Rhythm {
    let mut times = analysis.beats.times.clone();
    let mut down = analysis.beats.downbeats.clone();
    let mut per_bar = analysis.beats.per_bar;
    if let Some((steady, moved)) = steady_beats(&times, &down) {
        // the bar length was counted over the beats as detected: count it again
        per_bar = bar_length(&moved).unwrap_or(per_bar);
        times = steady;
        down = moved;
    }

    let regroup = |times: &mut Vec<f64>, down: &mut Vec<i64>, by: i64| {
        let phase = common_phase(down, by);
        *times = times
            .iter()
            .skip(phase as usize)
            .step_by(by as usize)
            .copied()
            .collect();
        *down = down
            .iter()
            .filter(|i| (**i - phase).rem_euclid(by) == 0)
            .map(|i| (i - phase).div_euclid(by))
            .collect();
    };

    if opts.tempo == "double" && times.len() >= 2 {
        let middles: Vec<f64> = times.windows(2).map(|w| (w[0] + w[1]) / 2.0).collect();
        times.extend(middles);
        times.sort_by(f64::total_cmp);
        for i in &mut down {
            *i *= 2;
        }
    } else if opts.tempo == "moitie" && times.len() >= 8 {
        regroup(&mut times, &mut down, 2);
    }

    let ternary;
    if let Some((beats, feel)) = opts.meter() {
        per_bar = beats as i64;
        ternary = feel;
    } else {
        let feel = ternary_feel(analysis, &times, onsets);
        if per_bar == 6 && !feel && times.len() >= 12 && 3.0 * median(diff(&times)) > SLOWEST_TERNARY_BEAT {
            // six slow beats: two bars of 3/4 rather than a 6/8 with a beat that long
            per_bar = 3;
            ternary = false;
        } else if per_bar == 6 && !feel && times.len() >= 12 {
            // the tracker counted the eighths of a 6/8 bar: group them by three
            regroup(&mut times, &mut down, 3);
            per_bar = 2;
            ternary = true;
        } else {
            if per_bar <= 1 || per_bar > 6 || (per_bar == 2 && !feel) || ((per_bar == 5 || per_bar == 6) && feel) {
                per_bar = 4;
            }
            ternary = feel;
        }
    }
    let phase = common_phase(&down, per_bar);
    if times.len() < 2 {
        let stop = analysis.duration.max(4.0) + 0.5;
        let count = ((stop - 0.0) / 0.5).ceil().max(0.0) as usize;
        times = (0..count).map(|i| 0.0 + i as f64 * 0.5).collect();
    }
    // tempo: the median gap between beats (a mean would be skewed by an intro silence)
    let bpm = 60.0 / median(diff(&times)).max(1e-6);
    Rhythm {
        times,
        per_bar: per_bar as i32,
        phase: phase as i32,
        ternary,
        bpm,
    }
}

// ------------------------------------------------------------------ playability

/// Unplayable shifts: the hand moves by more than four frets between two onsets less
/// than `limit` seconds apart. Returns the (onset, next onset) pairs.
pub fn fast_moves(notes: &[TabNote], grid: &Grid, limit: f64) -> Vec<(i32, i32)> {
    let mut hands: BTreeMap<i32, i32> = BTreeMap::new();
    for n in notes {
        if n.fret > 0 && !n.dead && !n.harmonic {
            let hand = hands.entry(n.slot).or_insert(99);
            *hand = (*hand).min(n.fret);
        }
    }
    let order: Vec<(i32, i32)> = hands.into_iter().collect();
    order
        .windows(2)
        .filter(|w| (w[0].1 - w[1].1).abs() > 4 && grid.time(w[1].0) - grid.time(w[0].0) < limit - 1e-3)
        .map(|w| (w[0].0, w[1].0))
        .collect()
}

/// Chooses fingerings, then checks that the hand has time for every shift. Where it
/// has not, the chord is thinned (the melody, else the highest note, is kept) and
/// fingerings are computed again: a lone note can almost always be played in place.
fn playable(notes: Vec<TabNote>, grid: &Grid, fingerer: &mut Fingerer, limit: f64) -> Vec<TabNote> {
    const KEEP: [Role; 3] = [Role::Lead, Role::Melody, Role::Bass];
    const MELODIC: [Role; 2] = [Role::Lead, Role::Melody];
    let mut pending = notes;
    let mut fingered = fingerer.assign(&pending);
    for _ in 0..3 {
        let moves = fast_moves(&fingered, grid, limit);
        if moves.is_empty() {
            break;
        }
        let mut groups: BTreeMap<i32, Vec<&TabNote>> = BTreeMap::new();
        for n in fingered.iter().filter(|n| !n.dead) {
            groups.entry(n.slot).or_default().push(n);
        }
        let group = |slot: i32| groups.get(&slot).map(Vec::as_slice).unwrap_or(&[]);
        let mut drop: HashSet<(i32, i32)> = HashSet::new();
        for (a, b) in moves {
            // first the arrival chord, else the departure one; first accompaniment
            // notes, and when none is left, the bass: the melody comes before all
            let mut thinned = false;
            for (slot, roles) in [(b, &KEEP[..]), (a, &KEEP[..]), (b, &MELODIC[..]), (a, &MELODIC[..])] {
                let group = group(slot);
                if group.is_empty() {
                    continue;
                }
                let mut kept: Vec<&TabNote> = group.iter().copied().filter(|n| roles.contains(&n.role)).collect();
                if kept.is_empty() {
                    let mut top = group[0];
                    for n in group {
                        if n.pitch > top.pitch {
                            top = n;
                        }
                    }
                    kept.push(top);
                }
                let extra: Vec<(i32, i32)> = group
                    .iter()
                    .filter(|n| kept.iter().all(|k| !std::ptr::eq(**n, *k as &TabNote)))
                    .map(|n| (n.slot, n.pitch))
                    .collect();
                if !extra.is_empty() {
                    drop.extend(extra);
                    thinned = true;
                    break;
                }
            }
            if thinned {
                continue;
            }
            // two lone notes too far apart: the one that is not the melody gives way
            for slot in [b, a] {
                let here = group(slot);
                let other = group(if slot == b { a } else { b });
                if !here.is_empty()
                    && here.iter().all(|n| !MELODIC.contains(&n.role))
                    && other.iter().any(|n| MELODIC.contains(&n.role))
                {
                    drop.extend(here.iter().map(|n| (n.slot, n.pitch)));
                    break;
                }
            }
        }
        if drop.is_empty() {
            break;
        }
        pending.retain(|n| !drop.contains(&(n.slot, n.pitch)));
        fingered = fingerer.assign(&pending);
    }
    fingered
}

// ------------------------------------------------------------------ build

/// What does not depend on the tuning.
struct Stage<'a> {
    src: Sources<'a>,
    mode: &'static str,
    used: Vec<Note>,
    grid: Grid,
    ternary: bool,
    bpm: f64,
    key: Option<(i32, bool)>,
    shaky_melody: bool,
}

fn prepare<'a>(analysis: &'a Analysis, opts: &Options) -> Result<Stage<'a>, Message> {
    let src = sources(analysis, opts);
    // automatic mode: a solo guitar is transcribed as is; everything else (song, band,
    // orchestra, piano) is rearranged for one guitar
    let mode = match opts.mode.as_str() {
        FAITHFUL => FAITHFUL,
        FINGERSTYLE => FINGERSTYLE,
        _ if src.source == GUITAR => FAITHFUL,
        _ => FINGERSTYLE,
    };
    let bass = src.bass.as_deref().unwrap_or(&[]);
    let melody = src.melody.as_deref().unwrap_or(&[]);
    let used: Vec<Note> = if mode == FAITHFUL {
        src.exact.to_vec()
    } else {
        [&src.harmony[..], melody, bass].concat()
    };
    if used.is_empty() {
        return Err(Message::new(NO_USABLE_NOTES));
    }
    let backing: Vec<Note> = [&src.harmony[..], bass].concat();
    let onsets: Vec<f64> = (if backing.is_empty() { &used } else { &backing })
        .iter()
        .map(|n| n.start)
        .collect();
    let rhythm = resolve_rhythm(analysis, opts, &onsets);
    let end = used.iter().map(|n| n.end).fold(f64::NEG_INFINITY, f64::max);
    let mut grid = Grid::new(&rhythm.times, end, rhythm.per_bar, rhythm.phase, rhythm.ternary);
    let resolution = if opts.level == BEGINNER && opts.grid == AUTO {
        "croche"
    } else {
        opts.grid.as_str()
    };
    grid.calibrate(&onsets, resolution);
    grid.align(used.iter().map(|n| n.start).fold(f64::INFINITY, f64::min));

    let key = estimate_key(&backing).or_else(|| estimate_key(&used));
    let shaky_melody = mode == FINGERSTYLE && src.melody.is_some() && src.confidence.is_some_and(|c| c < 0.3);
    Ok(Stage {
        src,
        mode,
        used,
        grid,
        ternary: rhythm.ternary,
        bpm: rhythm.bpm,
        key,
        shaky_melody,
    })
}

struct Tab {
    notes: Vec<TabNote>,
    state: EditState,
    guitar: Guitar,
    capo: i32,
    warnings: Vec<Message>,
}

struct Measures {
    big_jumps: usize,
    per_second: f64,
    highest_fret: i32,
    fast_moves: usize,
}

fn measure(notes: &[TabNote], grid: &Grid, limits: &Limits) -> Measures {
    let highest_fret = notes.iter().map(|n| n.fret).filter(|f| *f > 0).max().unwrap_or(0);
    let attack_slots: BTreeSet<i32> = notes.iter().map(|n| n.slot).collect();
    let (first, last) = (*attack_slots.first().unwrap_or(&0), *attack_slots.last().unwrap_or(&0));
    let span = (grid.time(last) - grid.time(first)).max(1e-6);
    let mut hands: BTreeMap<i32, i32> = BTreeMap::new();
    for n in notes.iter().filter(|n| n.fret > 0) {
        let hand = hands.entry(n.slot).or_insert(n.fret);
        *hand = (*hand).min(n.fret);
    }
    let hands: Vec<i32> = hands.into_values().collect();
    Measures {
        big_jumps: hands.windows(2).filter(|w| (w[0] - w[1]).abs() > 4).count(),
        per_second: attack_slots.len() as f64 / span,
        highest_fret,
        fast_moves: fast_moves(notes, grid, limits.shift).len(),
    }
}

fn tablature(
    analysis: &Analysis,
    opts: &Options,
    stage: &Stage,
    tuning_key: &str,
    edited: Option<EditState>,
    change: Option<&Change>,
) -> Result<Tab, Message> {
    let src = &stage.src;
    let grid = &stage.grid;
    let tuning = fingering::tuning(tuning_key).unwrap_or(STANDARD_TUNING);
    let capo = if opts.capo == AUTO {
        auto_capo(stage.key, &tuning)
    } else {
        opts.capo.parse().unwrap_or(0)
    };
    let limits = limits(&opts.level);
    let guitar = Guitar {
        tuning,
        capo,
        last_fret: (capo + limits.frets).min(20),
        comfort_fret: (limits.frets - 2).max(3),
        reach: limits.reach,
    };
    let mut warnings = Vec::new();

    if let Some(mut state) = edited {
        if let Some(change) = change {
            state = state.apply(change, &guitar, grid)?;
        }
        let notes = state.notes.clone();
        if notes.is_empty() {
            return Err(Message::new(NO_PLAYABLE_NOTES));
        }
        if notes.len() < 8 {
            warnings.push(Message::new(WARN_FEW_NOTES));
        }
        state.voices = Some(state.voices.unwrap_or_default());
        return Ok(Tab {
            notes,
            state,
            guitar,
            capo,
            warnings,
        });
    }

    let mut voices = Voices::default();
    let mut notes;
    if stage.mode == FINGERSTYLE {
        let octave = if opts.octave == AUTO {
            None
        } else {
            opts.octave.parse().ok()
        };
        let arranged = arrange_fingerstyle(
            src.melody.as_deref(),
            src.bass.as_deref(),
            &src.harmony,
            grid,
            &guitar,
            &opts.level,
            octave,
            stage.key,
            stage.shaky_melody,
            src.lead.as_deref().unwrap_or(&src.everything),
        );
        voices.melody_from = Some(arranged.melody_from);
        voices.bass_from = Some(arranged.bass_from);
        voices.octave = Some(arranged.octave as i64);
        voices.melody_notes = Some(arranged.melody_notes as u64);
        voices.bass_notes = Some(arranged.bass_notes as u64);
        notes = arranged.notes;
    } else {
        // exact notes: the main melody is found so that it is never sacrificed when
        // the part is thinned
        let used = &stage.used;
        let mut lead = vec![false; used.len()];
        for i in main_line(used, Some(guitar.open()[1] + 2)) {
            lead[i] = true;
        }
        let hints = (src.source == GUITAR && analysis.guitar_features.len() == used.len())
            .then_some(analysis.guitar_features.as_slice());
        notes = fingering::quantize(used, grid, &guitar, &lead, src.source == GUITAR, hints);
    }
    if src.source == GUITAR {
        let low = stage.used.iter().filter(|n| n.pitch < guitar.low()).count();
        if low as f64 >= (0.03 * stage.used.len() as f64).max(4.0) {
            warnings.push(Message::new(WARN_BELOW_TUNING));
        }
    }
    notes = fingering::simplify(notes, grid, limits.gap, limits.together);
    fingering::tidy_durations(&mut notes, grid);
    let before = notes.len();
    // a harmonic needs a quarter of a second free before and after; none for beginners
    let slot_seconds = 60.0 / stage.bpm / grid.per_beat as f64;
    let harmonic_gap = (opts.level != BEGINNER).then(|| ((0.25 / slot_seconds).ceil() as i32).max(2));
    let mut fingerer = Fingerer::new(
        guitar,
        Some(limits.drop),
        harmonic_gap,
        Some((slot_seconds, limits.shift)),
    );
    notes = playable(notes, grid, &mut fingerer, limits.shift);
    voices.dropped = Some(before as i64 - notes.len() as i64);
    let (slurs, slides) = fingering::mark_techniques(&mut notes, grid);
    voices.slurs = Some(slurs as u64);
    voices.slides = Some(slides as u64);
    if opts.percussion && stage.mode == FAITHFUL && src.source == GUITAR && !analysis.percussion.is_empty() {
        notes = fingering::add_percussion(notes, &analysis.percussion, grid, &guitar);
    }
    voices.dead_notes = Some(notes.iter().filter(|n| n.dead).count() as u64);
    if stage.mode == FAITHFUL {
        voices.lead_notes = Some(notes.iter().filter(|n| n.role == Role::Lead).count() as u64);
        let rolled: HashSet<i32> = notes.iter().filter(|n| n.rolled != 0).map(|n| n.slot).collect();
        voices.rolled_chords = Some(rolled.len() as u64);
    }
    voices.harmonics = Some(notes.iter().filter(|n| n.harmonic).count() as u64);
    if notes.is_empty() {
        return Err(Message::new(NO_PLAYABLE_NOTES));
    }
    if notes.len() < 8 {
        warnings.push(Message::new(WARN_FEW_NOTES));
    }
    let state = EditState::fresh(notes.clone(), voices, tuning_key);
    Ok(Tab {
        notes,
        state,
        guitar,
        capo,
        warnings,
    })
}

/// Best tuning for a solo guitar piece: the one leaving the fewest notes under the low
/// string, then asking for the fewest hand shifts and sacrificed notes. Standard tuning
/// is only left for a clear gain: this is an estimate, not a measure of the tuning
/// really used in the recording.
fn best_tuning(analysis: &Analysis, opts: &Options, stage: &Stage) -> &'static str {
    let played: Vec<i32> = analysis.stored(GUITAR).unwrap_or(&[]).iter().map(|n| n.pitch).collect();
    // without notes lower than the E string, nothing hints at another tuning
    if played.iter().filter(|p| **p < STANDARD_TUNING[0]).count() < 3 {
        return "standard";
    }
    let limits = limits(&opts.level);
    let mut scores: Vec<(&'static str, f64)> = Vec::new();
    for (name, strings) in TUNINGS {
        let Ok(tab) = tablature(analysis, opts, stage, name, None, None) else {
            continue;
        };
        let below = played.iter().filter(|p| **p < strings[0] + tab.capo).count();
        let dropped = tab.state.voices.as_ref().and_then(|v| v.dropped).unwrap_or(0);
        let jumps = measure(&tab.notes, &stage.grid, &limits).big_jumps;
        scores.push((name, (10 * below + jumps) as f64 + 0.5 * dropped as f64));
    }
    let Some(mut best) = scores.first().copied() else {
        return "standard";
    };
    for score in &scores {
        if score.1 < best.1 {
            best = *score;
        }
    }
    match scores.iter().find(|s| s.0 == "standard") {
        Some(standard) if best.1 >= 0.7 * standard.1 - 2.0 => "standard",
        _ => best.0,
    }
}

/// Builds the tablature.
///
/// `edited`: state of the manual edits (see `edits`). When given, notes are not computed
/// again: they are those of the state, possibly transformed by `change`; only rendering
/// and difficulty measures are redone.
pub fn build(
    analysis: &Analysis,
    opts: &Options,
    title: &str,
    edited: Option<EditState>,
    change: Option<&Change>,
) -> Result<Built, Message> {
    let mut warnings = analysis.warnings.clone();
    let stage = prepare(analysis, opts)?;
    let tuning_key: String = if opts.tuning != AUTO {
        opts.tuning.clone()
    } else if let Some(state) = &edited {
        state
            .tuning
            .clone()
            .filter(|t| fingering::tuning(t).is_some())
            .unwrap_or_else(|| "standard".into())
    } else if stage.src.source == GUITAR {
        best_tuning(analysis, opts, &stage).into()
    } else {
        "standard".into()
    };
    if stage.shaky_melody {
        warnings.push(Message::new(WARN_SHAKY_MELODY));
    }
    let tab = tablature(analysis, opts, &stage, &tuning_key, edited, change)?;
    warnings.extend(tab.warnings);
    let (notes, grid, guitar, bpm) = (&tab.notes, &stage.grid, &tab.guitar, stage.bpm);

    let ascii = render::to_ascii(notes, bpm, title, grid, guitar);
    let alphatex = render::to_alphatex(notes, bpm, title, grid, guitar);
    let midi = render::to_midi(notes, bpm, grid);

    let (top, bottom) = grid.signature();
    let limits = limits(&opts.level);
    let m = measure(notes, grid, &limits);
    let score = (m.per_second > 2.6) as usize
        + (m.per_second > 4.2) as usize
        + (m.highest_fret > 7) as usize
        + (m.big_jumps > 6) as usize;
    let result = BuildResult {
        schema: SCHEMA,
        title: title.to_string(),
        options: opts.clone(),
        bpm: round_n(bpm, 1),
        ternary: stage.ternary,
        meter: format!("{top}/{bottom}"),
        capo: tab.capo,
        tuning: TuningInfo {
            id: tuning_key,
            strings: guitar.tuning,
            auto: opts.tuning == AUTO,
        },
        key: stage.key.map(|(tonic, major)| KeyInfo { tonic, major }),
        notes: notes.len(),
        bars: render::count_bars(notes, grid.bar),
        highest_fret: m.highest_fret,
        difficulty: Difficulty {
            level: [0, 1, 1, 2, 2][score],
            attacks_per_second: round_n(m.per_second, 1),
            big_jumps: m.big_jumps,
            fast_moves: m.fast_moves,
        },
        start_time: round_n(grid.time(0), 3),
        beat_times: {
            let last = notes.iter().map(|n| n.slot + n.duration).max().unwrap_or(0);
            (0..=last.max(0) / grid.per_beat + 1)
                .map(|beat| round_n(grid.time(beat * grid.per_beat), 3))
                .collect()
        },
        separated: stage.src.separated,
        source: stage.src.source,
        mode_used: stage.mode,
        has_percussion: !analysis.percussion.is_empty(),
        instruments: stage.src.instruments.clone(),
        voices: VoicesInfo::from(tab.state.voices.as_ref().unwrap_or(&Voices::default())),
        edits: tab.state.edits,
        can_undo: !tab.state.undo.is_empty(),
        can_redo: !tab.state.redo.is_empty(),
        bar_slots: grid.bar,
        max_fret: guitar.frets(),
        warnings,
        ascii,
        alphatex,
    };
    Ok(Built {
        result,
        state: tab.state,
        midi,
    })
}
