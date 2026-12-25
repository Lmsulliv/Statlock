"""Tests: pure statistics functions (Wilson interval, shrinkage, verdict).

These are pure-function tests: no database, no network, no fixtures.

--- Hypothesis: reproducing a failure ---
When a property test fails Hypothesis prints the minimal counterexample, e.g.:

    Falsifying example: test_property_wilson_in_unit_interval(wins_n=(0, 1))

and the decorator needed to replay it exactly:

    @reproduce_failure('6.x.y', b'AXicY2BgYGQAAkAGAA==')
    def test_property_wilson_in_unit_interval(wins_n): ...

Paste that decorator directly above the failing test and re-run to get the
same failure every time. Failures are also written to .hypothesis/ and
replayed automatically on the next run so they don't silently disappear
between CI invocations.
"""
import pytest
from hypothesis import assume, given
from hypothesis import strategies as st

from stats import (
    BASELINE_FLOOR,
    VERDICT_CLEAR_STRENGTH,
    VERDICT_CLEAR_WEAKNESS,
    VERDICT_FLOOR,
    VERDICT_LEANING_STRENGTH,
    VERDICT_LEANING_WEAKNESS,
    VERDICT_NOT_ENOUGH_DATA,
    Z_CLEAR,
    Z_LEAN,
    baseline_is_thin,
    games_to_floor,
    rate_priority,
    shrunk_rate,
    split_tier,
    verdict,
    wilson_interval,
)


# ── Shared strategies ─────────────────────────────────────────────────────────

@st.composite
def wins_and_n(draw, min_n=1, max_n=10_000):
    """Generates (wins, n) with 0 ≤ wins ≤ n."""
    n = draw(st.integers(min_value=min_n, max_value=max_n))
    wins = draw(st.integers(min_value=0, max_value=n))
    return wins, n


# Valid probability including 0.0 and 1.0 extremes; NaN/inf excluded.
any_rate = st.floats(min_value=0.0, max_value=1.0, allow_nan=False, allow_infinity=False)


# ── wilson_interval: known values ────────────────────────────────────────────

def test_wilson_known_value_wallis_2013():
    # Published worked example (Wallis 2013, "Binomial confidence intervals
    # and contingency tests"): w=1, n=10, z=1.96 gives roughly (0.0179, 0.4042).
    # Hand-computed from the spec formula: center=0.211016, halfwidth=0.193139.
    low, high = wilson_interval(1, 10)
    assert low == pytest.approx(0.0179, abs=1e-3)
    assert high == pytest.approx(0.4042, abs=1e-3)


def test_wilson_symmetric_at_half():
    # p̂ = 0.5 makes the center land exactly on 0.5 and the interval symmetric.
    low, high = wilson_interval(5, 10)
    assert (low + high) / 2 == pytest.approx(0.5)
    assert low == pytest.approx(1 - high)


# ── wilson_interval: edge cases ──────────────────────────────────────────────

def test_wilson_n_zero_is_total_ignorance():
    assert wilson_interval(0, 0) == (0.0, 1.0)


def test_wilson_one_game_one_win():
    # At p̂ = 1 the Wilson upper bound is exactly 1 (the formula collapses:
    # high = (1 + z²/n)/(1 + z²/n)); only the lower bound pulls inward.
    low, high = wilson_interval(1, 1)
    assert high == 1.0
    assert 0.0 < low < 1.0


def test_wilson_one_game_one_loss_mirrors_one_win():
    loss_low, loss_high = wilson_interval(0, 1)
    win_low, win_high = wilson_interval(1, 1)
    assert loss_low == 0.0  # mirror of high == 1.0 at p̂ = 1
    assert loss_high == pytest.approx(1 - win_low)


def test_wilson_all_wins_lower_bound_pulls_inward():
    # 20/20: upper bound stays pinned at 1, lower bound is well inside.
    low, high = wilson_interval(20, 20)
    assert high == 1.0
    assert 0.0 < low < 1.0
    # n/(n + z²) closed form for the w = n lower bound
    assert low == pytest.approx(20 / (20 + 1.96**2))


def test_wilson_all_losses_upper_bound_pulls_inward():
    low, high = wilson_interval(0, 20)
    assert low == 0.0
    assert 0.0 < high < 1.0


# ── wilson_interval: property tests ──────────────────────────────────────────

@given(wins_and_n(min_n=0))
def test_property_wilson_in_unit_interval(wins_n):
    """Interval is always a valid sub-range of [0, 1], including at n=0."""
    wins, n = wins_n
    low, high = wilson_interval(wins, n)
    assert 0.0 <= low <= high <= 1.0


@given(wins_and_n())
def test_property_wilson_contains_point_estimate(wins_n):
    """Observed win rate must lie inside its own confidence interval."""
    wins, n = wins_n
    low, high = wilson_interval(wins, n)
    assert low <= wins / n <= high


@given(wins_and_n(min_n=1, max_n=5_000))
def test_property_wilson_narrows_with_more_data(wins_n):
    """Doubling sample size at the same exact win rate strictly narrows the interval."""
    wins, n = wins_n
    # Skip p̂ = 0 and p̂ = 1: the pinned boundary means the interval effectively
    # only has one moving edge, and the width comparison still holds but the
    # arithmetic with the clamped endpoints obscures the invariant.
    assume(0 < wins < n)
    low1, high1 = wilson_interval(wins, n)
    low2, high2 = wilson_interval(wins * 2, n * 2)
    assert (high1 - low1) > (high2 - low2)


@given(wins_and_n())
def test_property_wilson_reflection_symmetry(wins_n):
    """Swapping wins ↔ losses mirrors the interval around 0.5."""
    wins, n = wins_n
    low, high = wilson_interval(wins, n)
    mlow, mhigh = wilson_interval(n - wins, n)
    assert low == pytest.approx(1 - mhigh)
    assert high == pytest.approx(1 - mlow)


# ── shrunk_rate ──────────────────────────────────────────────────────────────

def test_shrunk_rate_few_games_barely_moves_off_global():
    # Spec narrative: with 3 games the adjusted rate barely moves.
    # k=10, g=0.5, w=3, n=3: (3 + 10*0.5) / (3 + 10) = 8/13.
    assert shrunk_rate(3, 3, 0.5) == pytest.approx(8 / 13)


def test_shrunk_rate_many_games_dominated_by_own_data():
    # k=10, g=0.5, w=30, n=40: (30 + 5) / (40 + 10) = 0.7.
    assert shrunk_rate(30, 40, 0.5) == pytest.approx(0.7)


def test_shrunk_rate_n_zero_returns_global_rate():
    assert shrunk_rate(0, 0, 0.43) == pytest.approx(0.43)


def test_shrunk_rate_converges_to_personal_rate_as_n_grows():
    # 60% personal rate vs 50% global: gap to 0.6 shrinks as n grows.
    g = 0.5
    gaps = [abs(shrunk_rate(int(n * 0.6), n, g) - 0.6) for n in (10, 100, 1000)]
    assert all(a > b for a, b in zip(gaps, gaps[1:]))


# ── shrunk_rate: property tests ───────────────────────────────────────────────

@given(wins_and_n(), any_rate)
def test_property_shrunk_rate_between_raw_and_global(wins_n, g):
    """Adjusted rate always lies strictly between the raw rate and the global rate.

    When they're very close (< 1e-9 apart), float arithmetic can't reliably
    place adjusted strictly between them, so we skip those cases.
    """
    wins, n = wins_n
    personal = wins / n
    assume(abs(personal - g) > 1e-9)
    adjusted = shrunk_rate(wins, n, g)
    assert min(personal, g) < adjusted < max(personal, g)


# ── verdict (5-tier, confidence-aware) ────────────────────────────────────────

def test_verdict_below_floor_never_earns_a_verdict():
    # Acceptance scenario 1: below the sample-size floor, even a perfect record
    # stays "not enough data".
    assert verdict(2, 2, 0.5) == VERDICT_NOT_ENOUGH_DATA
    assert verdict(0, 2, 0.5) == VERDICT_NOT_ENOUGH_DATA
    assert verdict(4, 4, 0.5) == VERDICT_NOT_ENOUGH_DATA  # 4 < floor (5)


def test_verdict_n_zero_is_not_enough_data():
    assert verdict(0, 0, 0.5) == VERDICT_NOT_ENOUGH_DATA


def test_verdict_clear_strength_when_95_excludes_below():
    assert verdict(90, 100, 0.5) == VERDICT_CLEAR_STRENGTH


def test_verdict_clear_weakness_when_95_excludes_above():
    assert verdict(10, 100, 0.5) == VERDICT_CLEAR_WEAKNESS


def test_verdict_leaning_weakness_small_sample_above_floor():
    # 1W/5 vs 0.5: the 95% band still includes 0.5 (not clear), but the 70% band
    # excludes it and the shrunk rate (0.4) agrees on the direction -> leaning.
    assert verdict(1, 5, 0.5) == VERDICT_LEANING_WEAKNESS


def test_verdict_leaning_strength_small_sample_above_floor():
    assert verdict(4, 5, 0.5) == VERDICT_LEANING_STRENGTH


def test_verdict_exactly_at_global_is_not_enough_data():
    # No direction at all: sits right on the global rate.
    assert verdict(5, 10, 0.5) == VERDICT_NOT_ENOUGH_DATA


def test_verdict_leaning_appears_at_70_band_but_not_80():
    # Boundary of the loosened band: 5W/7 vs 0.5. The 95% band still includes 0.5
    # (not clear), and the old 80% band (z=1.2816) still included it too -- so at
    # 80% this was not_enough_data. The looser 70% band (z=1.0364) excludes 0.5
    # and the shrunk rate agrees, so it now earns a leaning call.
    assert not _band_excludes(5, 7, 0.5, Z_CLEAR)      # not clear
    assert not _band_excludes(5, 7, 0.5, 1.2816)       # old 80% band: no verdict
    assert _band_excludes(5, 7, 0.5, Z_LEAN)           # new 70% band: excludes
    assert verdict(5, 7, 0.5) == VERDICT_LEANING_STRENGTH


def test_verdict_still_not_enough_data_when_70_band_includes_global():
    # The other side of the 70% boundary: 6W/10 vs 0.5 leans up (0.6 > 0.5), but
    # even the loosened 70% Wilson band still touches 0.5, so the record stays
    # muted -- honesty holds, a looser band is not a free verdict.
    assert not _band_excludes(6, 10, 0.5, Z_LEAN)
    assert verdict(6, 10, 0.5) == VERDICT_NOT_ENOUGH_DATA


def _band_excludes(wins, n, global_rate, z):
    """True when the Wilson interval at band z lies wholly to one side of the
    global rate (i.e. the band would earn a verdict at that confidence)."""
    low, high = wilson_interval(wins, n, z)
    return low > global_rate or high < global_rate


# ── verdict: property tests ───────────────────────────────────────────────────

@given(wins_and_n(min_n=0), any_rate)
def test_property_clear_verdict_matches_95_exclusion(wins_n, g):
    """A "clear" verdict is exactly the 95% Wilson-exclusion rule; any other
    verdict above the floor means the 95% band includes the global rate."""
    wins, n = wins_n
    low, high = wilson_interval(wins, n)  # default z = 1.96 (95%)
    v = verdict(wins, n, g)
    if v == VERDICT_CLEAR_STRENGTH:
        assert low > g
    elif v == VERDICT_CLEAR_WEAKNESS:
        assert high < g
    elif n >= VERDICT_FLOOR:
        assert low <= g <= high


@given(wins_and_n(), any_rate)
def test_property_verdict_direction_agrees_with_raw_rate(wins_n, g):
    """Any strength tier means personal rate is above global; weakness below."""
    wins, n = wins_n
    v = verdict(wins, n, g)
    if v in (VERDICT_CLEAR_STRENGTH, VERDICT_LEANING_STRENGTH):
        assert wins / n > g
    elif v in (VERDICT_CLEAR_WEAKNESS, VERDICT_LEANING_WEAKNESS):
        assert wins / n < g


# ── verdict: baseline sample floor ───────────────────────────────────────────
# A baseline that is itself a small sample can't be treated as an exact point.
# 150 wins of 200 against a 0.5 baseline is a clear strength on the personal side
# alone; only the baseline's own size decides whether that verdict is allowed.

def test_verdict_large_sample_vs_healthy_baseline_keeps_its_verdict():
    assert verdict(150, 200, 0.5) == VERDICT_CLEAR_STRENGTH
    assert verdict(150, 200, 0.5, baseline_n=10_000) == VERDICT_CLEAR_STRENGTH


def test_verdict_large_sample_vs_thin_baseline_earns_no_verdict():
    assert verdict(150, 200, 0.5, baseline_n=BASELINE_FLOOR - 1) == VERDICT_NOT_ENOUGH_DATA
    assert verdict(50, 200, 0.5, baseline_n=1) == VERDICT_NOT_ENOUGH_DATA


def test_verdict_baseline_exactly_at_floor_keeps_its_verdict():
    # The boundary: "below the floor" is strict, so exactly BASELINE_FLOOR passes.
    assert verdict(150, 200, 0.5, baseline_n=BASELINE_FLOOR) == VERDICT_CLEAR_STRENGTH


def test_baseline_is_thin_boundaries():
    assert baseline_is_thin(0) is False                 # no baseline, not a thin one
    assert baseline_is_thin(1) is True
    assert baseline_is_thin(BASELINE_FLOOR - 1) is True
    assert baseline_is_thin(BASELINE_FLOOR) is False


@given(wins_and_n(min_n=0), any_rate, st.integers(min_value=BASELINE_FLOOR, max_value=10**7))
def test_property_healthy_baseline_never_changes_the_verdict(wins_n, g, baseline_n):
    """At or above the floor, passing baseline_n is a no-op."""
    wins, n = wins_n
    assert verdict(wins, n, g, baseline_n=baseline_n) == verdict(wins, n, g)


@given(wins_and_n(min_n=0), any_rate, st.integers(min_value=1, max_value=BASELINE_FLOOR - 1))
def test_property_thin_baseline_never_earns_a_verdict(wins_n, g, baseline_n):
    wins, n = wins_n
    assert verdict(wins, n, g, baseline_n=baseline_n) == VERDICT_NOT_ENOUGH_DATA


# ── split_tier (two-group win-rate split) ─────────────────────────────────────

def test_split_tier_clear_when_95_bands_disjoint():
    # 90% vs 10% over 100 games each: the 95% Wilson bands are far apart.
    assert split_tier(90, 100, 10, 100) == "clear"


def test_split_tier_leaning_when_only_70_bands_disjoint():
    # 8/10 vs 3/10: the 95% bands still overlap (not clear), but the looser 70%
    # bands separate -> leaning. Pin the premise so the tier follows from it.
    assert not _disjoint(8, 10, 3, 10, Z_CLEAR)
    assert _disjoint(8, 10, 3, 10, Z_LEAN)
    assert split_tier(8, 10, 3, 10) == "leaning"


def test_split_tier_none_when_bands_overlap():
    # 6/10 vs 5/10: indistinguishable, even at 80%.
    assert split_tier(6, 10, 5, 10) is None


def test_split_tier_none_below_floor_on_either_side():
    # A lopsided split is still dropped when one side is below VERDICT_FLOOR,
    # however extreme the other side (the honesty floor, mirroring verdict()).
    assert split_tier(4, 4, 0, 100) is None      # met side has 4 < 5 games
    assert split_tier(100, 100, 0, 3) is None     # not-met side has 3 < 5 games


def test_split_tier_is_direction_agnostic():
    # Which side is higher does not matter; the gap sign is the caller's read.
    assert split_tier(10, 100, 90, 100) == "clear"


def _disjoint(wins_a, n_a, wins_b, n_b, z):
    low_a, high_a = wilson_interval(wins_a, n_a, z)
    low_b, high_b = wilson_interval(wins_b, n_b, z)
    return low_a >= high_b or low_b >= high_a


# ── Digest priority: the win-rate half ───────────────────────────────────────
# The continuous half, and what the number means, is in test_stats_continuous.py.

def test_rate_priority_is_the_near_edge_in_single_game_spreads():
    # At a 50% baseline one game's spread is 0.5.
    low, _ = wilson_interval(40, 50)
    _, high = wilson_interval(10, 50)
    assert rate_priority(40, 50, 0.5) == pytest.approx((low - 0.5) / 0.5)
    assert rate_priority(10, 50, 0.5) == pytest.approx((0.5 - high) / 0.5)


def test_rate_priority_prefers_the_better_supported_of_two_equal_gaps():
    assert rate_priority(40, 50, 0.5) > rate_priority(8, 10, 0.5)


@pytest.mark.parametrize("wins, n, global_rate", [(0, 0, 0.5), (3, 10, 0.0), (3, 10, 1.0)])
def test_rate_priority_without_games_or_spread_is_unknown(wins, n, global_rate):
    assert rate_priority(wins, n, global_rate) is None


@given(wins_and_n(min_n=VERDICT_FLOOR), st.floats(min_value=0.01, max_value=0.99))
def test_property_rate_priority_is_positive_only_for_clear_verdicts(wins_n, global_rate):
    wins, n = wins_n
    clear = verdict(wins, n, global_rate) in (VERDICT_CLEAR_STRENGTH, VERDICT_CLEAR_WEAKNESS)
    assert (rate_priority(wins, n, global_rate) > 0) == clear


# ── Games still missing before a verdict is possible (scenario 61) ───────────

@pytest.mark.parametrize("n, missing", [
    (0, VERDICT_FLOOR), (2, VERDICT_FLOOR - 2), (VERDICT_FLOOR - 1, 1),
    (VERDICT_FLOOR, 0), (VERDICT_FLOOR + 40, 0)])
def test_games_to_floor_counts_down_and_stops_at_zero(n, missing):
    assert games_to_floor(n) == missing


def test_a_lopsided_record_can_earn_a_verdict_exactly_when_none_are_missing():
    for n in range(1, 2 * VERDICT_FLOOR):
        earned = verdict(n, n, 0.05) != VERDICT_NOT_ENOUGH_DATA
        assert earned == (games_to_floor(n) == 0)
