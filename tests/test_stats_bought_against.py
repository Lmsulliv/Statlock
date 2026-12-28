"""Tests: the "bought more often against" statistic (docs/data-model.md, "Bought
against"). Pure functions, no database. Hypothesis conventions as in test_stats.py.
"""
import math
import random

import pytest
from hypothesis import given
from hypothesis import strategies as st

from stats import BASELINE_FLOOR
from stats.bought_against import (
    REASON_NONE_FOUND,
    REASON_TOO_FEW_MATCHES,
    REASON_TOO_FEW_PURCHASES,
    PlayerGame,
    bought_more_against,
    buy_rate_difference,
    t_quantile,
)

ITEM, OTHER_ITEM = 1, 2
FOE = 99


def play(match_id, bought, *, facing=True, group="hero"):
    return PlayerGame(match_id=match_id, group=group,
                      enemy_heroes=frozenset([FOE] if facing else [50]), bought=bought)


def lineups(matches, buys_when_facing, buys_otherwise, *, seed=1, heroes=16):
    """Random 6v6 matches where the item is bought at one rate against FOE (hero 0
    here) and another rate against everyone else."""
    rng = random.Random(seed)
    games = []
    for match_id in range(matches):
        picks = rng.sample(range(heroes), 12)
        for team, enemies in ((picks[:6], picks[6:]), (picks[6:], picks[:6])):
            rate = buys_when_facing if 0 in enemies else buys_otherwise
            games += [PlayerGame(match_id, hero, frozenset(enemies), rng.random() < rate)
                      for hero in team]
    return games


def result(games, purchases=None):
    counts = {ITEM: sum(g.bought for g in games)} if purchases is None else purchases
    return bought_more_against(games, counts, ITEM)


# ── t_quantile ───────────────────────────────────────────────────────────────

@pytest.mark.parametrize("p, df, expected", [
    (0.975, 29, 2.0452), (0.995, 60, 2.6603), (0.9995, 30, 3.6460), (0.9995, 120, 3.3735)])
def test_t_quantile_matches_the_published_table(p, df, expected):
    assert t_quantile(p, df) == pytest.approx(expected, abs=1e-3)


def upper_tail(t, df):
    """P(T > t) for Student's t, by Simpson's rule on its density."""
    scale = math.exp(math.lgamma((df + 1) / 2) - math.lgamma(df / 2)) / math.sqrt(df * math.pi)
    steps, width = 4000, 60.0 / 4000
    total = sum((1 if i in (0, steps) else 4 if i % 2 else 2)
                * (1 + (t + i * width) ** 2 / df) ** (-(df + 1) / 2) for i in range(steps + 1))
    return scale * total * width / 3


@pytest.mark.parametrize("df", [29, 60, 245])
def test_t_quantile_holds_far_into_the_tail(df):
    """The correction divides 5% by thousands of pairs, where tables stop."""
    tail = 0.025 / 7000
    assert upper_tail(t_quantile(1 - tail, df), df) == pytest.approx(tail, rel=0.05)


# ── The estimate ─────────────────────────────────────────────────────────────

def test_difference_is_the_weighted_average_of_the_groups():
    # Group a: 3/4 facing, 1/4 not -> +0.50, weight 4*4/8 = 2.
    # Group b: 1/2 facing, 1/6 not -> +0.333, weight 2*6/8 = 1.5.
    games = (
        [play(i, i < 3, group="a") for i in range(4)]
        + [play(10 + i, i < 1, facing=False, group="a") for i in range(4)]
        + [play(20 + i, i < 1, group="b") for i in range(2)]
        + [play(30 + i, i < 1, facing=False, group="b") for i in range(6)])
    found = buy_rate_difference(games, FOE, pairs_tested=1)
    assert found["difference"] == pytest.approx((2 * 0.5 + 1.5 / 3) / 3.5)
    assert found["facing"] == {"matches": 6, "players": 6, "buyers": 4}
    assert found["not_facing"] == {"matches": 10, "players": 10, "buyers": 2}


def test_mixed_groups_do_not_create_a_difference():
    """Simpson's paradox: hero "a" always buys it and mostly faces FOE, hero "b" never
    buys it and mostly doesn't. Pooled rates differ a lot; neither hero's rate does."""
    games = (
        [play(i, True, facing=i < 80, group="a") for i in range(100)]
        + [play(100 + i, False, facing=i < 20, group="b") for i in range(100)])
    found = buy_rate_difference(games, FOE, pairs_tested=1)
    assert found["difference"] == pytest.approx(0)
    assert result(games)["heroes"] == []


# ── Hypothesis properties ────────────────────────────────────────────────────

@st.composite
def player_games(draw):
    """Any set of player-games in which FOE is faced in some and not in others."""
    row = st.tuples(st.integers(0, 12), st.sampled_from("abc"), st.booleans(), st.booleans())
    rows = draw(st.lists(row, min_size=1, max_size=40))
    rows += [(20, "a", True, draw(st.booleans())), (21, "a", False, draw(st.booleans())),
             (22, "a", True, draw(st.booleans())), (23, "a", False, draw(st.booleans()))]
    return [play(m, bought, facing=facing, group=g) for m, g, facing, bought in rows]


def numbers(found):
    return [found["difference"], found["ci_low"], found["ci_high"]]


@given(player_games(), st.integers(1, 10_000))
def test_interval_contains_the_estimate_and_stays_in_range(games, pairs):
    found = buy_rate_difference(games, FOE, pairs)
    assert -1 <= found["ci_low"] <= found["difference"] <= found["ci_high"] <= 1


@given(player_games(), st.randoms())
def test_row_order_does_not_matter(games, rng):
    shuffled = rng.sample(games, len(games))
    assert numbers(buy_rate_difference(shuffled, FOE, 5)) == \
        pytest.approx(numbers(buy_rate_difference(games, FOE, 5)), abs=1e-9)


@given(player_games())
def test_swapping_bought_and_not_bought_flips_the_sign(games):
    found = buy_rate_difference(games, FOE, 5)
    flipped = buy_rate_difference([g._replace(bought=not g.bought) for g in games], FOE, 5)
    assert numbers(flipped) == pytest.approx(
        [-found["difference"], -found["ci_high"], -found["ci_low"]], abs=1e-9)


@given(player_games())
def test_a_group_with_only_one_side_changes_nothing(games):
    extra = [play(100 + i, True, group="only facing") for i in range(50)]
    assert buy_rate_difference(games + extra, FOE, 5) == buy_rate_difference(games, FOE, 5)


@given(player_games())
def test_repeating_players_inside_a_match_adds_no_certainty(games):
    """The point of clustering by match: ten copies of the same match's players are
    still one match. Independent rows would shrink the interval by a factor of 3."""
    assert numbers(buy_rate_difference(games * 10, FOE, 5)) == \
        pytest.approx(numbers(buy_rate_difference(games, FOE, 5)), abs=1e-9)


@given(player_games(), st.integers(1, 5000), st.integers(1, 5000))
def test_more_comparisons_never_narrow_the_interval(games, a, b):
    few, many = (buy_rate_difference(games, FOE, n) for n in sorted((a, b)))
    assert many["ci_low"] <= few["ci_low"] + 1e-12
    assert many["ci_high"] >= few["ci_high"] - 1e-12


@given(st.booleans(), st.integers(BASELINE_FLOOR, 60))
def test_an_item_everyone_or_nobody_buys_lists_nothing(bought, n):
    games = [play(i, bought, facing=i % 2 == 0) for i in range(2 * n)]
    assert result(games, {ITEM: 2 * n})["heroes"] == []


# ── Listing ──────────────────────────────────────────────────────────────────

def test_a_clear_relationship_is_listed_alone():
    found = result(lineups(150, 0.6, 0.1))
    assert found["reason"] is None
    [row] = found["heroes"]
    assert row["enemy_hero_id"] == 0
    assert row["ci_low"] > 0 and row["difference"] == pytest.approx(0.5, abs=0.1)


@pytest.mark.parametrize("seed", range(5))
def test_no_relationship_lists_nothing(seed):
    found = result(lineups(150, 0.3, 0.3, seed=seed))
    assert (found["reason"], found["heroes"]) == (REASON_NONE_FOUND, [])
    assert found["heroes_tested"] == 16


def test_bought_less_often_is_not_listed():
    assert 0 not in [r["enemy_hero_id"] for r in result(lineups(150, 0.05, 0.6))["heroes"]]


@pytest.mark.parametrize("matches, listed", [(BASELINE_FLOOR, True), (BASELINE_FLOOR - 1, False)])
def test_the_match_floor_is_exact(matches, listed):
    """An otherwise overwhelming difference: always bought against FOE, never otherwise."""
    games = ([play(i, True) for i in range(matches)]
             + [play(100 + i, False, facing=False) for i in range(100)])
    found = result(games, {ITEM: BASELINE_FLOOR})
    assert bool(found["heroes"]) is listed
    assert found["reason"] == (None if listed else REASON_TOO_FEW_MATCHES)


def test_an_item_below_the_purchase_floor_is_not_tested():
    games = lineups(150, 0.6, 0.1)
    found = result(games, {ITEM: BASELINE_FLOOR - 1, OTHER_ITEM: 500})
    assert (found["reason"], found["heroes"]) == (REASON_TOO_FEW_PURCHASES, [])
    assert found["purchases"] == BASELINE_FLOOR - 1


def test_every_pair_at_the_scope_is_corrected_for():
    """Other items widen this item's interval; those below the floor don't count."""
    games = lineups(150, 0.6, 0.1)
    alone = result(games, {ITEM: 200})
    crowded = result(games, {ITEM: 200, OTHER_ITEM: 5, **{i: 500 for i in range(10, 110)}})
    assert (alone["pairs_tested"], crowded["pairs_tested"]) == (16, 16 * 101)
    assert crowded["heroes"][0]["ci_low"] < alone["heroes"][0]["ci_low"]


def test_no_games_at_all():
    found = result([], {})
    assert (found["reason"], found["heroes"], found["pairs_tested"]) == \
        (REASON_TOO_FEW_MATCHES, [], 0)
