"""Pure statistics functions: Wilson interval, Bayesian shrinkage, verdicts.

All statistics math for the app lives here (CLAUDE.md hard rule 1) and is
imported everywhere else. No database, no network, stdlib math only.
Formulas follow docs/data-model.md, "Statistics layer".
"""
import math
from collections.abc import Sequence
from statistics import fmean, stdev

# Confidence-aware verdict vocabulary (five tiers). A row is only "clear" when
# the 95% Wilson interval excludes the global rate; "leaning" is a softer signal
# (a looser 70% band excludes it AND the shrinkage estimate agrees on the
# direction); everything else, including anything below the sample-size floor,
# is "not_enough_data".
VERDICT_CLEAR_STRENGTH = "clear_strength"
VERDICT_LEANING_STRENGTH = "leaning_strength"
VERDICT_NOT_ENOUGH_DATA = "not_enough_data"
VERDICT_LEANING_WEAKNESS = "leaning_weakness"
VERDICT_CLEAR_WEAKNESS = "clear_weakness"

# Below this many games a matchup never earns a verdict, however lopsided the
# record (presentation-spec honesty contract; acceptance scenario 1).
VERDICT_FLOOR = 5

# Below this many games a POPULATION baseline is itself too small a sample to
# treat as an exact point, so the row never earns a verdict (docs/data-model.md,
# "Baseline sample floor"). A mean of N observations has uncertainty sigma/sqrt(N);
# at N = 30 the baseline's own 95% band is about +/-0.36 sigma (at most +/-18
# points for a win rate), the same unit-free rule for win-rate and continuous
# baselines. 30 rather than a stricter 100: on real data 100 removed nearly every
# per-hero continuous verdict, while 30 still catches the 1-20-game brackets.
# Self-baselines (tilt, recurring, hero records) never pass baseline_n.
BASELINE_FLOOR = 30

# Why a row has no verdict, when the reason isn't the player's own sample.
VERDICT_REASON_THIN_BASELINE = "thin_baseline"
# The chosen comparison group (the bracket above) has no games for the row.
VERDICT_REASON_NO_COMPARISON = "no_comparison"

Z_CLEAR = 1.96    # 95% band -> a "clear" call
# 70% band -> a "leaning" call. Looser than the old 80% band (1.2816): a wider
# net admits more borderline cases as leanings, trading a slightly higher
# false-positive rate on thin samples for surfacing tilts that would otherwise
# read as "not enough data". The VERDICT_FLOOR and shrinkage guards still apply.
Z_LEAN = 1.0364


def wilson_interval(wins: int, n: int, z: float = 1.96) -> tuple[float, float]:
    """95% (by default) Wilson score interval for a win rate of wins out of n.

    Returns (low, high). With no games there is no information, so the
    interval is the whole of [0, 1].
    """
    if n == 0:
        return (0.0, 1.0)
    p_hat = wins / n
    z2 = z * z
    denominator = 1 + z2 / n
    center = (p_hat + z2 / (2 * n)) / denominator
    halfwidth = (z / denominator) * math.sqrt(
        p_hat * (1 - p_hat) / n + z2 / (4 * n * n)
    )
    # At w = 0 the exact lower bound is 0, and at w = n the exact upper bound
    # is 1 (the formula collapses algebraically), but float rounding lands a
    # hair off in either direction; pin those bounds so callers can trust them.
    low = 0.0 if wins == 0 else max(0.0, center - halfwidth)
    high = 1.0 if wins == n else min(1.0, center + halfwidth)
    return (low, high)


def shrunk_rate(wins: int, n: int, global_rate: float, k: float = 10.0) -> float:
    """Personal win rate shrunk toward the global rate (Beta prior, strength k).

    Per the spec: alpha = k * global_rate, beta = k * (1 - global_rate),
    adjusted = (wins + alpha) / (n + alpha + beta). Since alpha + beta = k,
    that simplifies to the expression below.
    """
    return (wins + k * global_rate) / (n + k)


def games_to_floor(n: int) -> int:
    """How many more games a sample of n needs before a verdict is possible.

    0 once it has VERDICT_FLOOR games. Possible, not certain: at the floor the
    interval can still include the baseline."""
    return max(0, VERDICT_FLOOR - n)


def baseline_is_thin(baseline_n: int) -> bool:
    """True when a population baseline exists but is below BASELINE_FLOOR.

    Zero is "no baseline", not a thin one: there is nothing to widen toward."""
    return 0 < baseline_n < BASELINE_FLOOR


def _baseline_too_small(baseline_n: int | None) -> bool:
    """The floor check both verdicts share. None means the caller's baseline is
    not a population sample (a self-baseline), so the floor does not apply."""
    return baseline_n is not None and baseline_n < BASELINE_FLOOR


def verdict(wins: int, n: int, global_rate: float,
            baseline_n: int | None = None) -> str:
    """Confidence-aware call for a personal rate against the global rate.

    Tiers, strongest evidence first:
    - Below VERDICT_FLOOR games -> always not_enough_data (too little to say).
    - baseline_n given and below BASELINE_FLOOR -> not_enough_data: the
      baseline is itself too small a sample to compare against as a point.
    - "clear" when the 95% Wilson interval excludes the global rate.
    - "leaning" when only a looser 70% band excludes it AND the shrinkage
      estimate (which pulls thin samples toward the global prior) agrees on the
      direction -- so a sample that shrinks back to the baseline stays muted.
    - otherwise not_enough_data.
    """
    if n < VERDICT_FLOOR or _baseline_too_small(baseline_n):
        return VERDICT_NOT_ENOUGH_DATA

    low, high = wilson_interval(wins, n, Z_CLEAR)
    if low > global_rate:
        return VERDICT_CLEAR_STRENGTH
    if high < global_rate:
        return VERDICT_CLEAR_WEAKNESS

    lean_low, lean_high = wilson_interval(wins, n, Z_LEAN)
    adjusted = shrunk_rate(wins, n, global_rate)
    if lean_low > global_rate and adjusted > global_rate:
        return VERDICT_LEANING_STRENGTH
    if lean_high < global_rate and adjusted < global_rate:
        return VERDICT_LEANING_WEAKNESS
    return VERDICT_NOT_ENOUGH_DATA


def split_tier(wins_met: int, n_met: int,
               wins_notmet: int, n_notmet: int) -> str | None:
    """Tier a two-group win-rate split by how cleanly the two Wilson intervals
    separate -- the win-condition analogue of verdict().

    verdict() asks "does one rate differ from a fixed baseline number?" (an
    interval vs. a point). Here both sides are estimated from data, so we ask
    "do these two groups of games really differ?" by comparing interval to
    interval. Two intervals are disjoint when one side's low bound sits at or
    above the other side's high bound.

    Returns "clear" (the 95% Wilson bands are disjoint), "leaning" (only the
    looser 70% bands are disjoint), or None (the bands overlap, or either side
    is below VERDICT_FLOOR -- too little to claim a real gap). Direction-
    agnostic: which side is higher is the caller's read off the gap sign.
    """
    if min(n_met, n_notmet) < VERDICT_FLOOR:
        return None

    if _intervals_disjoint(wins_met, n_met, wins_notmet, n_notmet, Z_CLEAR):
        return "clear"
    if _intervals_disjoint(wins_met, n_met, wins_notmet, n_notmet, Z_LEAN):
        return "leaning"
    return None


def _intervals_disjoint(wins_a: int, n_a: int, wins_b: int, n_b: int,
                        z: float) -> bool:
    """True when the two Wilson intervals at band z do not overlap."""
    low_a, high_a = wilson_interval(wins_a, n_a, z)
    low_b, high_b = wilson_interval(wins_b, n_b, z)
    return low_a >= high_b or low_b >= high_a


# ── Continuous metrics ────────────────────────────────────────────────────────
# Win rate is a proportion (a 0/1 outcome), so Wilson + Beta shrinkage fit it.
# The other per-match metrics -- net worth, last hits, denies, player/obj damage,
# healing, the KDA components -- are *continuous*, and those binomial tools do
# not apply (their variance is fixed by the rate, which a mean does not have).
# A continuous metric instead gets a Student-t interval on its sample mean.

# Two-sided Student-t critical values, indexed by degrees of freedom (n - 1),
# for the two confidence bands the verdict uses: 95% (alpha = .05) and 70%
# (alpha = .30). Degrees of freedom = the number of values free to vary once the
# mean is pinned, i.e. n - 1. For df >= 31 we fall back to the normal z
# (Z_CLEAR / Z_LEAN): by df 30 the t critical value is within ~0.05 of the
# normal, the textbook "t -> z" crossover. Verify against any Student-t table.
_T_95 = {1: 12.706, 2: 4.303, 3: 3.182, 4: 2.776, 5: 2.571, 6: 2.447, 7: 2.365,
         8: 2.306, 9: 2.262, 10: 2.228, 11: 2.201, 12: 2.179, 13: 2.160,
         14: 2.145, 15: 2.131, 16: 2.120, 17: 2.110, 18: 2.101, 19: 2.093,
         20: 2.086, 21: 2.080, 22: 2.074, 23: 2.069, 24: 2.064, 25: 2.060,
         26: 2.056, 27: 2.052, 28: 2.048, 29: 2.045, 30: 2.042}
_T_70 = {1: 1.963, 2: 1.386, 3: 1.250, 4: 1.190, 5: 1.156, 6: 1.134, 7: 1.119,
         8: 1.108, 9: 1.100, 10: 1.093, 11: 1.088, 12: 1.083, 13: 1.079,
         14: 1.076, 15: 1.074, 16: 1.071, 17: 1.069, 18: 1.067, 19: 1.066,
         20: 1.064, 21: 1.063, 22: 1.061, 23: 1.060, 24: 1.059, 25: 1.058,
         26: 1.058, 27: 1.057, 28: 1.056, 29: 1.055, 30: 1.055}


def _t_critical(df: int, confidence: float) -> float:
    """Two-sided Student-t critical value: table for df 1-30, z for df >= 31."""
    if confidence == 0.95:
        return _T_95.get(df, Z_CLEAR)
    if confidence == 0.70:
        return _T_70.get(df, Z_LEAN)
    raise ValueError("confidence must be 0.95 or 0.70")


def mean_interval(
    values: Sequence[float], confidence: float = 0.95
) -> tuple[float, float, float]:
    """Sample mean of a continuous metric with a t-based confidence interval.

    Returns (mean, low, high), where (low, high) = mean +/- t(n-1, conf) * s /
    sqrt(n) and s is the sample standard deviation (n - 1 denominator).

    Method and assumptions: a Student-t interval on the sample mean. A
    *t-interval* is the small-sample analogue of mean +/- z * standard-error;
    the wider t multiplier accounts for estimating the spread from the data
    itself. It assumes the sampling distribution of the MEAN is approximately
    normal (the Central Limit Theorem makes this hold for the per-match metrics
    -- net worth, damage, healing, ... -- at the sample sizes these screens use)
    and that the metric has finite variance. It is deterministic and fast, which
    is why it is preferred here over a bootstrap CI. It is NOT for win rate: a
    0/1 outcome is binomial, so use wilson_interval for that.

    Edge cases mirror wilson_interval's "no information -> widest interval":
    with n <= 1 the spread of the mean is unknown, so the interval is all of
    (-inf, +inf). An empty sample has no mean and raises ValueError. Only the
    two tabulated confidence levels (0.95, 0.70) are supported.
    """
    n = len(values)
    if n == 0:
        raise ValueError("mean of an empty sample is undefined")
    mean = fmean(values)
    if n == 1:
        return (mean, float("-inf"), float("inf"))
    halfwidth = _t_critical(n - 1, confidence) * stdev(values) / math.sqrt(n)
    return (mean, mean - halfwidth, mean + halfwidth)


def mean_verdict(values: Sequence[float], baseline_mean: float,
                 baseline_n: int | None = None) -> str:
    """Confidence-aware call for a continuous-metric mean against a baseline mean.

    The direct mirror of verdict() for proportions, reusing the same five tiers
    and the same VERDICT_FLOOR philosophy so thin samples never earn a verdict:
    - Below VERDICT_FLOOR values -> always not_enough_data.
    - baseline_n given and below BASELINE_FLOOR -> not_enough_data (the same
      baseline sample floor as verdict()).
    - "clear" when the 95% t-interval of the personal mean excludes the baseline.
    - "leaning" when only the looser 70% t-interval excludes it.
    - otherwise not_enough_data.

    "strength" means the personal mean sits *above* the baseline and "weakness"
    *below* -- a value-neutral direction. Whether higher is good (net worth) or
    bad (deaths) is the caller's call, not this layer's.

    No shrinkage term, unlike the proportion verdict. A principled normal-normal
    pull toward the baseline would need an arbitrary per-metric prior-variance
    knob (complexity without clear benefit), and the simple pseudo-observation
    pull that would mirror shrunk_rate, (n*mean + k*baseline) / (n + k), is a
    convex combination of the mean and the baseline -- so it always lands on the
    sample mean's side of the baseline. The "shrinkage agrees on direction"
    guard would therefore be vacuous and change no verdict. Shrinkage stays with
    win rate; see docs/data-model.md.
    """
    if len(values) < VERDICT_FLOOR or _baseline_too_small(baseline_n):
        return VERDICT_NOT_ENOUGH_DATA

    _, low, high = mean_interval(values, 0.95)
    if low > baseline_mean:
        return VERDICT_CLEAR_STRENGTH
    if high < baseline_mean:
        return VERDICT_CLEAR_WEAKNESS

    _, lean_low, lean_high = mean_interval(values, 0.70)
    if lean_low > baseline_mean:
        return VERDICT_LEANING_STRENGTH
    if lean_high < baseline_mean:
        return VERDICT_LEANING_WEAKNESS
    return VERDICT_NOT_ENOUGH_DATA


# ── Digest priority ───────────────────────────────────────────────────────────
# The improvement digest ranks gaps measured in different units (win-rate points,
# deaths per game, net worth per minute). Both functions below return the same
# unit-free number: how far the baseline sits from the nearest edge of the 95%
# interval, in spreads of a single game. Above 0 the interval clears the baseline;
# at or below 0 it doesn't. It only orders entries, it never makes a verdict, and
# it is no fair contest BETWEEN kinds: win rates are far noisier per game, so
# habits outrank them almost everywhere. Limits: docs/data-model.md, "Digest priority".

def _near_edge_gap(estimate: float, low: float, high: float, baseline: float) -> float:
    """Signed distance from the baseline to the interval edge facing it: positive
    when the interval excludes the baseline, whichever side it lies on."""
    return low - baseline if estimate >= baseline else baseline - high


def mean_priority(values: Sequence[float], baseline_mean: float) -> float | None:
    """Digest priority of a continuous metric: the near-edge gap over the sample's
    own standard deviation. None when there is no spread to divide by (fewer than
    two values, or all of them equal)."""
    if len(values) < 2:
        return None
    spread = stdev(values)
    if spread == 0:
        return None
    mean, low, high = mean_interval(values, 0.95)
    return _near_edge_gap(mean, low, high, baseline_mean) / spread


def rate_priority(wins: int, n: int, global_rate: float) -> float | None:
    """Digest priority of a win rate: the near-edge gap of its Wilson interval over
    the spread of one game at the baseline rate, sqrt(p * (1 - p)). None with no
    games, or with a baseline of exactly 0 or 1 (no spread)."""
    spread = math.sqrt(global_rate * (1 - global_rate))
    if n == 0 or spread == 0:
        return None
    low, high = wilson_interval(wins, n, Z_CLEAR)
    return _near_edge_gap(wins / n, low, high, global_rate) / spread
