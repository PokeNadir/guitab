//! Tablature output: plain text, alphaTex (display/playback) and MIDI.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::fingering::{Grid, Guitar, Role, TabNote};
use crate::num::round_i;

pub const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

/// Note value in sixteenths -> alphaTex notation.
fn value(sixteenths: i32) -> &'static str {
    match sixteenths {
        16 => "1",
        12 => "2{d}",
        8 => "2",
        6 => "4{d}",
        4 => "4",
        3 => "8{d}",
        2 => "8",
        _ => "16",
    }
}

/// Splits a length into note values (in sixteenths) that follow the reading of the bar:
/// in binary metre values fall on beat subdivisions; in ternary metre the beat is a
/// dotted quarter.
fn split(mut pos: i32, mut length: i32, ternary: bool, is_note: bool) -> Vec<i32> {
    let mut pieces = Vec::new();
    while length > 0 {
        let fits = |v: i32| -> bool {
            if v > length {
                return false;
            }
            if ternary {
                let in_beat = pos % 6;
                match v {
                    12 | 6 => in_beat == 0,
                    4 => in_beat == 0 || in_beat == 2,
                    3 => in_beat == 0 || in_beat == 3,
                    2 => pos % 2 == 0,
                    _ => v == 1,
                }
            } else {
                match v {
                    16 | 8 | 4 | 2 | 1 => pos % v == 0,
                    // a dotted value starts on a beat
                    12 | 6 | 3 => is_note && pos % 4 == 0,
                    _ => false,
                }
            }
        };
        let piece = [16, 12, 8, 6, 4, 3, 2, 1].into_iter().find(|v| fits(*v)).unwrap_or(1);
        pieces.push(piece);
        pos += piece;
        length -= piece;
    }
    pieces
}

pub fn count_bars(notes: &[TabNote], bar: i32) -> i32 {
    match notes.iter().map(|n| n.slot + n.duration).max() {
        Some(end) => (end + bar - 1).div_euclid(bar).max(0),
        None => 0,
    }
}

/// Effects of a note: let ring, harmonic, slur or slide to the next one, vibrato, bend.
fn effects(n: &TabNote) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !n.dead {
        parts.push("lr".into());
    }
    if n.harmonic {
        parts.push("nh".into());
    }
    if !n.link.as_str().is_empty() {
        parts.push(n.link.as_str().into());
    }
    if n.vibrato {
        parts.push("v".into());
    }
    if n.bend != 0 {
        parts.push(format!("b (0 {})", n.bend));
    }
    parts.join(" ")
}

/// Writes one voice, bar by bar.
fn voice_bars(notes: &[&TabNote], n_bars: i32, grid: &Grid) -> Vec<String> {
    let bar_len = grid.bar;
    let mut groups: BTreeMap<i32, Vec<&TabNote>> = BTreeMap::new();
    for n in notes {
        groups.entry(n.slot).or_default().push(n);
    }
    let slots: Vec<i32> = groups.keys().copied().collect();
    let mut bars: Vec<Vec<String>> = vec![Vec::new(); n_bars.max(0) as usize];

    // positions: (string, fret text, effects); None writes a rest
    let mut emit = |mut start: i32, mut length: i32, positions: Option<&[(i32, String, String)]>, roll: i32| {
        let mut tied = false;
        while length > 0 {
            let (bar, in_bar) = (start.div_euclid(bar_len), start.rem_euclid(bar_len));
            let chunk = length.min(bar_len - in_bar);
            for piece in split(in_bar, chunk, grid.ternary, positions.is_some()) {
                let mut value = value(piece).to_string();
                match positions {
                    None => bars[bar as usize].push(format!("r.{value}")),
                    Some(positions) => {
                        let frets: Vec<String> = positions
                            .iter()
                            .map(|(s, f, fx)| {
                                let fret = if tied && f != "x" { "-" } else { f.as_str() };
                                if tied || fx.is_empty() {
                                    format!("{fret}.{s}")
                                } else {
                                    format!("{fret}.{s}{{{fx}}}")
                                }
                            })
                            .collect();
                        let tok = if frets.len() == 1 {
                            frets[0].clone()
                        } else {
                            format!("({})", frets.join(" "))
                        };
                        // rolled chord: arpeggio arrow (ad = low to high)
                        if roll != 0 && !tied && frets.len() >= 3 {
                            let effect = if roll > 0 { "ad" } else { "au" };
                            // a dotted value already carries an effect: one brace group only
                            value = match value.strip_suffix('}') {
                                Some(head) => format!("{head} {effect}}}"),
                                None => format!("{value}{{{effect}}}"),
                            };
                        }
                        bars[bar as usize].push(format!("{tok}.{value}"));
                        tied = true;
                    }
                }
            }
            start += chunk;
            length -= chunk;
        }
    };

    let mut cursor = 0;
    let total = n_bars * bar_len;
    for (i, slot) in slots.iter().enumerate() {
        let slot = *slot;
        if slot < cursor || slot >= total {
            continue;
        }
        let group = &groups[&slot];
        let mut dur = group.iter().map(|n| n.duration).max().unwrap_or(1);
        if i + 1 < slots.len() {
            dur = dur.min(slots[i + 1] - slot);
        }
        dur = dur.min(total - slot).max(1);
        if slot > cursor {
            emit(cursor, slot - cursor, None, 0);
        }
        let mut positions: Vec<(i32, String, String)> = group
            .iter()
            .map(|n| {
                (
                    n.string,
                    if n.dead { "x".to_string() } else { n.fret.to_string() },
                    effects(n),
                )
            })
            .collect();
        positions.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
        let mut roll = 0i32;
        for n in group {
            if n.rolled.abs() > roll.abs() {
                roll = n.rolled;
            }
        }
        emit(slot, dur, Some(&positions), roll);
        cursor = slot + dur;
    }
    if cursor < total {
        emit(cursor, total - cursor, None, 0);
    }
    bars.into_iter().map(|b| b.join(" ")).collect()
}

/// `bpm`: beats per minute (in ternary metre the beat is a dotted quarter).
pub fn to_alphatex(notes: &[TabNote], bpm: f64, title: &str, grid: &Grid, guitar: &Guitar) -> String {
    let tuning_names: Vec<String> = guitar
        .tuning
        .iter()
        .rev()
        .map(|p| format!("{}{}", NOTE_NAMES[p.rem_euclid(12) as usize], p.div_euclid(12) - 1))
        .collect();
    let cleaned = title.replace('"', "'").replace('\\', "/");
    let mut safe_title = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if safe_title.is_empty() {
        safe_title = "Tablature".into();
    }
    let (top, bottom) = grid.signature();
    let quarter_bpm = if grid.ternary { bpm * 1.5 } else { bpm };
    let tempo = round_i(quarter_bpm).clamp(20, 400);
    let mut out = format!("\\title \"{safe_title}\"\n\\tempo {tempo}\n.\n");
    let _ = write!(
        out,
        "\\track \"Guitare\"\n\\staff{{tabs}}\n\\tuning {}\n",
        tuning_names.join(" ")
    );
    if guitar.capo != 0 {
        let _ = writeln!(out, "\\capo {}", guitar.capo);
    }
    let _ = writeln!(out, "\\ts {top} {bottom}");
    let n_bars = count_bars(notes, grid.bar);
    let upper: Vec<&TabNote> = notes.iter().filter(|n| n.voice() == 1).collect();
    let lower: Vec<&TabNote> = notes.iter().filter(|n| n.voice() == 2).collect();
    if lower.is_empty() || upper.is_empty() {
        let only = if upper.is_empty() { &lower } else { &upper };
        out.push_str(&voice_bars(only, n_bars, grid).join(" |\n"));
        out.push('\n');
        return out;
    }
    out.push_str("\\voice\n");
    out.push_str(&voice_bars(&upper, n_bars, grid).join(" |\n"));
    out.push_str("\n\\voice\n");
    out.push_str(&voice_bars(&lower, n_bars, grid).join(" |\n"));
    out.push('\n');
    out
}

fn ljust(text: &str, width: usize, fill: char) -> String {
    let mut out = text.to_string();
    for _ in text.chars().count()..width {
        out.push(fill);
    }
    out
}

/// Plain-text tablature. Three language-neutral header lines (title; tempo, metre, open
/// strings low to high and capo; grid resolution), a blank line, then the systems.
pub fn to_ascii(notes: &[TabNote], bpm: f64, title: &str, grid: &Grid, guitar: &Guitar) -> String {
    const WIDTH: usize = 3;
    const LINE_WIDTH: usize = 100;
    let bar_len = grid.bar.max(1) as usize;
    let n_bars = count_bars(notes, grid.bar) as usize;
    let mut cells = vec![vec![vec!["-".repeat(WIDTH); bar_len]; 6]; n_bars];
    for n in notes {
        let (bar, slot) = (n.slot.div_euclid(grid.bar), n.slot.rem_euclid(grid.bar));
        if bar < 0 || bar as usize >= n_bars {
            continue;
        }
        // an unset string (0) lands on the last row, as a negative index would
        let row = if n.string == 0 { 5 } else { (n.string - 1) as usize };
        if row >= 6 {
            continue;
        }
        let text = if n.dead {
            "x".to_string()
        } else if n.harmonic {
            format!("<{}>", n.fret)
        } else {
            n.fret.to_string()
        };
        cells[bar as usize][row][slot as usize] = ljust(&text, WIDTH, '-');
    }

    let mut names: Vec<String> = guitar
        .tuning
        .iter()
        .rev()
        .map(|p| NOTE_NAMES[p.rem_euclid(12) as usize].to_string())
        .collect();
    names[0] = names[0].to_lowercase();
    let pad = names.iter().map(|n| n.len()).max().unwrap_or(1);
    let (top, bottom) = grid.signature();
    let open: Vec<&str> = guitar
        .tuning
        .iter()
        .map(|p| NOTE_NAMES[p.rem_euclid(12) as usize])
        .collect();
    let mut header = format!("\u{2669} = {}   {top}/{bottom}   {}", round_i(bpm), open.join(" "));
    if guitar.capo != 0 {
        let _ = write!(header, "   capo {}", guitar.capo);
    }
    let mut lines = vec![
        title.to_string(),
        header,
        format!("1/16 \u{00d7} {bar_len}"),
        String::new(),
    ];
    let bars_per_line = ((LINE_WIDTH.saturating_sub(pad + 1)) / (bar_len * WIDTH + 2)).max(1);
    let mut first = 0;
    while first < n_bars {
        let chunk = first..(first + bars_per_line).min(n_bars);
        let mut numbers = " ".repeat(pad + 1);
        for b in chunk.clone() {
            numbers.push_str(&ljust(&(b + 1).to_string(), bar_len * WIDTH + 2, ' '));
        }
        lines.push(numbers);
        for (s, name) in names.iter().enumerate() {
            let mut row = ljust(name, pad, ' ');
            row.push('|');
            for b in chunk.clone() {
                row.push('-');
                for cell in &cells[b][s] {
                    row.push_str(cell);
                }
                row.push('|');
            }
            lines.push(row);
        }
        lines.push(String::new());
        first += bars_per_line;
    }
    lines.join("\n")
}

fn var_len(mut value: u32, out: &mut Vec<u8>) {
    let mut bytes = [0u8; 5];
    let mut n = 0;
    loop {
        bytes[n] = (value & 0x7f) as u8;
        n += 1;
        value >>= 7;
        if value == 0 {
            break;
        }
    }
    for i in (0..n).rev() {
        out.push(bytes[i] | if i > 0 { 0x80 } else { 0 });
    }
}

fn chunk(tag: &[u8; 4], body: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(tag);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
}

/// Standard MIDI file (format 1): a tempo track and one steel-guitar track.
pub fn to_midi(notes: &[TabNote], bpm: f64, grid: &Grid) -> Vec<u8> {
    const RESOLUTION: u16 = 220;
    let tempo = (bpm * if grid.ternary { 1.5 } else { 1.0 }).max(20.0);
    let ticks_per_second = RESOLUTION as f64 * tempo / 60.0;
    let tick = |seconds: f64| (seconds * ticks_per_second).round().max(0.0) as u32;
    let t0 = grid.time(0);

    // (tick, is note-on, pitch, velocity); note-offs sort first at equal ticks
    let mut events: Vec<(u32, bool, u8, u8)> = Vec::with_capacity(notes.len() * 2);
    for n in notes.iter().filter(|n| !n.dead) {
        let start = (grid.time(n.slot) - t0).max(0.0);
        let end = (grid.time(n.slot + n.duration) - t0).max(start + 0.05);
        let boost = if n.role == Role::Bass { 0.1 } else { 0.0 };
        let velocity = (50.0 + 70.0 * (n.velocity + boost).min(1.0)).clamp(1.0, 127.0) as u8;
        let pitch = n.pitch.clamp(0, 127) as u8;
        events.push((tick(start), true, pitch, velocity));
        events.push((tick(end).max(tick(start) + 1), false, pitch, 0));
    }
    events.sort_by_key(|e| (e.0, e.1));

    let mut conductor = Vec::new();
    let micros = (60_000_000.0 / tempo).round() as u32;
    conductor.extend_from_slice(&[0x00, 0xff, 0x51, 0x03]);
    conductor.extend_from_slice(&micros.to_be_bytes()[1..]);
    let (top, bottom) = grid.signature();
    conductor.extend_from_slice(&[
        0x00,
        0xff,
        0x58,
        0x04,
        top as u8,
        if bottom == 8 { 3 } else { 2 },
        24,
        8,
    ]);
    conductor.extend_from_slice(&[0x00, 0xff, 0x2f, 0x00]);

    let mut track = Vec::with_capacity(events.len() * 5 + 32);
    let name = b"Guitar";
    track.extend_from_slice(&[0x00, 0xff, 0x03, name.len() as u8]);
    track.extend_from_slice(name);
    track.extend_from_slice(&[0x00, 0xc0, 25]);
    let mut now = 0;
    for (at, on, pitch, velocity) in events {
        var_len(at - now, &mut track);
        now = at;
        track.extend_from_slice(&[if on { 0x90 } else { 0x80 }, pitch, velocity]);
    }
    track.extend_from_slice(&[0x00, 0xff, 0x2f, 0x00]);

    let mut out = Vec::with_capacity(track.len() + conductor.len() + 32);
    let mut header = Vec::with_capacity(6);
    header.extend_from_slice(&1u16.to_be_bytes());
    header.extend_from_slice(&2u16.to_be_bytes());
    header.extend_from_slice(&RESOLUTION.to_be_bytes());
    chunk(b"MThd", &header, &mut out);
    chunk(b"MTrk", &conductor, &mut out);
    chunk(b"MTrk", &track, &mut out);
    out
}
