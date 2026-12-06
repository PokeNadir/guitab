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
