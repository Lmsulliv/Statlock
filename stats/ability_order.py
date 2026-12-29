"""Skill-order aggregation: what abilities you level, and in what order.

Pure functions, no DB/HTTP -- the storage-facing reader passes in per-game skill
sequences (from ability_events) and this module tallies them. Everything here is
DESCRIPTIVE: a player's habits can be set beside what other players do (ability
paths, below), but we report raw game counts and never a verdict (hard rule 1 keeps
the stats here; there just is no significance math to run). The wins-vs-losses split
is gated behind stats.VERDICT_FLOOR on EACH side, so a "your order in wins" claim
never rests on a couple of games.

Definitions (docs/api-findings.md, "Ability level-up extraction rule"):
- a game's skill order is its ability_ids ordered by point_number;
- the opening sequence is the first OPENING_POINTS (4) of that order;
- an ability is "maxed" at its MAX_LEVEL-th (4th) point; the first-maxed ability
  is the one that reaches its 4th point earliest (lowest point_number);
- a game's path is the first PATH_LENGTH abilities it maxed, in order
  (docs/data-model.md, "Ability paths"). It reads times, not point_number, because
  the order of points within one second is arbitrary.
"""
from collections import Counter, defaultdict
from dataclasses import dataclass
from statistics import median

from stats import BASELINE_FLOOR, VERDICT_FLOOR

OPENING_POINTS = 4   # "first four points" -- the opening skill order
MAX_LEVEL = 4        # an ability caps at 4 points (unlock + 3 upgrades)

PATH_LENGTH = 2      # two games share a path when their first two maxes match, in order
COMMON_SHARE = 0.25  # the top path is "common" from this share of the games with a path
PATHS_LISTED = 3


@dataclass(frozen=True)
class Game:
    """One game's skill-up sequence for the scoped account on one hero.

    `points` is the ability_ids in skill-up order (by point_number). `won` splits
    the wins/losses view."""
    won: bool
    points: tuple[int, ...]


def _modal_opening(games: list[Game]) -> dict | None:
    """The most common opening sequence (first OPENING_POINTS ability_ids) and how
    many of the considered games used it. Only games with at least OPENING_POINTS
    points are considered (a shorter game can't have a full opening). None when no
    game qualifies."""
    openings = [g.points[:OPENING_POINTS] for g in games
                if len(g.points) >= OPENING_POINTS]
    if not openings:
        return None
    sequence, count = Counter(openings).most_common(1)[0]
    return {"sequence": list(sequence), "games": count, "considered": len(openings)}


def _first_maxed_ability(points: tuple[int, ...]) -> int | None:
    """The ability_id that reaches MAX_LEVEL points first in this game's order, or
    None if no ability was maxed (a short game)."""
    counts: Counter[int] = Counter()
    for ability_id in points:
        counts[ability_id] += 1
        if counts[ability_id] == MAX_LEVEL:
            return ability_id
    return None


def _modal_first_maxed(games: list[Game]) -> dict | None:
    """The ability most often maxed first, and how many of the considered games did
    so. Only games where some ability reached MAX_LEVEL are considered. None when
    none qualify."""
    firsts = [a for a in (_first_maxed_ability(g.points) for g in games)
              if a is not None]
    if not firsts:
        return None
    ability_id, count = Counter(firsts).most_common(1)[0]
    return {"ability_id": ability_id, "games": count, "considered": len(firsts)}


def _facts(games: list[Game]) -> dict:
    """The two descriptive facts (opening + first-maxed) over a set of games."""
    return {
        "games": len(games),
        "opening": _modal_opening(games),
        "first_maxed": _modal_first_maxed(games),
    }


def summarize(games: list[Game], *, floor: int = VERDICT_FLOOR) -> dict:
    """Descriptive skill-order summary for one hero.

    Returns the overall opening sequence + first-maxed ability (over all games),
    plus a wins/losses `split` ONLY when EACH side has at least `floor` games -- so
    the split is shown exactly when both halves carry enough evidence to be worth
    reading, matching the honesty floor the self-baseline screens use. ability_ids
    stay raw here; the service layer decorates them with names/icons."""
    result = _facts(games)
    result["split"] = None
    wins = [g for g in games if g.won]
    losses = [g for g in games if not g.won]
    if len(wins) >= floor and len(losses) >= floor:
        result["split"] = {"wins": _facts(wins), "losses": _facts(losses)}
    return result


# ── Ability paths: the order abilities are maxed, and when ───────────────────

@dataclass(frozen=True)
class PathGame:
    """One player's game. `points` is every (ability_id, game_time_s), in any order."""
    account_id: int | None              # 0 or None: anonymized, nobody in particular
    points: tuple[tuple[int, int | None], ...]


def _times_by_ability(game: PathGame) -> dict[int, list[int] | None]:
    """ability_id -> when each of its points was taken, earliest first. None when one of
    them has no time, since any of the points could then be the missing one."""
    times: dict[int, list[int | None]] = defaultdict(list)
    for ability_id, time_s in game.points:
        times[ability_id].append(time_s)
    return {ability_id: None if None in taken else sorted(taken)
            for ability_id, taken in times.items()}


def _maxed_abilities(game: PathGame) -> list[int]:
    counts = Counter(ability_id for ability_id, _ in game.points)
    return [ability_id for ability_id, n in counts.items() if n >= MAX_LEVEL]


def _known_max_order(game: PathGame) -> list[int]:
    """The abilities maxed, in order, up to the first place where the order is unclear:
    a shared second leaves out everything from the tie on, a missing time everything."""
    times = _times_by_ability(game)
    maxed = _maxed_abilities(game)
    if any(times[ability_id] is None for ability_id in maxed):
        return []
    when = {ability_id: times[ability_id][MAX_LEVEL - 1] for ability_id in maxed}
    shared = Counter(when.values())
    order = []
    for ability_id in sorted(maxed, key=when.get):
        if shared[when[ability_id]] > 1:
            break
        order.append(ability_id)
    return order


def has_path(game: PathGame) -> bool:
    return len(_known_max_order(game)) >= PATH_LENGTH


def _most_common_third(orders: list[list[int]]) -> dict | None:
    """The ability most often maxed right after the path, over the games that got there."""
    thirds = [order[PATH_LENGTH] for order in orders if len(order) > PATH_LENGTH]
    if not thirds:
        return None
    counts = Counter(thirds)
    ability_id = min(counts, key=lambda a: (-counts[a], a))
    return {"ability_id": ability_id, "games": counts[ability_id], "considered": len(thirds)}


def _players(games: list[PathGame]) -> int:
    return len({game.account_id for game in games if game.account_id})


def path_summary(games: list[PathGame]) -> dict:
    """The most common ability paths, most games first, and what they rest on.

    `qualifying` is the games with a path. The others are `too_short` (fewer than
    PATH_LENGTH abilities maxed) or `order_unknown` (a tie or a missing time hides which
    came first). `players` counts the different players behind the qualifying games;
    `unidentified_games` are theirs by anonymized players, who can't be told apart."""
    by_path: dict[tuple[int, ...], list[tuple[PathGame, list[int]]]] = defaultdict(list)
    too_short = order_unknown = 0
    for game in games:
        order = _known_max_order(game)
        if len(_maxed_abilities(game)) < PATH_LENGTH:
            too_short += 1
        elif len(order) < PATH_LENGTH:
            order_unknown += 1
        else:
            by_path[tuple(order[:PATH_LENGTH])].append((game, order))

    with_path = [game for played in by_path.values() for game, _ in played]
    paths = [{"abilities": list(path), "games": len(played),
              "players": _players([game for game, _ in played]),
              "share": len(played) / len(with_path),
              "third": _most_common_third([order for _, order in played])}
             for path, played in by_path.items()]
    paths.sort(key=lambda p: (-p["games"], -p["players"], p["abilities"]))
    return {
        "games": len(games),
        "qualifying": len(with_path),
        "too_short": too_short,
        "order_unknown": order_unknown,
        "players": _players(with_path),
        "unidentified_games": sum(1 for game in with_path if not game.account_id),
        "has_common": bool(paths) and paths[0]["share"] >= COMMON_SHARE,
        "paths": paths[:PATHS_LISTED],
    }


def enough_players(players: int) -> bool:
    """Whether a population is worth describing. The floor counts players, not games:
    one player's games are not independent, and a few people can own a hero's games."""
    return players >= BASELINE_FLOOR


def ability_timings(games: list[PathGame], *, floor: int) -> dict[int, dict]:
    """ability_id -> the median time it is unlocked (1st point) and maxed (4th), each
    with the games behind it. A median needs `floor` games; below that it is None and
    the count stays. A maxed time covers only the games that got that far."""
    unlocked: dict[int, list[int]] = defaultdict(list)
    maxed: dict[int, list[int]] = defaultdict(list)
    for game in games:
        for ability_id, times in _times_by_ability(game).items():
            if times is None:
                continue
            unlocked[ability_id].append(times[0])
            if len(times) >= MAX_LEVEL:
                maxed[ability_id].append(times[MAX_LEVEL - 1])

    def typical(times: list[int]) -> dict:
        return {"median_s": float(median(times)) if times and len(times) >= floor else None,
                "games": len(times)}

    return {ability_id: {"unlocked": typical(unlocked[ability_id]),
                         "maxed": typical(maxed[ability_id])}
            for ability_id in unlocked}
