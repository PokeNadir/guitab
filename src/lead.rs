//! Which instrument carries the tune, passage by passage.
//!
//! In a band or an orchestra the melody is a line played by one instrument at a time,
//! and it passes from one to another. Looking for "the high, continuous line" among all
//! the notes of the mix found two fifths of a known lead line on real songs; choosing
//! the leading instrument first, from how much its notes stand out in the recording,
//! found four fifths.

use crate::note::Note;

/// Seconds a passage is judged over, and the step between two passages.
const WINDOW: f64 = 4.0;
const STEP: f64 = 1.0;
/// Cells a passage is cut into to measure how much of it an instrument fills.
const CELLS: usize = 80;
/// A note counts for this long at most: a held pad should not pass for a busy line.
const LONGEST: f64 = 2.0;
/// What changing instrument costs, in typical passage scores: the lead does not flicker.
const SWITCH: f64 = 0.6;
/// Notes held at once, on average, up to which an instrument is playing a line. On an
/// orchestra heard as one section the figure is around four; on a lead voice, one.
const ONE_LINE: f64 = 2.5;
/// Bounds on what is examined: an analysis may come from an imported file.
const MOST_TRACKS: usize = 64;
const LONGEST_PIECE: f64 = 3600.0;

/// Score of one instrument over one passage (how much it stands out, how much of the
/// passage it fills, how high it plays and how close to a single line it stays), and
/// how many notes it holds at once there.
/// `notes` are sorted by start.
fn passage_score(notes: &[Note], from: f64) -> (f64, f64) {
    let to = from + WINDOW;
    // a note counts for LONGEST at most: only those started shortly before can still sound
    let first = notes.partition_point(|n| n.start <= from - LONGEST);
    let last = notes.partition_point(|n| n.start < to);
    let mut cells = [0u32; CELLS];
    let (mut held, mut salience, mut pitch, mut count) = (0.0, 0.0, 0.0, 0);
    for n in &notes[first..last] {
        let end = n.end.min(n.start + LONGEST);
        if end <= from {
            continue;
        }
        let (a, b) = (n.start.max(from) - from, end.min(to) - from);
        let first = ((a * CELLS as f64 / WINDOW) as usize).min(CELLS - 1);
        let last = ((b * CELLS as f64 / WINDOW) as usize).clamp(first + 1, CELLS);
        for cell in &mut cells[first..last] {
            *cell += 1;
        }
        held += b - a;
        salience += n.velocity * (b - a);
        pitch += n.pitch as f64 * (b - a);
        count += 1;
    }
    if count < 2 || held <= 0.0 {
        return (0.0, 0.0);
    }
    let filled = cells.iter().filter(|c| **c > 0).count();
    let cover = filled as f64 / CELLS as f64;
    let voices = cells.iter().map(|c| *c as f64).sum::<f64>() / filled.max(1) as f64;
    let height = (1.0 + 0.03 * (pitch / held - 60.0)).max(0.2);
    (
        (salience / held) * (cover.min(0.8) / 0.8) * height / voices.sqrt(),
        voices,
    )
}

/// The notes among which to look for the tune, in time order: those of the leading
/// instrument of each passage when it plays a line; where the leader is a whole section
/// playing chords (an orchestra heard as "strings"), knowing who leads says nothing
/// about the tune, and all the notes of the mix (`everything`) are kept instead.
/// `tracks`: the notes of each instrument, their velocity being how much they stand
/// out in the recording. Empty when no instrument has enough notes to lead.
pub fn lead_notes(tracks: &[&[Note]], everything: &[Note], duration: f64) -> Vec<Note> {
    // sorted copies: each passage then looks only at the notes that can sound in it
    let sorted: Vec<Vec<Note>> = tracks
        .iter()
        .take(MOST_TRACKS)
        .map(|notes| {
            let mut notes: Vec<Note> = notes
                .iter()
                .filter(|n| n.start.is_finite() && n.end.is_finite())
                .copied()
                .collect();
            notes.sort_by(|a, b| a.start.total_cmp(&b.start));
            notes
        })
        .collect();
    let tracks: Vec<&[Note]> = sorted.iter().map(Vec::as_slice).collect();
    let end = tracks
        .iter()
        .flat_map(|t| t.iter())
        .map(|n| n.end)
        .fold(duration, f64::max)
        .clamp(0.0, LONGEST_PIECE);
    let passages = (end / STEP) as usize + 1;
    let judged: Vec<Vec<(f64, f64)>> = tracks
        .iter()
        .map(|notes| (0..passages).map(|w| passage_score(notes, w as f64 * STEP)).collect())
        .collect();
    let mut scores: Vec<Vec<f64>> = judged.iter().map(|row| row.iter().map(|j| j.0).collect()).collect();
    let mut positive: Vec<f64> = scores.iter().flatten().copied().filter(|s| *s > 0.0).collect();
    if positive.is_empty() {
        return Vec::new();
    }
    positive.sort_by(f64::total_cmp);
    let typical = positive[(positive.len() * 3 / 4).min(positive.len() - 1)];
    for row in &mut scores {
        for s in row {
            *s /= typical;
        }
    }

    // the best sequence of leaders: stay, or pay to hand over to another instrument
    let mut best: Vec<f64> = scores.iter().map(|row| row[0]).collect();
    let mut came_from: Vec<Vec<usize>> = vec![(0..tracks.len()).collect()];
    for w in 1..passages {
        let top = (0..best.len())
            .max_by(|a, b| best[*a].total_cmp(&best[*b]))
            .unwrap_or(0);
        let handed = best[top] - SWITCH;
        let mut links = Vec::with_capacity(best.len());
        for k in 0..best.len() {
            let (from, value) = if best[k] >= handed { (k, best[k]) } else { (top, handed) };
            links.push(from);
            best[k] = value + scores[k][w];
        }
        came_from.push(links);
    }
    let mut leader = vec![0usize; passages];
    leader[passages - 1] = (0..best.len())
        .max_by(|a, b| best[*a].total_cmp(&best[*b]))
        .unwrap_or(0);
    for w in (1..passages).rev() {
        leader[w - 1] = came_from[w][leader[w]];
    }

    // a note belongs to the passage centred on it
    let passage_of = |t: f64| (((t - WINDOW / 2.0) / STEP + 0.5).floor().max(0.0) as usize).min(passages - 1);
    let leads = |w: usize| judged[leader[w]][w].1 <= ONE_LINE;
    let mut lead = Vec::new();
    for (k, notes) in tracks.iter().enumerate() {
        lead.extend(
            notes
                .iter()
                .filter(|n| {
                    let w = passage_of(n.start);
                    leader[w] == k && leads(w)
                })
                .copied(),
        );
    }
    lead.extend(
        everything
            .iter()
            .filter(|n| n.start.is_finite() && !leads(passage_of(n.start)))
            .copied(),
    );
    lead.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.pitch.cmp(&b.pitch)));
    lead
}
