//! Floating-point helpers: exact summation, mean, deviation and decimal rounding.

/// Sum without accumulated rounding error (Shewchuk's algorithm): it keeps the parts
/// that a plain sum would round away, so the order of the values can't change the
/// result. Use it for every sum of floats that ends up in a response.
pub fn fsum(values: impl IntoIterator<Item = f64>) -> f64 {
    let mut partials: Vec<f64> = Vec::new();
    let mut not_finite = 0.0;
    for mut x in values {
        if !x.is_finite() {
            not_finite += x;
            continue;
        }
        let mut kept = 0;
        for i in 0..partials.len() {
            let mut y = partials[i];
            if x.abs() < y.abs() {
                std::mem::swap(&mut x, &mut y);
            }
            let high = x + y;
            let low = y - (high - x);
            if low != 0.0 {
                partials[kept] = low;
                kept += 1;
            }
            x = high;
        }
        partials.truncate(kept);
        // A zero adds nothing, and a -0.0 left alone would come out as "-0.0".
        if x != 0.0 {
            partials.push(x);
        }
    }
    if not_finite != 0.0 {
        return not_finite; // infinity, or NaN when both infinities or a NaN went in
    }
    // Add from the largest down, stopping at the first part that rounds. If exactly
    // half a unit was lost, the next part decides which way it should have gone.
    let mut high = partials.pop().unwrap_or(0.0);
    let mut low = 0.0;
    while let Some(y) = partials.pop() {
        let x = high;
        high = x + y;
        low = y - (high - x);
        if low != 0.0 {
            break;
        }
    }
    if let Some(next) = partials.last()
        && ((low < 0.0 && *next < 0.0) || (low > 0.0 && *next > 0.0))
    {
        let doubled = low * 2.0;
        let candidate = high + doubled;
        if doubled == candidate - high {
            high = candidate;
        }
    }
    high
}

/// The mean, or None for no values.
pub fn fmean(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    Some(fsum(values.iter().copied()) / values.len() as f64)
}

/// Sample standard deviation (n - 1 in the denominator), or None below two values.
/// Exactly 0 when all values are equal, which callers rely on. NaN when one is infinite.
pub fn stdev(values: &[f64]) -> Option<f64> {
    if values.len() < 2 {
        return None;
    }
    if values.iter().all(|v| v - values[0] == 0.0) {
        return Some(0.0);
    }
    let n = values.len() as f64;
    let mean = fmean(values)?;
    let squares = fsum(values.iter().map(|v| (v - mean).powi(2)));
    // `mean` is itself rounded; this takes the error that causes back out.
    let drift = fsum(values.iter().map(|v| v - mean));
    Some(((squares - drift * drift / n) / (n - 1.0)).sqrt())
}

/// Round to `places` decimals, judging halves on the exact binary value: 2.675 is
/// really 2.67499..., so it gives 2.67. Infinity and NaN pass through.
pub fn round_to(x: f64, places: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.places$}").parse().unwrap_or(x)
}
