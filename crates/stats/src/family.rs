//! Many verdicts at once. One 95% interval misses its target one time in 20, so a page of
//! 400 comparisons shows about 20 "clear" rows by chance alone. A family of comparisons
//! read together gets a Bonferroni correction: the allowed error is split evenly over
//! them, so the chance of even ONE false call in the whole family stays below it.

use crate::{BASELINE_FLOOR, RateComparison};

/// Chance of any false call in a whole family (two-sided).
pub const FAMILY_ERROR: f64 = 0.05;

/// The chance that a "leaning" or "clear" verdict fires with nothing behind it: the part
/// outside the 70% band.
pub const LEAN_ERROR: f64 = 0.3;

/// Some comparisons that are read together, with the error they share.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Family {
    error: f64,
    tests: i64,
}

impl Family {
    pub fn new(tests: i64) -> Self {
        Family::one_of(1, tests)
    }

    /// One of several kinds of comparison on the same page. Each kind gets an equal part of
    /// the error, so a thousand item rows can't use up the chances of 38 matchups.
    pub fn one_of(kinds: i64, tests: i64) -> Self {
        Family { error: FAMILY_ERROR / kinds.max(1) as f64, tests: tests.max(1) }
    }

    /// The level each comparison has to reach.
    fn quantile(&self) -> f64 {
        1.0 - self.error / 2.0 / self.tests as f64
    }

    /// The normal critical value at that level.
    pub fn z(&self) -> f64 {
        normal_quantile(self.quantile())
    }

    /// Whether a win rate still differs from its baseline.
    pub fn confirms_rate(&self, comparison: &RateComparison) -> bool {
        comparison.differs(self.z())
    }

    /// The same for a mean of `n` values, given its t statistic (`mean_t`). It asks for
    /// `BASELINE_FLOOR` games: these metrics are skewed, and far out in the tail a small
    /// sample's mean is not normal enough to trust. `t_quantile` isn't accurate below that
    /// either.
    pub fn confirms_mean(&self, t: f64, n: i64) -> bool {
        n >= BASELINE_FLOOR && t.abs() > t_quantile(self.quantile(), n - 1)
    }
}

/// The most entries on a list of `tests` comparisons that chance alone explains, on
/// average: the leaning share of them.
pub fn expected_by_chance(tests: i64) -> i64 {
    (LEAN_ERROR * tests as f64).round() as i64
}

/// Student-t quantile, by the Cornish-Fisher expansion around the normal one
/// (Abramowitz & Stegun 26.7.5). The t tables can't serve here: the correction needs
/// levels far beyond any of them. Accurate from about 29 degrees of freedom, which the
/// match floor guarantees.
pub fn t_quantile(p: f64, df: i64) -> f64 {
    let z = normal_quantile(p);
    let df = df as f64;
    z + (z.powi(3) + z) / (4.0 * df)
        + (5.0 * z.powi(5) + 16.0 * z.powi(3) + 3.0 * z) / (96.0 * df.powi(2))
        + (3.0 * z.powi(7) + 19.0 * z.powi(5) + 17.0 * z.powi(3) - 15.0 * z) / (384.0 * df.powi(3))
        + (79.0 * z.powi(9) + 776.0 * z.powi(7) + 1482.0 * z.powi(5) - 1920.0 * z.powi(3) - 945.0 * z)
            / (92160.0 * df.powi(4))
}

// Coefficients of Wichura's algorithm AS241 (Applied Statistics 37, 1988), highest
// power first.
const CENTRAL_NUM: [f64; 8] = [
    2509.0809287301227,
    33430.57558358813,
    67265.7709270087,
    45921.95393154987,
    13731.69376550946,
    1971.5909503065513,
    133.14166789178438,
    3.3871328727963665,
];
const CENTRAL_DEN: [f64; 8] = [
    5226.495278852854,
    28729.085735721943,
    39307.89580009271,
    21213.794301586597,
    5394.196021424751,
    687.1870074920579,
    42.31333070160091,
    1.0,
];
const MIDDLE_NUM: [f64; 8] = [
    0.0007745450142783414,
    0.022723844989269184,
    0.2417807251774506,
    1.2704582524523684,
    3.6478483247632045,
    5.769497221460691,
    4.630337846156546,
    1.4234371107496835,
];
const MIDDLE_DEN: [f64; 8] = [
    1.0507500716444169e-09,
    0.0005475938084995345,
    0.015198666563616457,
    0.14810397642748008,
    0.6897673349851,
    1.6763848301838038,
    2.053191626637759,
    1.0,
];
const TAIL_NUM: [f64; 8] = [
    2.0103343992922881e-07,
    2.7115555687434876e-05,
    0.0012426609473880784,
    0.026532189526576124,
    0.29656057182850487,
    1.7848265399172913,
    5.463784911164114,
    6.657904643501103,
];
const TAIL_DEN: [f64; 8] = [
    2.0442631033899397e-15,
    1.421511758316446e-07,
    1.8463183175100548e-05,
    0.0007868691311456133,
    0.014875361290850615,
    0.1369298809227358,
    0.599832206555888,
    1.0,
];

fn polynomial(coefficients: &[f64], x: f64) -> f64 {
    coefficients.iter().fold(0.0, |sum, c| sum * x + c)
}

/// Quantile of the standard normal distribution for 0 < p < 1 (AS241). There is no
/// closed form, so it is a ratio of polynomials, accurate to about 16 digits.
fn normal_quantile(p: f64) -> f64 {
    let q = p - 0.5;
    if q.abs() <= 0.425 {
        let r = 0.180625 - q * q;
        return q * polynomial(&CENTRAL_NUM, r) / polynomial(&CENTRAL_DEN, r);
    }
    let r = (-(if q <= 0.0 { p } else { 1.0 - p }).ln()).sqrt();
    let x = if r <= 5.0 {
        polynomial(&MIDDLE_NUM, r - 1.6) / polynomial(&MIDDLE_DEN, r - 1.6)
    } else {
        polynomial(&TAIL_NUM, r - 5.0) / polynomial(&TAIL_DEN, r - 5.0)
    };
    if q < 0.0 { -x } else { x }
}
