//! Detected notes and the small analyses made directly on them.

use serde::de::{Deserializer, Error};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    pub start: f64,
    pub end: f64,
    pub pitch: i32,
    pub velocity: f64,
}

impl<'de> Deserialize<'de> for Note {
    /// Stored as `[start, end, pitch, velocity]`.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let row = <Vec<f64>>::deserialize(d)?;
        if row.len() != 4 {
            return Err(D::Error::custom("a note is [start, end, pitch, velocity]"));
        }
        Ok(Note {
            start: row[0],
            end: row[1],
            pitch: row[2] as i32,
            velocity: row[3],
        })
    }
}

// Krumhansl key profiles: weight of each scale degree in a major / minor key.
const MAJOR: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

fn mean12(v: &[f64; 12]) -> f64 {
    let head = ((v[0] + v[1]) + (v[2] + v[3])) + ((v[4] + v[5]) + (v[6] + v[7]));
    (head + v[8] + v[9] + v[10] + v[11]) / 12.0
}

fn correlation(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    let (ma, mb) = (mean12(a), mean12(b));
    let scale = 1.0 / 11.0;
    let (mut aa, mut bb, mut ab) = (0.0, 0.0, 0.0);
    for i in 0..12 {
        let (x, y) = (a[i] - ma, b[i] - mb);
        aa += x * x;
        bb += y * y;
        ab += x * y;
    }
    (ab * scale) / (aa * scale).sqrt() / (bb * scale).sqrt()
}

/// Likely key: (tonic 0..11, major?).
pub fn estimate_key(notes: &[Note]) -> Option<(i32, bool)> {
    if notes.len() < 12 {
        return None;
    }
    let mut histogram = [0.0f64; 12];
    for n in notes {
        histogram[n.pitch.rem_euclid(12) as usize] += (n.end - n.start) * n.velocity;
    }
    if histogram.iter().sum::<f64>() <= 0.0 {
        return None;
    }
    let mut best = None;
    let mut best_score = -2.0;
    for tonic in 0..12usize {
        for (major, profile) in [(true, &MAJOR), (false, &MINOR)] {
            let mut rolled = [0.0; 12];
            for i in 0..12 {
                rolled[(i + tonic) % 12] = profile[i];
            }
            let score = correlation(&histogram, &rolled);
            if score > best_score {
                best = Some((tonic as i32, major));
                best_score = score;
            }
        }
    }
    best
}

/// A real melody mostly moves by small intervals; a line that keeps leaping by more
/// than a fifth is leftover from other instruments.
pub fn credible_melody(notes: &[Note]) -> bool {
    if notes.len() < 8 {
        return false;
    }
    let mut ordered: Vec<&Note> = notes.iter().collect();
    ordered.sort_by(|a, b| a.start.total_cmp(&b.start));
    let leaps = ordered
        .windows(2)
        .filter(|w| (w[1].pitch - w[0].pitch).abs() > 7)
        .count();
    leaps as f64 <= 0.2 * (ordered.len() - 1) as f64
}

pub fn is_youtube_url(url: &str) -> bool {
    let url = url.trim();
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    let host = host.split(':').next().unwrap_or("").to_ascii_lowercase();
    host == "youtu.be" || host == "youtube.com" || host.ends_with(".youtube.com")
}
