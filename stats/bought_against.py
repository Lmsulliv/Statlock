"""Which enemy heroes an item is bought more often against (docs/data-model.md,
"Bought against"). Pure functions: no database, no network.

This measures what players buy, never whether the item works.
"""
import math
from collections import defaultdict
from collections.abc import Hashable, Iterable
from statistics import NormalDist
from typing import NamedTuple

from stats import BASELINE_FLOOR

REASON_TOO_FEW_MATCHES = "too_few_matches"
REASON_TOO_FEW_PURCHASES = "too_few_purchases"
REASON_NONE_FOUND = "none_found"

# Chance of any false listing across every pair tested at the scope (two-sided).
FAMILY_ERROR = 0.05

# A bound this close to zero is float rounding, not a difference.
_ROUNDING = 1e-9


class PlayerGame(NamedTuple):
    """One player in one match, for one item."""
    match_id: int
    group: Hashable                 # players compared with each other: (hero, era)
    enemy_heroes: frozenset[int]
    bought: bool


def bought_more_against(games: list[PlayerGame], purchases_by_item: dict[int, int],
                        item_id: int) -> dict:
    """The enemy heroes `item_id` is bought clearly more often against, clearest first.

    `games` is about that item. `purchases_by_item` covers every item in the same
    player-games: the correction needs to know how many pairs a reader could browse.
    """
    enemies = _enemies_over_floor(games)
    items = [i for i, count in purchases_by_item.items() if count >= BASELINE_FLOOR]
    out = {"reason": None, "purchases": purchases_by_item.get(item_id, 0),
           "heroes_tested": 0, "pairs_tested": len(enemies) * len(items), "heroes": []}
    if not enemies:
        return {**out, "reason": REASON_TOO_FEW_MATCHES}
    if item_id not in items:
        return {**out, "reason": REASON_TOO_FEW_PURCHASES}

    found = [{"enemy_hero_id": enemy, **buy_rate_difference(games, enemy, out["pairs_tested"])}
             for enemy in enemies]
    listed = sorted((f for f in found if f["ci_low"] > _ROUNDING),
                    key=lambda f: (-f["ci_low"], f["enemy_hero_id"]))
    return {**out, "reason": None if listed else REASON_NONE_FOUND,
            "heroes_tested": len(enemies), "heroes": listed}


def buy_rate_difference(games: list[PlayerGame], enemy: int, pairs_tested: int) -> dict:
    """Buy rate facing `enemy` minus buy rate not facing it, within groups, with an
    interval that is corrected for `pairs_tested` comparisons.

    Needs a group with players on both sides, in at least two matches on each side.

    The estimate is the Mantel-Haenszel weighted difference. It is computed as a
    regression on values centred on their group's mean, which gives the same number and
    also the per-match sums the cluster-robust standard error is made of.
    """
    compared = _with_both_sides(games, enemy)
    facing_share = _group_means(compared, lambda g: enemy in g.enemy_heroes)
    buy_rate = _group_means(compared, lambda g: g.bought)

    # Per match: how much it says about facing vs. not, and what it says.
    weight: dict[int, float] = defaultdict(float)
    evidence: dict[int, float] = defaultdict(float)
    for g in compared:
        facing = (enemy in g.enemy_heroes) - facing_share[g.group]
        weight[g.match_id] += facing * facing
        evidence[g.match_id] += facing * (g.bought - buy_rate[g.group])
    total_weight = math.fsum(weight.values())
    difference = math.fsum(evidence.values()) / total_weight

    matches = len(weight)
    leftover = math.fsum((evidence[m] - difference * weight[m]) ** 2 for m in weight)
    standard_error = math.sqrt(leftover * matches / (matches - 1)) / total_weight

    sides = {"facing": _side(g for g in compared if enemy in g.enemy_heroes),
             "not_facing": _side(g for g in compared if enemy not in g.enemy_heroes)}
    freedom = min(side["matches"] for side in sides.values()) - 1
    margin = standard_error * t_quantile(1 - FAMILY_ERROR / 2 / pairs_tested, freedom)
    return {"difference": difference,
            "ci_low": max(-1.0, difference - margin),
            "ci_high": min(1.0, difference + margin),
            **sides}


def t_quantile(p: float, df: int) -> float:
    """Student-t quantile, by the Cornish-Fisher expansion around the normal one
    (Abramowitz & Stegun 26.7.5).

    stats._T_95 can't serve here: the correction needs levels far beyond any table.
    Accurate from about 29 degrees of freedom, which the match floor guarantees.
    """
    z = NormalDist().inv_cdf(p)
    return (z
            + (z**3 + z) / (4 * df)
            + (5 * z**5 + 16 * z**3 + 3 * z) / (96 * df**2)
            + (3 * z**7 + 19 * z**5 + 17 * z**3 - 15 * z) / (384 * df**3)
            + (79 * z**9 + 776 * z**7 + 1482 * z**5 - 1920 * z**3 - 945 * z) / (92160 * df**4))


def _enemies_over_floor(games: list[PlayerGame]) -> list[int]:
    """Enemy heroes with enough matches on both sides of the comparison."""
    enemies = sorted({hero for g in games for hero in g.enemy_heroes})
    return [e for e in enemies if _has_enough_matches(_with_both_sides(games, e), e)]


def _has_enough_matches(compared: list[PlayerGame], enemy: int) -> bool:
    facing = {g.match_id for g in compared if enemy in g.enemy_heroes}
    not_facing = {g.match_id for g in compared if enemy not in g.enemy_heroes}
    return min(len(facing), len(not_facing)) >= BASELINE_FLOOR


def _with_both_sides(games: list[PlayerGame], enemy: int) -> list[PlayerGame]:
    """The player-games in groups that have players facing `enemy` and players not.
    Any other group has nothing to compare."""
    facing = {g.group for g in games if enemy in g.enemy_heroes}
    not_facing = {g.group for g in games if enemy not in g.enemy_heroes}
    usable = facing & not_facing
    return [g for g in games if g.group in usable]


def _group_means(games: list[PlayerGame], value) -> dict[Hashable, float]:
    totals: dict[Hashable, list[int]] = defaultdict(lambda: [0, 0])
    for g in games:
        totals[g.group][0] += value(g)
        totals[g.group][1] += 1
    return {group: total / n for group, (total, n) in totals.items()}


def _side(games: Iterable[PlayerGame]) -> dict:
    games = list(games)
    return {"matches": len({g.match_id for g in games}), "players": len(games),
            "buyers": sum(g.bought for g in games)}
