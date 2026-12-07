//! Numeric helpers with the exact semantics of the reference implementation
//! (CPython floats and the handful of numpy functions it relied on).

/// `round(x)` / `np.round(x)`: nearest integer, ties to even.
pub fn round_i(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// `round(x, digits)`: correctly rounded decimal, ties to even.
pub fn round_n(x: f64, digits: usize) -> f64 {
    format!("{x:.digits$}").parse().unwrap_or(x)
}

/// Float `a % b` with the sign of the divisor.
pub fn fmod(a: f64, b: f64) -> f64 {
    let mut r = a % b;
    if r != 0.0 {
        if (b < 0.0) != (r < 0.0) {
            r += b;
        }
    } else {
        r = 0.0f64.copysign(b);
    }
    r
}

/// Float `a // b`.
pub fn floordiv(a: f64, b: f64) -> f64 {
    let m = a % b;
    let mut div = (a - m) / b;
    if m != 0.0 && (b < 0.0) != (m < 0.0) {
        div -= 1.0;
    }
    if div != 0.0 {
        let f = div.floor();
        if div - f > 0.5 {
            f + 1.0
        } else {
            f
        }
    } else {
        0.0f64.copysign(a / b)
    }
}

/// `np.interp(x, xp, fp)` for increasing `xp`.
pub fn interp(x: f64, xp: &[f64], fp: &[f64]) -> f64 {
    let n = xp.len();
    if n == 0 || x.is_nan() {
        return x;
    }
    if x > xp[n - 1] {
        return fp[n - 1];
    }
    if x < xp[0] {
        return fp[0];
    }
    let j = xp.partition_point(|v| *v <= x) - 1;
    if j == n - 1 || xp[j] == x {
        return fp[j];
    }
    let slope = (fp[j + 1] - fp[j]) / (xp[j + 1] - xp[j]);
    slope * (x - xp[j]) + fp[j]
}

/// `np.median`.
pub fn median(mut v: Vec<f64>) -> f64 {
    let n = v.len();
    if n == 0 {
        return f64::NAN;
    }
    v.sort_by(f64::total_cmp);
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// `np.diff`.
pub fn diff(v: &[f64]) -> Vec<f64> {
    v.windows(2).map(|w| w[1] - w[0]).collect()
}

/// `int(np.bincount(values % modulo, minlength=modulo).argmax())`, 0 when empty.
/// Seconds: no tracker follows a beat shorter than this (600 per minute).
const SHORTEST_BEAT: f64 = 0.1;
/// Beats `steady_beats` may put back, in one gap and in all.
const MOST_BEATS_ADDED: usize = 2_000;

/// One entry per beat. A tracker sometimes skips beats (the gap spans two or more) or
/// adds one (two short gaps make a beat); the grid counts one beat per entry, so either
/// squeezes or stretches the music written there. Returns the repaired beats and the
/// downbeat indices moved to match, or None when nothing had to change.
pub fn steady_beats(times: &[f64], downbeats: &[i64]) -> Option<(Vec<f64>, Vec<i64>)> {
    if times.len() < 4 {
        return None;
    }
    let gaps = diff(times);
    let typical = median(gaps.clone());
    // an analysis may come from an imported file: beats closer than any music has, or a
    // gap that would be filled with thousands of them, are left as they are
    if !(SHORTEST_BEAT..=60.0).contains(&typical) {
        return None;
    }
    let most = times.len() + MOST_BEATS_ADDED;
    // the beat length around gap `i`, from the neighbours that look like single beats
    let local = |i: usize| -> f64 {
        let near: Vec<f64> = gaps[i.saturating_sub(8)..(i + 9).min(gaps.len())]
            .iter()
            .copied()
            .filter(|g| (0.7 * typical..=1.4 * typical).contains(g))
            .collect();
        if near.len() >= 3 {
            median(near)
        } else {
            typical
        }
    };
    let one_beat = |sum: f64, beat: f64| (0.75 * beat..=1.3 * beat).contains(&sum);

    let mut keep = vec![true; times.len()];
    for i in 0..gaps.len() {
        let beat = local(i);
        if gaps[i] >= 0.65 * beat || !keep[i] || !keep[i + 1] {
            continue;
        }
        // a short gap: the beat on one of its sides is extra
        let before = (i > 0 && keep[i - 1])
            .then(|| gaps[i - 1] + gaps[i])
            .filter(|s| one_beat(*s, beat));
        let after = (i + 1 < gaps.len())
            .then(|| gaps[i] + gaps[i + 1])
            .filter(|s| one_beat(*s, beat));
        match (before, after) {
            (Some(b), Some(a)) if (b - beat).abs() <= (a - beat).abs() => keep[i] = false,
            (Some(_), None) => keep[i] = false,
            (_, Some(_)) => keep[i + 1] = false,
            _ => {}
        }
    }
    // the first and last beats anchor the grid
    keep[0] = true;
    keep[times.len() - 1] = true;

    let kept: Vec<usize> = (0..times.len()).filter(|i| keep[*i]).collect();
    let mut steady = Vec::with_capacity(times.len());
    let mut moved = vec![None; times.len()];
    let mut changed = kept.len() != times.len();
    for (n, i) in kept.iter().enumerate() {
        if n > 0 {
            let (from, to) = (times[kept[n - 1]], times[*i]);
            let gap = to - from;
            let beat = local(kept[n - 1].min(gaps.len() - 1));
            let count = (gap / beat).round();
            if gap > 1.6 * beat && count >= 2.0 {
                if count > MOST_BEATS_ADDED as f64 || steady.len() + count as usize > most {
                    return None;
                }
                let count = count as usize;
                steady.extend((1..count).map(|k| from + gap * k as f64 / count as f64));
                changed = true;
            }
        }
        moved[*i] = Some(steady.len() as i64);
        steady.push(times[*i]);
    }
    if !changed {
        return None;
    }
    let mut down: Vec<i64> = downbeats
        .iter()
        .filter_map(|d| usize::try_from(*d).ok().and_then(|d| moved.get(d).copied().flatten()))
        .collect();
    down.dedup();
    Some((steady, down))
}

/// Beats in a bar, from the spacing most downbeats share; None when they disagree.
pub fn bar_length(downbeats: &[i64]) -> Option<i64> {
    let spans: Vec<i64> = downbeats.windows(2).map(|w| w[1] - w[0]).collect();
    if spans.len() < 4 {
        return None;
    }
    let mut counts: std::collections::BTreeMap<i64, usize> = std::collections::BTreeMap::new();
    for span in &spans {
        *counts.entry(*span).or_default() += 1;
    }
    let (length, count) = counts.into_iter().max_by_key(|(length, count)| (*count, -*length))?;
    (2 * count >= spans.len() && length > 0).then_some(length)
}

pub fn common_phase(values: &[i64], modulo: i64) -> i64 {
    if values.is_empty() || modulo <= 0 {
        return 0;
    }
    let mut counts = vec![0usize; modulo as usize];
    for v in values {
        counts[v.rem_euclid(modulo) as usize] += 1;
    }
    let mut best = 0;
    for (i, c) in counts.iter().enumerate() {
        if *c > counts[best] {
            best = i;
        }
    }
    best as i64
}

/// Built-in `sum()` over floats starting from integer 0 (Neumaier compensation
/// from the second term on, as CPython 3.12+ does).
pub fn py_sum(mut items: impl Iterator<Item = f64>) -> f64 {
    let Some(first) = items.next() else { return 0.0 };
    let mut total = 0.0 + first;
    let mut comp = 0.0;
    for x in items {
        let t = total + x;
        if total.abs() >= x.abs() {
            comp += (total - t) + x;
        } else {
            comp += (x - t) + total;
        }
        total = t;
    }
    if comp != 0.0 && comp.is_finite() {
        total += comp;
    }
    total
}

/// Index of the first minimum (`np.argmin`).
pub fn argmin(v: &[f64]) -> usize {
    let mut best = 0;
    for (i, x) in v.iter().enumerate() {
        if *x < v[best] {
            best = i;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beats(gaps: &[f64]) -> Vec<f64> {
        let mut t = 1.0;
        let mut out = vec![t];
        for g in gaps {
            t += g;
            out.push(t);
        }
        out
    }

    #[test]
    fn steady_beats_are_left_alone() {
        assert!(steady_beats(&beats(&[0.5; 12]), &[0, 4, 8, 12]).is_none());
    }

    #[test]
    fn a_skipped_beat_is_put_back() {
        let mut gaps = vec![0.5; 12];
        gaps[5] = 1.0;
        let (steady, down) = steady_beats(&beats(&gaps), &[0, 4, 8, 12]).unwrap();
        assert_eq!(steady.len(), 14);
        assert!(diff(&steady).iter().all(|g| (g - 0.5).abs() < 1e-9));
        // downbeats after the gap move by the beat put back
        assert_eq!(down, vec![0, 4, 9, 13]);
    }

    #[test]
    fn an_extra_beat_is_removed() {
        let mut gaps = vec![0.5; 12];
        gaps.splice(6..7, [0.2, 0.3]);
        let (steady, _) = steady_beats(&beats(&gaps), &[]).unwrap();
        assert_eq!(steady.len(), 13);
        assert!(diff(&steady).iter().all(|g| (g - 0.5).abs() < 1e-9));
    }

    #[test]
    fn a_long_silence_is_counted_in_beats() {
        let mut gaps = vec![0.5; 12];
        gaps[3] = 6.8;
        let (steady, _) = steady_beats(&beats(&gaps), &[]).unwrap();
        assert_eq!(steady.len(), 13 + 13);
    }

    #[test]
    fn bar_length_follows_most_downbeats() {
        assert_eq!(bar_length(&[0, 3, 6, 9, 12, 16]), Some(3));
        assert_eq!(bar_length(&[0, 3, 7, 9, 14, 20]), None);
    }
}
