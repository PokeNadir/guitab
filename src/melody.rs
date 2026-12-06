//! Finding the main melody among notes played together.
//!
//! The melody is not "the highest note at each instant": an accompaniment arpeggio
//! sometimes climbs higher, and a detector occasionally invents a high note. The search
//! is for the *line* that is high, loud and continuous (dynamic programming over onsets).

use crate::note::Note;
use crate::num::py_sum;

/// Onsets considered simultaneous (s).
const TOGETHER: f64 = 0.045;
/// Onsets a line may step over.
const LOOKBACK: usize = 8;
/// Highest notes examined at each onset.
const CANDIDATES: usize = 3;
/// Cost of resuming the line after a long stretch without melody.
const RESTART: f64 = 0.6;

fn leap_cost(a: &Note, b: &Note) -> f64 {
    let d = (b.pitch - a.pitch).abs();
    let mut cost = if d <= 2 { 0.0 } else { 0.12 * (d - 2) as f64 };
    if d > 12 {
        cost += 0.25 * (d - 12) as f64;
    }
    if b.start - a.end > 1.5 {
        cost *= 0.5;
    }
    cost
}

/// The main melody: at most one note per onset. Returns indices into `notes`, in time
/// order. `floor`: pitch under which a note is never melody.
pub fn main_line(notes: &[Note], floor: Option<i32>) -> Vec<usize> {
    let mut pool: Vec<usize> = (0..notes.len())
        .filter(|i| floor.is_none_or(|f| notes[*i].pitch >= f))
        .collect();
    if pool.is_empty() {
        return Vec::new();
    }
    let mut velocities: Vec<f64> = pool.iter().map(|i| notes[*i].velocity).collect();
    velocities.sort_by(f64::total_cmp);
    let mut loud = velocities[velocities.len() / 2];
    if loud == 0.0 {
        loud = 1.0;
    }
    let level = |n: &Note| (n.velocity / loud).min(2.0);

    // groups of notes struck together, highest first
    pool.sort_by(|a, b| notes[*a].start.total_cmp(&notes[*b].start));
    let mut events: Vec<Vec<usize>> = Vec::new();
    for i in pool {
        match events.last_mut() {
            Some(e) if notes[i].start - notes[e[0]].start <= TOGETHER => e.push(i),
            _ => events.push(vec![i]),
        }
    }
    for e in &mut events {
        e.sort_by_key(|i| -notes[*i].pitch);
        e.truncate(CANDIDATES);
    }

    let rewards: Vec<Vec<f64>> = events
        .iter()
        .map(|e| {
            let top = notes[e[0]].pitch;
            e.iter()
                .map(|i| {
                    let n = &notes[*i];
                    1.0 + 0.6 * level(n) - 0.25 * (top - n.pitch) as f64 + 0.3 * ((n.end - n.start) / 0.4).min(1.0)
                })
                .collect()
        })
        .collect();

    // cost of ignoring an onset while the melody runs at pitch `line`: a note in the
    // melody register or above is only ignored when weak
    let tops: Vec<(i32, f64)> = events
        .iter()
        .map(|e| (notes[e[0]].pitch, 0.5 + 0.9 * level(&notes[e[0]])))
        .collect();
    let skip_cost = |x: usize, line: i32| -> f64 {
        let (top, weak) = tops[x];
        if top >= line - 2 {
            weak
        } else if top < line - 4 {
            0.05
        } else {
            0.3
        }
    };

    let mut best: Vec<Vec<f64>> = Vec::with_capacity(events.len());
    let mut back: Vec<Vec<Option<(usize, usize)>>> = Vec::with_capacity(events.len());
    // best line ending at or before each onset
    let mut prefix: Vec<(f64, (usize, usize))> = Vec::with_capacity(events.len());
    for (j, e) in events.iter().enumerate() {
        let mut scores = Vec::with_capacity(e.len());
        let mut links = Vec::with_capacity(e.len());
        for (c, ni) in e.iter().enumerate() {
            let n = &notes[*ni];
            let reward = rewards[j][c];
            let (mut top_score, mut top_link) = (reward, None);
            if j > LOOKBACK {
                let far = j - LOOKBACK - 1;
                let s = prefix[far].0 + reward - RESTART;
                if s > top_score {
                    top_score = s;
                    top_link = Some(prefix[far].1);
                }
            }
            for i in (j.saturating_sub(LOOKBACK)..j).rev() {
                for (k, mi) in events[i].iter().enumerate() {
                    let m = &notes[*mi];
                    let line = m.pitch.min(n.pitch);
                    let skipped = py_sum((i + 1..j).map(|x| skip_cost(x, line)));
                    let s = best[i][k] + reward - leap_cost(m, n) - skipped;
                    if s > top_score {
                        top_score = s;
                        top_link = Some((i, k));
                    }
                }
            }
            scores.push(top_score);
            links.push(top_link);
        }
        let mut k = 0;
        for (i, s) in scores.iter().enumerate() {
            if *s > scores[k] {
                k = i;
            }
        }
        let here = (scores[k], (j, k));
        let keep = match prefix.last() {
            Some(last) if here.0 < last.0 => *last,
            _ => here,
        };
        prefix.push(keep);
        best.push(scores);
        back.push(links);
    }

    let mut line = Vec::new();
    let mut link = prefix.last().map(|p| p.1);
    while let Some((j, k)) = link {
        line.push(events[j][k]);
        link = back[j][k];
    }
    line.reverse();
    line
}
