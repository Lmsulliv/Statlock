"""Assembly layer: the shared "backend functions".

Takes a connection + a Scope, runs api.queries, applies the pure math from
stats/, and returns plain JSON-serializable dicts. Both api.app (FastAPI) and
stats/__main__.py (the CLI) call these, so the two can never disagree on a
number -- that's the whole point of the stepping-stone CLI.

Imports stats, tracker, and ingest (to reuse account registration) only; never
FastAPI, so the CLI stays lightweight.
"""
import dataclasses
import itertools
import json
import logging
import math
import sqlite3
from datetime import date, datetime, timedelta, timezone

from stats import (
    BASELINE_FLOOR,
    VERDICT_CLEAR_STRENGTH,
    VERDICT_CLEAR_WEAKNESS,
    VERDICT_FLOOR,
    VERDICT_LEANING_STRENGTH,
    VERDICT_LEANING_WEAKNESS,
    VERDICT_NOT_ENOUGH_DATA,
    VERDICT_REASON_NO_COMPARISON,
    VERDICT_REASON_THIN_BASELINE,
    baseline_is_thin,
    games_to_floor,
    mean_interval,
    mean_priority,
    mean_verdict,
    shrunk_rate,
    split_tier,
    verdict,
    wilson_interval,
)
from stats.sessions import (
    RETURN_GAP_S,
    SESSION_GAP_S,
    by_loss_streak,
    by_session_index,
    current_run_start,
    group_sessions,
)
from stats.deaths import build_timeline
from stats.items import (
    MIN_GAMES_TO_COMPARE,
    POPULAR_SHARE,
    RANK_RANKED,
    bought_clearly_less,
    buy_rate,
    coverage_share,
    games_to_compare,
    is_popular,
    rank_status,
)
from stats import ability_order
from stats.recurring import MIN_CO_OCCURRENCE, split_recurring
from stats.trends import (
    TRENDS_WINDOW_DEFAULT,
    bucket_by_calendar,
    rolling_windows,
)

from ingest import accounts as ingest_accounts
from ingest.util import DEFAULT_USER_ID, utcnow
from tracker import rawstore
from tracker.modes import reports

from api import cache, item_notes
from api import match_detail as detail
from api import queries
from api.scope import (
    FIXED_WINDOW_DAYS,
    GAME_MODE_NORMAL,
    SINCE_RETURN,
    ResolvedComparison,
    ResolvedWindow,
    Scope,
    bracket_above,
    is_full_range,
    overlapped_era_ids,
    snap_badge_range,
)

log = logging.getLogger(__name__)

_RATE_DP = 4   # decimal places for rates (keeps JSON clean and deterministic)
_TIME_DP = 1   # decimal places for purchase-timing seconds
_METRIC_DP = 2  # decimal places for continuous metrics (net worth/min, KDA, ...)

# How many accounts one user may link (user_accounts rows). Their self account
# from first login is one of these rows, so it counts toward the cap.
MAX_ACCOUNTS_PER_USER = 10


class AccountLimitError(Exception):
    """A user tried to link more than MAX_ACCOUNTS_PER_USER accounts. The API turns
    this into a 409 (add_account raises it before touching the DB)."""


def _round(x: float | None, ndigits: int = _RATE_DP) -> float | None:
    return None if x is None else round(x, ndigits)


def _is_provisional(rows: list[dict]) -> bool:
    """True when any contributing row is a discovery summary awaiting full
    metadata (source == 'summary'; see v_account_matches). The top-level
    `provisional` flag every summary-capable screen carries, so the UI can badge a
    result as "will improve" and re-poll. Rows without a `source` key (never
    summary-backed) count as full."""
    return any(r.get("source") == "summary" for r in rows)


def _resolved(conn: sqlite3.Connection, scope: Scope) -> Scope | None:
    """Scope with account_id filled from the is_self account and its date window
    and comparison group resolved. None if no account can be resolved (empty DB) -- callers return an
    empty state."""
    if scope.account_id is None:
        account_id = queries.resolve_self_account_id(conn)
        if account_id is None:
            return None
        scope = dataclasses.replace(scope, account_id=account_id)
    return _with_comparison(conn, _with_window(conn, scope))


def _with_window(conn: sqlite3.Connection, scope: Scope) -> Scope:
    """Scope with its date_window preset turned into dates and baseline eras. A
    no-op without a preset, or when already resolved (improvement hands its
    resolved scope on to matchups and items)."""
    if scope.date_window is None or scope.resolved_window is not None:
        return scope
    today = utcnow().astimezone(timezone.utc).date()
    date_from, reason = _window_start(conn, scope, today)
    # With nothing to filter on, the baselines stay exactly as with no window.
    baseline_eras = (scope.era_ids if date_from is None else
                     overlapped_era_ids(queries.list_eras(conn), date_from, scope.era_ids))
    return dataclasses.replace(scope, resolved_window=ResolvedWindow(
        date_from=date_from, date_to=today.isoformat(),
        baseline_era_ids=baseline_eras, reason=reason))


def _window_start(conn: sqlite3.Connection, scope: Scope,
                  today: date) -> tuple[str | None, str | None]:
    """(first UTC day, None), or (None, reason) when "since I came back" has no
    break to start from."""
    if scope.date_window != SINCE_RETURN:
        days = FIXED_WINDOW_DAYS[scope.date_window]
        return (today - timedelta(days=days)).isoformat(), None
    # An untracked account's gaps are holes in our data, not breaks from the game.
    if scope.account_id is None or not queries.is_tracked(conn, scope.account_id):
        return None, "untracked"
    start = current_run_start(queries.account_match_times(conn, scope.account_id))
    if start is None:
        return None, "no_break"
    return _instant(start).astimezone(timezone.utc).date().isoformat(), None


def _with_comparison(conn: sqlite3.Connection, scope: Scope) -> Scope:
    """Scope with its comparison group turned into a bracket. Like _with_window, a
    no-op at the default setting or when already resolved."""
    if scope.compare_to is None or scope.resolved_comparison is not None:
        return scope
    return dataclasses.replace(scope, resolved_comparison=_bracket_above_me(conn, scope))


def _bracket_above_me(conn: sqlite3.Connection, scope: Scope) -> ResolvedComparison:
    if scope.game_mode != GAME_MODE_NORMAL:
        return ResolvedComparison(None, "street_brawl")
    rank = _current_rank(conn, scope.account_id)
    # The same badge names a different rank in the old system, so an old-system
    # rank can't place the account on today's ladder.
    if rank is None or rank["rank_system"] != _current_rank_system(conn):
        return ResolvedComparison(None, "no_rank")
    badges = bracket_above(rank["badge"])
    return ResolvedComparison(badges, None if badges else "top_bracket")


def _current_rank(conn: sqlite3.Connection, account_id: int | None) -> dict | None:
    if account_id is None:
        return None
    return rank_timeline(conn, account_id, now=utcnow)["current_rank"]


def _current_rank_system(conn: sqlite3.Connection) -> str | None:
    season = season_for(queries.list_ranked_seasons(conn), utcnow().isoformat())
    return season["rank_system"] if season else None


def scope_comparison(conn: sqlite3.Connection, scope: Scope) -> dict:
    """Who the baselines describe when comparing with the bracket above, or why
    there is no such bracket. Backs the printed scope, like scope_window.

    The live baselines rest on matches recorded here, which can be much older than
    the stored ones, so their size and newest match are part of the description."""
    out = dict.fromkeys(("compare_to", "reason", "current_rank", "bracket", "local_games",
                         "local_newest_match_at", "local_bracket_name"))
    if scope.compare_to is None:
        return out
    scope = resolve_scope(conn, scope)
    group = scope.resolved_comparison
    rank = _current_rank(conn, scope.account_id)
    out.update(compare_to=scope.compare_to, reason=group.reason, current_rank=rank)
    if group.badges is None:
        return out

    badge_min, badge_max = group.badges
    tiers = queries.list_ranks(conn)
    bracket = resolve_badge(badge_min, rank["rank_system"], tiers)
    local = queries.population_size(conn, scope)
    out.update(
        bracket={"tier": bracket["tier"], "name": bracket["name"],
                 "badge_min": badge_min, "badge_max": badge_max},
        local_games=local["games"], local_newest_match_at=local["newest_at"])
    if local["newest_at"] is not None:
        season = season_for(queries.list_ranked_seasons(conn), local["newest_at"])
        if season and season["rank_system"] != rank["rank_system"]:
            out["local_bracket_name"] = resolve_badge(
                badge_min, season["rank_system"], tiers)["name"]
    return out


def resolve_scope(conn: sqlite3.Connection, scope: Scope) -> Scope:
    """Scope with its date window and comparison group resolved, for callers that
    print the scope. With no account at all the fixed date presets still have
    dates to print."""
    return _resolved(conn, scope) or _with_comparison(conn, _with_window(conn, scope))


def scope_window(conn: sqlite3.Connection, scope: Scope) -> dict:
    """What the scope's date window means right now: its dates and the whole eras
    the population baselines cover. Backs the printed scope (presentation rule 4),
    since several analytical endpoints return bare lists that can't carry it."""
    scope = resolve_scope(conn, scope)
    window = scope.resolved_window
    covered = scope.baseline_era_ids
    return {
        "date_window": scope.date_window,
        "date_from": window.date_from if window else None,
        "date_to": window.date_to if window else None,
        "reason": window.reason if window else None,
        "gap_days": RETURN_GAP_S // (24 * 60 * 60),
        "baseline_all_time": covered is None,
        "baseline_eras": _eras_with_ends(conn, covered or ()),
    }


def _eras_with_ends(conn: sqlite3.Connection, era_ids: tuple[int, ...]) -> list[dict]:
    """The given eras, oldest first, each ending where the next era begins."""
    era_rows = queries.list_eras(conn)
    ends = [e["started_at"] for e in era_rows[1:]] + [None]
    return [{"era_id": e["era_id"], "label": e["label"],
             "started_at": e["started_at"], "ended_at": end}
            for e, end in zip(era_rows, ends) if e["era_id"] in era_ids]


def _thin_reason(baseline_n: int) -> str | None:
    """verdict_reason for a population-baselined row (stats decides 'thin')."""
    return VERDICT_REASON_THIN_BASELINE if baseline_is_thin(baseline_n) else None


def _empty_reason(scope: Scope) -> str | None:
    """verdict_reason for a population-baselined row with no baseline games: named
    only when the viewer chose the comparison group that turned out empty."""
    return VERDICT_REASON_NO_COMPARISON if scope.compare_to else None


def _games_needed(games: int, baseline_n: int) -> int | None:
    """How many more of the player's games before a population-baselined row can
    earn a verdict. None when no number of them would do it: the baseline itself is
    missing or thin."""
    if baseline_n == 0 or baseline_is_thin(baseline_n):
        return None
    return games_to_floor(games)


def _stat_fields(wins: int, games: int, global_wins: int, global_matches: int,
                 *, population: bool = False, empty_reason: str | None = None) -> dict:
    """The shared statistics block: winrate + Wilson interval + shrinkage +
    verdict. Used identically by matchup and item rows.

    population=True marks the baseline as a population sample (matchups, items),
    so its size gates the verdict through the baseline sample floor and a thin one
    is reported as verdict_reason="thin_baseline". Self-baselined callers (tilt,
    recurring, hero records) leave it False: their baseline is the account's own
    record, so the floor doesn't apply and verdict_reason is always None.
    empty_reason is the verdict_reason when there is no baseline (_empty_reason)."""
    low, high = wilson_interval(wins, games)
    winrate = wins / games if games else None
    fields = {
        "winrate": _round(winrate),
        "ci_low": _round(low),
        "ci_high": _round(high),
        "global_matches": global_matches,
    }
    if global_matches > 0:
        global_rate = global_wins / global_matches
        adjusted = shrunk_rate(wins, games, global_rate)
        fields.update({
            "global_rate": _round(global_rate),
            "adjusted_rate": _round(adjusted),
            # delta is the shrinkage-adjusted gap (spec's "Adjusted delta");
            # raw_delta is the plain personal-minus-global the user also wanted.
            "delta": _round(adjusted - global_rate),
            "raw_delta": _round(winrate - global_rate) if winrate is not None else None,
            "verdict": verdict(wins, games, global_rate,
                               baseline_n=global_matches if population else None),
            "verdict_reason": _thin_reason(global_matches) if population else None,
        })
    else:
        # No baseline for this scope -> nothing to compare against.
        fields.update({
            "global_rate": None, "adjusted_rate": None, "delta": None,
            "raw_delta": None, "verdict": VERDICT_NOT_ENOUGH_DATA,
            "verdict_reason": empty_reason,
        })
    return fields


def _significant(row: dict) -> bool:
    """A confirmed call (used by the items sort and the improvement digest)."""
    return row["verdict"] in (VERDICT_CLEAR_STRENGTH, VERDICT_CLEAR_WEAKNESS)


# ── Matchups ─────────────────────────────────────────────────────────────────

def matchups(conn: sqlite3.Connection, scope: Scope,
             hero_id: int | None = None) -> list[dict]:
    """One row per enemy hero (optionally restricted to a hero you play).

    When hero_id is given, each row's baseline is the (hero, enemy) global rate.
    When it is omitted, personal counts are aggregated across the heroes you
    actually played, and the baseline is summed over exactly those same
    (your hero, enemy) pairs so personal and global stay comparable.
    """
    scope = _resolved(conn, scope)
    if scope is None:
        return []

    personal = queries.personal_matchups(conn, scope, my_hero_id=hero_id)
    snapshot = queries.latest_snapshot_id(conn)
    baseline = cache.cached_baseline_matchups(conn, scope, snapshot) if snapshot else {}
    names = queries.hero_names(conn)
    images = queries.hero_images(conn)

    # Kill trades per enemy hero (design note 3), from the same scope. A separate
    # query so it can't perturb the games-faced counts above; raw counts only --
    # any future kill-trade verdict would belong in stats/, not here.
    trades = {t["enemy_hero"]: t
              for t in queries.personal_kill_trades(conn, scope, my_hero_id=hero_id)}

    agg: dict[int, dict] = {}
    for row in personal:
        enemy = row["enemy_hero"]
        bucket = agg.setdefault(enemy, {"games": 0, "wins": 0, "gw": 0, "gm": 0})
        bucket["games"] += row["games"]
        bucket["wins"] += row["wins"] or 0
        b = baseline.get((row["my_hero"], enemy))
        if b:
            bucket["gw"] += b["wins"]
            bucket["gm"] += b["matches"]

    rows = []
    for enemy, b in agg.items():
        # Every aggregated enemy is returned; min_games is an "enough to judge"
        # line the UI reads off the verdict, not a row filter. Thin rows still
        # resolve to not_enough_data via the stats floor.
        t = trades.get(enemy, {})
        row = {
            "enemy_hero_id": enemy,
            "enemy_hero_name": names.get(enemy, str(enemy)),
            "enemy_hero_image_url": images.get(enemy),
            "games": b["games"],
            "wins": b["wins"],
            "kills_by_them_on_you": t.get("kills_by_them_on_you", 0),
            "kills_by_you_on_them": t.get("kills_by_you_on_them", 0),
        }
        row.update(_stat_fields(b["wins"], b["games"], b["gw"], b["gm"], population=True,
                                empty_reason=_empty_reason(scope)))
        rows.append(row)

    # Default order is alphabetical by enemy hero; the UI re-sorts on click.
    rows.sort(key=lambda r: r["enemy_hero_name"].lower())
    return rows


def matchup_games(conn: sqlite3.Connection, scope: Scope, hero_id: int,
                  enemy_hero_id: int) -> list[dict]:
    """The games behind one hero-page matchup row: as many as the row counts."""
    scope = _resolved(conn, scope)
    if scope is None:
        return []
    return [{**game, "won": _bool(game["won"])}
            for game in queries.personal_matchup_games(conn, scope, hero_id, enemy_hero_id)]


# ── Death patterns (kill_events aggregated for coaching) ─────────────────────

def death_patterns(conn: sqlite3.Connection, scope: Scope) -> dict:
    """Coaching aggregates over the scoped match set's kill_events:

    - `by_enemy_hero`: which enemy heroes kill you most, as RAW deaths plus the
      games you faced them (so a big count off many games reads differently than
      off a few). No verdict / interval: there is no stored per-matchup death
      baseline, so -- like the match-detail kill trades -- we never fabricate one.
      Any future death verdict would need a baseline and would live in stats/.
    - `by_damage_source`: which enemy heroes deal you the most damage, as average
      GROSS damage per game (damage_matrix, materialized into
      damage_taken_sources). Like by_enemy_hero it is a raw relative ranking with
      no verdict -- damage_matrix is pre-mitigation and does not reconcile with the
      net damage-taken total (api-findings), so there is no honest baseline.
    - `timeline`: your deaths bucketed into game-minute bins, each compared to a
      LIVE population baseline (everyone else at this scope). Fewer deaths is good,
      so higher_is_better=False flips the verdict tier -- identical to the `deaths`
      metric on Performance -- and the same _metric_fields machinery attaches the
      t-interval + verdict. A bin with no population comes back not_enough_data.
    """
    empty = {"by_enemy_hero": [], "by_damage_source": [], "timeline": [],
             "total_deaths": 0, "games": 0}
    scope = _resolved(conn, scope)
    if scope is None:
        return empty
    games = queries.scoped_match_count(conn, scope)
    if games == 0:
        return empty

    names = queries.hero_names(conn)
    images = queries.hero_images(conn)

    by_hero = []
    for r in queries.death_by_enemy_hero(conn, scope):
        enemy = r["enemy_hero"]
        by_hero.append({
            "enemy_hero_id": enemy,
            "enemy_hero_name": names.get(enemy, str(enemy)),
            "enemy_hero_image_url": images.get(enemy),
            "deaths": r["deaths"] or 0,
            "games_faced": r["games_faced"],
        })
    # Worst killer first; ties broken by games faced, then name for a stable order.
    by_hero.sort(key=lambda r: (-r["deaths"], -r["games_faced"],
                                r["enemy_hero_name"].lower()))

    by_damage = []
    for r in queries.damage_taken_by_enemy_hero(conn, scope):
        enemy = r["enemy_hero"]
        total = r["total_damage"] or 0
        faced = r["games_faced"]
        by_damage.append({
            "enemy_hero_id": enemy,
            "enemy_hero_name": names.get(enemy, str(enemy)),
            "enemy_hero_image_url": images.get(enemy),
            "total_damage": total,
            "games_faced": faced,
            "avg_per_game": _round(total / faced, 1) if faced else 0.0,
        })
    # Hardest-hitting enemy first; ties broken by games faced, then name.
    by_damage.sort(key=lambda r: (-r["avg_per_game"], -r["games_faced"],
                                  r["enemy_hero_name"].lower()))

    death_times = [(d["match_id"], d["game_time_s"])
                   for d in queries.personal_death_times(conn, scope)]
    pop_games, pop_by_minute = queries.population_death_timeline(conn, scope)
    timeline = []
    for b in build_timeline(games, death_times, pop_by_minute, pop_games):
        fields = _metric_fields(b["per_game_counts"], b["baseline_mean"],
                                b["baseline_games"], higher_is_better=False,
                                empty_reason=_empty_reason(scope))
        timeline.append({"minute": b["minute"], "label": b["label"],
                         "deaths": b["deaths"], **fields})

    total_deaths = sum(b["deaths"] for b in timeline)
    return {"by_enemy_hero": by_hero, "by_damage_source": by_damage,
            "timeline": timeline, "total_deaths": total_deaths, "games": games}


# ── Items (per hero) ─────────────────────────────────────────────────────────

def items(conn: sqlite3.Connection, scope: Scope, hero_id: int) -> list[dict]:
    """One row per item for a chosen hero, plus a purchase-timing delta."""
    scope = _resolved(conn, scope)
    if scope is None:
        return []

    personal = queries.personal_item_stats(conn, scope, hero_id)
    snapshot = queries.latest_snapshot_id(conn)
    baseline = cache.cached_baseline_item_stats(conn, scope, hero_id, snapshot) if snapshot else {}
    names = queries.item_names(conn)
    images = queries.item_images(conn)

    # min_games no longer drops thin item rows; they appear without a verdict
    # (see matchups()). The UI renders the not_enough_data state honestly.
    rows = [_item_row(scope, p, baseline.get(p["item_id"], {}), names, images)
            for p in personal]
    rows.sort(key=lambda r: (0 if _significant(r) else 1,
                             -(abs(r["delta"]) if r["delta"] is not None else 0.0),
                             -r["games"], r["item_id"]))
    return rows


def _item_row(scope: Scope, personal: dict, baseline: dict, names: dict[int, str],
              images: dict[int, str | None]) -> dict:
    """One item on one hero: the player's record and timing with it against the
    baseline's. Shared by the hero Items table and the item page, so they can't differ."""
    item_id = personal["item_id"]
    personal_buy = personal["avg_purchase_s"]
    global_buy = baseline.get("avg_purchase_s")
    timing_delta = (
        personal_buy - global_buy
        if personal_buy is not None and global_buy is not None else None
    )
    row = {
        "item_id": item_id,
        "item_name": names.get(item_id, str(item_id)),
        "item_image_url": images.get(item_id),
        "games": personal["games"],
        "wins": personal["wins"],
        "avg_purchase_s": _round(personal_buy, _TIME_DP),
        "global_avg_purchase_s": _round(global_buy, _TIME_DP),
        "purchase_timing_delta_s": _round(timing_delta, _TIME_DP),
    }
    row.update(_stat_fields(personal["wins"], personal["games"], baseline.get("wins", 0),
                            baseline.get("matches", 0), population=True,
                            empty_reason=_empty_reason(scope)))
    return row


# ── The item page (presentation-spec "Item page") ────────────────────────────

# Every live tier-5 item costs this, which is a placeholder and not a price
# (api-findings, "Descriptive fields").
_PLACEHOLDER_COST = 9999


def item_page(conn: sqlite3.Connection, scope: Scope, item_id: int) -> dict | None:
    """What an item does, who buys it and when. None for an unknown item.

    Not about any account: scope.account_id is only read to resolve the two settings
    that are relative to one, and is None when there is no account the viewer may see."""
    reference = queries.item_reference(conn, item_id)
    if reference is None:
        return None
    scope, not_applied = _drop_account_settings(scope)
    scope = _with_comparison(conn, _with_window(conn, scope))
    return {"item": _item_reference(conn, reference),
            "population": {**_item_population(conn, scope, item_id), "not_applied": not_applied},
            "bought_against": _bought_against(conn, scope, item_id),
            "notes": _item_notes(conn, item_id)}


def _item_reference(conn: sqlite3.Connection, row: dict) -> dict:
    details = row.pop("details_json")
    return {
        **row,
        "cost": None if row["cost"] == _PLACEHOLDER_COST else row["cost"],
        "is_active": _bool(row["is_active"]),
        "is_disabled": _bool(row["is_disabled"]),
        "details": json.loads(details) if details else [],
        "components": queries.item_components(conn, row["item_id"]),
    }


def item_list(conn: sqlite3.Connection) -> list[dict]:
    """The Items tab: reference data only, so it takes no scope."""
    return [{**row, "is_disabled": _bool(row["is_disabled"])}
            for row in queries.item_list(conn)]


def _bool(flag: int | None) -> bool | None:
    return None if flag is None else bool(flag)


def _drop_account_settings(scope: Scope) -> tuple[Scope, list[str]]:
    """With no account, the settings that are relative to one can't be resolved. Drop
    them and name them, so the page can say they were not applied."""
    if scope.account_id is not None:
        return scope, []
    dropped = []
    if scope.date_window == SINCE_RETURN:
        dropped.append(scope.date_window)
        scope = dataclasses.replace(scope, date_window=None)
    if scope.compare_to is not None:
        dropped.append(scope.compare_to)
        scope = dataclasses.replace(scope, compare_to=None)
    return scope, dropped


def _item_population(conn: sqlite3.Connection, scope: Scope, item_id: int) -> dict:
    """Heroes by buy rate with their purchase times, and what those numbers cover. The
    scope is already resolved."""
    out = {"reason": _no_population_reason(scope), "comparison_reason": None,
           "floor": BASELINE_FLOOR, "coverage": None, "heroes": []}
    if out["reason"] == "no_comparison":
        out["comparison_reason"] = scope.resolved_comparison.reason
    if out["reason"]:
        return out

    snapshot = queries.latest_snapshot_id(conn) or 0      # ids start at 1, so 0 has no rows
    data = cache.cached_baseline_item_population(conn, scope, snapshot, item_id)
    out["coverage"] = _item_coverage(conn, scope, snapshot, data)
    if not data["used"]:
        return {**out, "reason": "no_baseline"}
    if all(h["buyers"] is None for h in data["heroes"].values()):
        return {**out, "reason": "no_purchases"}
    return {**out, "heroes": _ranked_buyers(conn, data)}


def _no_population_reason(scope: Scope) -> str | None:
    """Why a resolved scope selects no population at all, or None when it does."""
    if scope.game_mode != GAME_MODE_NORMAL:       # stored baselines are Normal-only
        return "street_brawl"
    if scope.baseline_badges is None:
        return "no_comparison"
    return "no_eras" if scope.baseline_era_ids == () else None


def _bought_against(conn: sqlite3.Connection, scope: Scope, item_id: int) -> dict:
    """The enemy heroes the item is bought more often against, among the matches analyzed
    here, and which matches those are. The scope is already resolved."""
    out = {"reason": _no_population_reason(scope), "floor": BASELINE_FLOOR,
           "all_time": scope.baseline_era_ids is None, "eras": [], "brackets": None,
           "matches": None, "unranked_matches_left_out": None, "purchases": None,
           "heroes_tested": None, "pairs_tested": None, "heroes": []}
    if out["reason"]:
        return out

    found = dict(cache.cached_bought_against(conn, scope, item_id))
    ranked_from, ranked_to = found.pop("ranked_from"), found.pop("ranked_to")
    names, images = queries.hero_names(conn), queries.hero_images(conn)
    heroes = [{**_hero_fields(row["enemy_hero_id"], names, images),
               "difference": _round(row["difference"]),
               "ci_low": _round(row["ci_low"]), "ci_high": _round(row["ci_high"]),
               "facing": row["facing"], "not_facing": row["not_facing"]}
              for row in found["heroes"]]
    return {**out, **found, "heroes": heroes,
            "eras": _eras_with_ends(conn, scope.baseline_era_ids or ()),
            "brackets": _rank_brackets(conn, scope, ranked_from, ranked_to)}


def _hero_fields(hero_id: int, names: dict, images: dict) -> dict:
    return {"hero_id": hero_id, "hero_name": names.get(hero_id, str(hero_id)),
            "hero_image_url": images.get(hero_id)}


def _rank_brackets(conn: sqlite3.Connection, scope: Scope, ranked_from: str | None,
                   ranked_to: str | None) -> list[dict] | None:
    """The decade brackets a narrowed range covers; None for all ranks. They are named for
    the dates of the ranked matches counted, or for the eras when there are none."""
    if is_full_range(*scope.baseline_badges):
        return None
    seasons = (_seasons_of_eras(conn, scope.baseline_era_ids) if ranked_from is None else
               _seasons_between(queries.list_ranked_seasons(conn), ranked_from, ranked_to))
    names = _tier_names(conn, seasons)
    badge_min, badge_max = scope.baseline_badges
    return [_bracket(names, *snap_badge_range(low, low))
            for low in range(badge_min, badge_max + 1, 10)]


def _item_notes(conn: sqlite3.Connection, item_id: int) -> list[dict]:
    """The author's notes on the item, each with its era and whether a newer era has been
    confirmed since. Eras are matched by the instant they start, not by text or id."""
    eras = {_instant(e["started_at"]): e["label"] for e in queries.list_eras(conn)}
    names, images = queries.hero_names(conn), queries.hero_images(conn)
    notes = []
    for note in item_notes.notes_for(item_id):
        enemy, started = note["enemy_hero_id"], _instant(note["era_started_at"])
        notes.append({
            "text": note["text"],
            "written_on": note["written_on"],
            "enemy_hero": None if enemy is None else _hero_fields(enemy, names, images),
            "era": {"label": eras.get(started), "started_at": note["era_started_at"]},
            "is_stale": started != max(eras, default=None),
        })
    return notes


def _population_rate(counts: dict) -> float | None:
    """A hero's population buy rate, or None when it isn't solid enough to rank."""
    if rank_status(counts["buyers"], counts["games"]) != RANK_RANKED:
        return None
    return buy_rate(counts["buyers"], counts["games"])


def _ranked_buyers(conn: sqlite3.Connection, data: dict) -> list[dict]:
    names, images = queries.hero_names(conn), queries.hero_images(conn)
    rows = [
        {"hero_id": hero_id,
         "hero_name": names.get(hero_id, str(hero_id)),
         "hero_image_url": images.get(hero_id),
         "games": counts["games"],
         "buyers": counts["buyers"],
         "buy_rate": _round(_population_rate(counts)),
         "avg_purchase_s": _round(data["purchase_times"].get(hero_id), _TIME_DP),
         "rank_status": rank_status(counts["buyers"], counts["games"])}
        for hero_id, counts in data["heroes"].items()
    ]
    rows.sort(key=lambda r: (r["rank_status"] != RANK_RANKED, -(r["buy_rate"] or 0),
                             -r["games"], r["hero_name"].lower()))
    return rows


def _item_coverage(conn: sqlite3.Connection, scope: Scope, snapshot: int, data: dict) -> dict:
    """Which eras and rank brackets the item page's numbers rest on, which are missing
    and why, and the share of the scope's games that leaves."""
    games = queries.baseline_bracket_games(conn, scope, snapshot)
    # .get: `data` is cached, so a refresh can land between the two reads.
    games_used = sum(games.get(bracket, 0) for bracket in data["used"])
    games_in_scope = sum(games.values())
    missing = _missing_brackets(conn, scope, data)

    def covered(era: dict) -> dict:
        key = era["era_id"] or 0
        era_ids = None if era["era_id"] is None else (era["era_id"],)
        names = _tier_names(conn, _seasons_of_eras(conn, era_ids))
        return {**era,
                "used": [_bracket(names, lo, hi) for era_id, lo, hi in data["used"]
                         if era_id == key],
                "missing": [{**_bracket(names, lo, hi), "reason": reason}
                            for (era_id, lo, hi), reason in sorted(missing.items())
                            if era_id == key]}

    return {
        "all_time": scope.baseline_era_ids is None,
        "games_used": games_used,
        "games_in_scope": games_in_scope,
        "share": _round(coverage_share(games_used, games_in_scope)),
        "eras": [covered(era) for era in _baseline_eras(conn, scope)],
    }


_NO_RANK_NAME = {"name": None, "earlier_name": None, "renamed_at": None}


def _bracket(tier_names: dict[int, dict], badge_min: int, badge_max: int) -> dict:
    """One decade bracket. Badges 0-9 are games with no recorded rank, so no name."""
    named = tier_names.get(badge_min // 10) if badge_min >= 10 else None
    return {"badge_min": badge_min, "badge_max": badge_max, **(named or _NO_RANK_NAME)}


def _baseline_eras(conn: sqlite3.Connection, scope: Scope) -> list[dict]:
    """The eras the baselines cover, with their dates; one unnamed era for all-time."""
    if scope.baseline_era_ids is None:
        return [{"era_id": None, "label": None, "started_at": None, "ended_at": None}]
    return _eras_with_ends(conn, scope.baseline_era_ids)


def _missing_brackets(conn: sqlite3.Connection, scope: Scope, data: dict) -> dict[tuple, str]:
    """(era_id, badge_min, badge_max) -> why that bracket is not in the numbers.

    A bracket with data on one side is in data["skipped"]. One with neither side shows
    up only through a failed call or an era never fetched; when its calls worked, nobody
    played there and it is not missing."""
    failed = queries.failed_baseline_calls(conn)
    fetched = queries.fetched_baseline_eras(conn)
    used, skipped = set(data["used"]), set(data["skipped"])
    badge_min, badge_max = scope.baseline_badges
    decades = [snap_badge_range(low, low) for low in range(badge_min, badge_max + 1, 10)]

    missing = {}
    for era_id in (0,) if scope.baseline_era_ids is None else scope.baseline_era_ids:
        in_era = {b for b in skipped if b[0] == era_id} | {(era_id, *d) for d in decades}
        for bracket in in_era - used:
            low = bracket[1]
            if low < 10:
                # item-stats never reports games with no recorded rank, so a failed
                # call here is beside the point: a retry would not fill the bracket.
                reason = "not_reported" if bracket in skipped else None
            elif (era_id, "item-stats", low) in failed or (era_id, "hero-stats", 0) in failed:
                reason = "fetch_failed"
            elif bracket in skipped:
                reason = "not_reported"
            else:
                reason = None if era_id in fetched else "not_fetched"
            if reason:
                missing[bracket] = reason
    return missing


def item_use(conn: sqlite3.Connection, scope: Scope, item_id: int) -> dict | None:
    """The scoped account's own use of one item, per hero it plays: how often it buys
    the item (with an interval) beside the population's rate, and the hero Items table's
    row for it. None for an unknown item."""
    if queries.item_reference(conn, item_id) is None:
        return None
    out = {"reason": None, **_buy_rate_fields(0, 0), "games": 0, "heroes": []}
    scope = _resolved(conn, scope)
    if scope is None:
        return out
    if scope.game_mode != GAME_MODE_NORMAL:       # nothing to compare Brawl games with
        return {**out, "reason": "street_brawl"}

    personal = queries.personal_item_use(conn, scope, item_id)
    snapshot = queries.latest_snapshot_id(conn) or 0
    population = cache.cached_baseline_item_population(conn, scope, snapshot, item_id)["heroes"]
    hero_names, hero_images = queries.hero_names(conn), queries.hero_images(conn)
    names, images = queries.item_names(conn), queries.item_images(conn)

    heroes = []
    for p in personal:
        hero_id = p["hero_id"]
        counts = population.get(hero_id, {"buyers": None, "games": 0})
        row = None
        if p["games"]:
            baseline = cache.cached_baseline_item_stats(conn, scope, hero_id, snapshot)
            row = _item_row(scope, {**p, "item_id": item_id}, baseline.get(item_id, {}),
                            names, images)
        heroes.append({
            "hero_id": hero_id,
            "hero_name": hero_names.get(hero_id, str(hero_id)),
            "hero_image_url": hero_images.get(hero_id),
            "hero_games": p["hero_games"],
            **_buy_rate_fields(p["games"], p["hero_games"]),
            "population_buy_rate": _round(_population_rate(counts)),
            "population_games": counts["games"],
            "item": row,
        })
    games = sum(p["hero_games"] for p in personal)
    return {**out, **_buy_rate_fields(sum(p["games"] for p in personal), games),
            "games": games, "heroes": heroes}


def _buy_rate_fields(buyers: int, games: int) -> dict:
    """A player's own buy rate with its interval: one yes or no per game, so Wilson."""
    low, high = wilson_interval(buyers, games)
    return {"buyers": buyers, "buy_rate": _round(buy_rate(buyers, games)),
            "ci_low": _round(low), "ci_high": _round(high)}


# ── Popular items bought less often (presentation-spec, "Heroes") ─────────────

def popular_items(conn: sqlite3.Connection, scope: Scope, hero_id: int) -> dict:
    """Items popular on a hero in the baseline population that the scoped account buys
    clearly less often, or the reason there are none. Describes a difference, no verdict."""
    out = {"reason": None, "comparison_reason": None, "games": 0,
           "games_minimum": MIN_GAMES_TO_COMPARE, "games_needed": None,
           "popular_share": POPULAR_SHARE, "popular_count": None,
           "population_games": None, "coverage": None, "items": []}
    scope = _resolved(conn, scope)
    if scope is None:
        return {**out, "reason": "too_few_games", "games_needed": games_to_compare(0)}
    games = out["games"] = queries.personal_hero_games(conn, scope, hero_id)
    out["reason"] = _no_population_reason(scope)
    if out["reason"] == "no_comparison":
        out["comparison_reason"] = scope.resolved_comparison.reason
    if out["reason"]:
        return out

    snapshot = queries.latest_snapshot_id(conn) or 0      # ids start at 1, so 0 has no rows
    population = cache.cached_baseline_hero_buy_counts(conn, scope, snapshot, hero_id)
    out["population_games"] = population["games"]
    out["coverage"] = _item_coverage(conn, scope, snapshot, population)
    # A baseline problem is named first: more games would not fix it.
    if population["games"] == 0:
        return {**out, "reason": "no_baseline"}
    if baseline_is_thin(population["games"]):
        return {**out, "reason": "thin_baseline"}
    out["games_needed"] = games_to_compare(games)
    if out["games_needed"] > 0:
        return {**out, "reason": "too_few_games"}

    popular = _popular_on_hero(conn, population)
    bought = {row["item_id"]: row["games"]
              for row in queries.personal_item_stats(conn, scope, hero_id)}
    items = [{"item_id": item["item_id"], "name": item["name"], "image_url": item["image_url"],
              "games": games, **_buy_rate_fields(bought.get(item["item_id"], 0), games),
              "population_buy_rate": _round(rate), "population_games": population["games"]}
             for item, rate in popular
             if bought_clearly_less(bought.get(item["item_id"], 0), games, rate)]
    reason = None if items else "none_below" if popular else "nothing_popular"
    return {**out, "reason": reason, "popular_count": len(popular), "items": items}


def _popular_on_hero(conn: sqlite3.Connection, population: dict) -> list[tuple[dict, float]]:
    """(item, population buy rate) of every popular item still in the shop, most popular
    first. item_list leaves out the items with only an internal name."""
    rated = [(item, buy_rate(population["buyers"].get(item["item_id"]), population["games"]))
             for item in queries.item_list(conn) if not item["is_disabled"]]
    return sorted(((item, rate) for item, rate in rated if is_popular(rate)),
                  key=lambda pair: (-pair[1], pair[0]["name"].lower()))


def hero_skill_order(conn: sqlite3.Connection, scope: Scope, hero_id: int) -> dict:
    """The scoped account's skill order on one hero: its most common opening
    sequence and first-maxed ability, plus a wins/losses split when each side
    clears the sample-size floor. Then its ability paths and their timing beside the
    live population's (docs/data-model.md, "Ability paths"). A descriptive comparison:
    raw sequences, times and game counts, never a verdict. Empty games=0 state when the
    account/hero has no ability data; population is None only with no account at all."""
    scope = _resolved(conn, scope)
    if scope is None:
        return {"hero_id": hero_id, "games": 0, "opening": None, "first_maxed": None,
                "split": None, "path": _own_paths([], {}), "population": None, "timing": []}

    # Group the flat point rows into one ordered sequence per match. The query
    # already orders by (match_id, point_number), so points append in skill order.
    games_by_match: dict[int, dict] = {}
    for r in queries.personal_ability_points(conn, scope, hero_id):
        g = games_by_match.setdefault(r["match_id"], {"won": bool(r["won"]), "points": []})
        g["points"].append((r["ability_id"], r["game_time_s"]))
    games = [ability_order.Game(won=g["won"], points=tuple(a for a, _ in g["points"]))
             for g in games_by_match.values()]
    timed = [ability_order.PathGame(scope.account_id, tuple(g["points"]))
             for g in games_by_match.values()]

    summary = ability_order.summarize(games)
    lookup = queries.ability_assets(conn)

    def _decorate(facts: dict) -> dict:
        opening, first_maxed = facts["opening"], facts["first_maxed"]
        return {
            "games": facts["games"],
            "opening": None if opening is None else {
                "sequence": [_ability(lookup, a) for a in opening["sequence"]],
                "games": opening["games"], "considered": opening["considered"]},
            "first_maxed": None if first_maxed is None else {
                "ability": _ability(lookup, first_maxed["ability_id"]),
                "games": first_maxed["games"], "considered": first_maxed["considered"]},
        }

    population, their_times = _population_paths(conn, scope, hero_id, lookup)
    out = {"hero_id": hero_id, **_decorate(summary), "split": None,
           "path": _own_paths(timed, lookup), "population": population,
           "timing": _timing_rows(ability_order.ability_timings(timed, floor=VERDICT_FLOOR),
                                  their_times, lookup)}
    if summary["split"] is not None:
        out["split"] = {"wins": _decorate(summary["split"]["wins"]),
                        "losses": _decorate(summary["split"]["losses"])}
    return out


def _ability(lookup: dict[int, dict], ability_id: int) -> dict:
    asset = lookup.get(ability_id, {})
    return {"ability_id": ability_id,
            "ability_name": asset.get("name") or str(ability_id),
            "ability_type": asset.get("ability_type"),
            "image_url": asset.get("image_url")}


def _decorated_paths(paths: list[dict], lookup: dict[int, dict]) -> list[dict]:
    return [{"abilities": [_ability(lookup, a) for a in path["abilities"]],
             "games": path["games"], "players": path["players"], "share": _round(path["share"]),
             "third": path["third"] and {
                 "ability": _ability(lookup, path["third"]["ability_id"]),
                 "games": path["third"]["games"],
                 "considered": path["third"]["considered"]}}
            for path in paths]


def _own_paths(games: list[ability_order.PathGame], lookup: dict[int, dict]) -> dict:
    """The player's own most common paths, or how many more games they need."""
    found = ability_order.path_summary(games)
    needed = games_to_floor(found["qualifying"])
    return {"games": found["games"], "qualifying": found["qualifying"],
            "too_short": found["too_short"], "order_unknown": found["order_unknown"],
            "floor": VERDICT_FLOOR, "games_needed": needed,
            "paths": [] if needed else _decorated_paths(found["paths"], lookup)}


def _population_paths(conn: sqlite3.Connection, scope: Scope, hero_id: int,
                      lookup: dict[int, dict]) -> tuple[dict, dict[int, dict]]:
    """The other players' paths on a hero, or the reason they are hidden, and their
    ability timings (empty when hidden). The scope is already resolved."""
    out = {"reason": None, "comparison_reason": None, "floor": BASELINE_FLOOR,
           "common_share": ability_order.COMMON_SHARE,
           "games": None, "qualifying": None, "too_short": None, "order_unknown": None,
           "players": None, "unidentified_games": None, "ranked_games": None,
           "unranked_games_left_out": None, "brackets": [],
           "all_time": scope.baseline_era_ids is None,
           "eras": _eras_with_ends(conn, scope.baseline_era_ids or ()),
           "has_common": None, "paths": []}
    # Not _no_population_reason: these matches are ingested here, Street Brawl included.
    if scope.baseline_badges is None:
        return {**out, "reason": "no_comparison",
                "comparison_reason": scope.resolved_comparison.reason}, {}
    if scope.baseline_era_ids == ():
        return {**out, "reason": "no_eras"}, {}

    found = cache.cached_ability_paths(conn, scope, hero_id)
    out.update({key: found[key] for key in (
        "games", "qualifying", "too_short", "order_unknown", "players", "unidentified_games",
        "ranked_games", "unranked_games_left_out")})
    if not ability_order.enough_players(found["players"]):
        return {**out, "reason": "too_few_players"}, {}
    return {**out, "brackets": _brackets_seen(conn, found), "has_common": found["has_common"],
            "paths": _decorated_paths(found["paths"], lookup)}, found["timings"]


def _brackets_seen(conn: sqlite3.Connection, found: dict) -> list[dict]:
    """The decade brackets the ranked games fall in, named for the dates they were played."""
    if not found["badges"]:
        return []
    names = _tier_names(conn, _seasons_between(
        queries.list_ranked_seasons(conn), found["ranked_from"], found["ranked_to"]))
    return [_bracket(names, *decade)
            for decade in sorted({snap_badge_range(b, b) for b in found["badges"]})]


def _timing_rows(mine: dict[int, dict], theirs: dict[int, dict],
                 lookup: dict[int, dict]) -> list[dict]:
    """One row per ability with either side's typical times, in the order the player maxes
    them (the population's order for a player with too few games). An ability with no
    time on either side is left out: a stray one from a transformed hero, say."""
    def times(side: dict[int, dict], ability_id: int) -> dict:
        return side.get(ability_id, {"unlocked": {"median_s": None, "games": 0},
                                     "maxed": {"median_s": None, "games": 0}})

    def known(side: dict[int, dict], ability_id: int) -> bool:
        return any(t["median_s"] is not None for t in times(side, ability_id).values())

    order_by = mine if any(known(mine, a) for a in mine) else theirs

    def when_maxed(ability_id: int) -> tuple:
        median_s = times(order_by, ability_id)["maxed"]["median_s"]
        return (median_s is None, median_s or 0, ability_id)

    return [{"ability": _ability(lookup, a), "you": times(mine, a),
             "population": times(theirs, a) if theirs else None}
            for a in sorted(mine.keys() | theirs.keys(), key=when_maxed)
            if known(mine, a) or known(theirs, a)]


# ── Performance (continuous metrics per hero and overall) ────────────────────

# mean_verdict is value-neutral ("strength" = above baseline). For a metric where
# lower is better (deaths) we flip the tier so a verdict always reads as good/bad,
# not above/below -- keeping green = "good" and letting one tested math function
# serve every metric (the math never learns which way a metric points).
_VERDICT_FLIP = {
    VERDICT_CLEAR_STRENGTH: VERDICT_CLEAR_WEAKNESS,
    VERDICT_CLEAR_WEAKNESS: VERDICT_CLEAR_STRENGTH,
    VERDICT_LEANING_STRENGTH: VERDICT_LEANING_WEAKNESS,
    VERDICT_LEANING_WEAKNESS: VERDICT_LEANING_STRENGTH,
    VERDICT_NOT_ENOUGH_DATA: VERDICT_NOT_ENOUGH_DATA,
}


def _finite(x: float | None) -> float | None:
    """A t-interval is (-inf, +inf) at n == 1; JSON can't carry infinities, so a
    non-finite bound becomes None and the frontend reads it as 'no interval yet'."""
    return None if x is None or math.isinf(x) else x


def _metric_fields(values: list[float], baseline_mean: float | None,
                   baseline_n: int, higher_is_better: bool,
                   empty_reason: str | None = None) -> dict:
    """Continuous-metric analogue of _stat_fields: personal mean + t-interval +
    a direction-aware verdict against a baseline mean. `values` is the per-match
    sample for one metric (NULLs already dropped). `games` is that sample size, so
    the UI's "need more games" wording lines up with the stats floor the verdict
    uses. With no baseline (None mean or empty population) the row is personal-only,
    marked not_enough_data, so the screen never compares against nothing. Every
    caller's baseline is a population sample, so a thin one (below the baseline
    floor) withholds the verdict and is reported as verdict_reason="thin_baseline".
    empty_reason is the verdict_reason when there is no baseline (_empty_reason).
    `priority` is the digest's sort key (stats.mean_priority), None when unknown.
    `games_needed` is how many games are missing before a verdict is possible."""
    n = len(values)
    raw_mean = ci_low = ci_high = None
    if n:
        raw_mean, low, high = mean_interval(values, 0.95)
        ci_low, ci_high = _finite(low), _finite(high)

    fields = {
        "games": n,
        "mean": _round(raw_mean, _METRIC_DP),
        "ci_low": _round(ci_low, _METRIC_DP),
        "ci_high": _round(ci_high, _METRIC_DP),
    }
    if baseline_mean is not None and baseline_n > 0:
        tier = (mean_verdict(values, baseline_mean, baseline_n=baseline_n)
                if n else VERDICT_NOT_ENOUGH_DATA)
        if not higher_is_better:
            tier = _VERDICT_FLIP[tier]
        fields.update({
            "baseline_mean": _round(baseline_mean, _METRIC_DP),
            "baseline_games": baseline_n,
            "delta": _round(raw_mean - baseline_mean, _METRIC_DP) if raw_mean is not None else None,
            "verdict": tier,
            "verdict_reason": _thin_reason(baseline_n),
            "priority": _round(mean_priority(values, baseline_mean)),
            "games_needed": _games_needed(n, baseline_n),
        })
    else:
        fields.update({"baseline_mean": None, "baseline_games": 0,
                       "delta": None, "verdict": VERDICT_NOT_ENOUGH_DATA,
                       "verdict_reason": empty_reason, "priority": None,
                       "games_needed": None})
    return fields


def _continuous_rows(conn: sqlite3.Connection, scope: Scope,
                     metric_defs: list[dict], personal: list[dict],
                     baseline_fn) -> list[dict]:
    """Shared assembly for the continuous-metric screens (Performance, Laning).

    Buckets the per-match `personal` rows per hero and overall, drops NULLs per
    metric so a sparse metric reads its own honest sample size, fetches the live
    population baseline via `baseline_fn(conn, scope, played)`, and hands each
    metric's value list to stats.mean_interval / mean_verdict through
    _metric_fields. Returns the canonical shape: the overall row first, then
    heroes A->Z, each with a `metrics` list in `metric_defs` order. The per-metric
    `games` is the non-null sample size; the row-level `games` is the match count
    for that scope. The only thing that differs between screens is which metrics
    and which baseline -- the bucketing and the stats wiring are identical, so
    they can never drift."""
    names = queries.hero_names(conn)
    images = queries.hero_images(conn)

    keys = [m["key"] for m in metric_defs]
    overall_vals: dict[str, list] = {k: [] for k in keys}
    per_hero_vals: dict[int, dict[str, list]] = {}
    overall_games = 0
    per_hero_games: dict[int, int] = {}
    for row in personal:
        hid = row["hero_id"]
        hv = per_hero_vals.setdefault(hid, {k: [] for k in keys})
        per_hero_games[hid] = per_hero_games.get(hid, 0) + 1
        overall_games += 1
        for k in keys:
            v = row[k]
            if v is not None:
                hv[k].append(v)
                overall_vals[k].append(v)

    played = sorted(per_hero_vals)
    baseline = baseline_fn(conn, scope, played)

    def _scope_row(scope_kind: str, hero_id: int | None, games: int,
                   vals: dict[str, list], base: dict | None) -> dict:
        metrics = []
        for mdef in metric_defs:
            k = mdef["key"]
            bmean = base.get(k) if base else None
            bn = base.get("n", 0) if base else 0
            field = _metric_fields(vals[k], bmean, bn, mdef["higher_is_better"],
                                   empty_reason=_empty_reason(scope))
            metrics.append({"key": k, "label": mdef["label"],
                            "higher_is_better": mdef["higher_is_better"], **field})
        return {
            "scope": scope_kind,
            "hero_id": hero_id,
            "hero_name": None if hero_id is None else names.get(hero_id, str(hero_id)),
            "hero_image_url": None if hero_id is None else images.get(hero_id),
            "games": games,
            "metrics": metrics,
        }

    rows = []
    if overall_games:
        rows.append(_scope_row("overall", None, overall_games,
                               overall_vals, baseline.get("overall")))
    for hid in sorted(played, key=lambda h: names.get(h, str(h)).lower()):
        rows.append(_scope_row("hero", hid, per_hero_games[hid],
                               per_hero_vals[hid], baseline.get(hid)))
    return rows


def performance(conn: sqlite3.Connection, scope: Scope) -> dict:
    """Continuous-metric performance per hero and overall, each compared to a live
    population baseline (queries.baseline_performance). The continuous twin of
    matchups(): personal means + t-intervals + verdicts from stats/, assembled
    here. Net worth is per-minute; the rest are per-game averages.

    Returns {"provisional": bool, "rows": [...]} -- one object per scope row in
    `rows` (the overall row first, then heroes A->Z), each carrying a `metrics`
    list in the canonical PERF_METRICS order. The per-metric `games` is the
    non-null sample size (so sparse metrics like healing read honestly), while the
    row-level `games` is the match count for that scope. `provisional` is true when
    any contributing match is still a discovery summary awaiting full metadata (see
    v_account_matches); the population baseline itself is always metadata-only."""
    scope = _resolved(conn, scope)
    if scope is None:
        return {"provisional": False, "rows": []}
    personal = queries.personal_performance(conn, scope)
    rows = _continuous_rows(conn, scope, queries.PERF_METRICS, personal,
                            cache.cached_baseline_performance)
    return {"provisional": _is_provisional(personal), "rows": rows}


# ── Laning (early-game continuous metrics at the lane-end mark) ───────────────

def laning(conn: sqlite3.Connection, scope: Scope) -> list[dict]:
    """Early-game (laning) report: net worth, last hits, and denies at the
    lane-end mark (~10 min, stats.laning.LANE_END_S) per hero and overall, each vs
    the live population at the same mark (queries.baseline_laning). Identical
    assembly to performance() -- same per-hero/overall bucketing, the same
    t-interval + verdict machinery, the same honest fallbacks (a metric with no
    population data shows personal-only, never a comparison against nothing) --
    differing only in the metric set (LANING_METRICS, raw values at a fixed time,
    not per-minute) and the baseline source. Because lane outcomes drive games,
    this surfaces whether you win or lose lane against the field."""
    scope = _resolved(conn, scope)
    if scope is None:
        return []
    personal = queries.personal_laning(conn, scope)
    return _continuous_rows(conn, scope, queries.LANING_METRICS, personal,
                            cache.cached_baseline_laning)


# ── Trends (performance over time) ───────────────────────────────────────────

TRENDS_MODES = ("rolling", "calendar")
TRENDS_GRANULARITIES = ("week", "month")


def _winrate_point(label: str, members: list[dict]) -> dict:
    """One win-rate point: rate + Wilson interval over a bucket's matches, with
    the honesty floor (a thin bucket reads not-enough-data)."""
    n = len(members)
    wins = sum(m["won"] for m in members)
    low, high = wilson_interval(wins, n)
    return {
        "label": label,
        "n": n,
        "value": _round(wins / n) if n else None,
        "ci_low": _round(low),
        "ci_high": _round(high),
        "enough_data": n >= VERDICT_FLOOR,
    }


def _metric_point(label: str, members: list[dict], key: str) -> dict:
    """One continuous-metric point: sample mean + t-interval over a bucket's
    non-null values, same honesty floor as win rate. NULLs are dropped, so a
    point's n is its own metric's sample size (sparse metrics read honestly)."""
    vals = [m[key] for m in members if m[key] is not None]
    n = len(vals)
    value = ci_low = ci_high = None
    if n:
        mean, low, high = mean_interval(vals, 0.95)
        value = _round(mean, _METRIC_DP)
        ci_low, ci_high = _round(_finite(low), _METRIC_DP), _round(_finite(high), _METRIC_DP)
    return {"label": label, "n": n, "value": value, "ci_low": ci_low,
            "ci_high": ci_high, "enough_data": n >= VERDICT_FLOOR}


def trends(conn: sqlite3.Connection, scope: Scope, *, mode: str = "rolling",
           granularity: str = "week",
           window_games: int = TRENDS_WINDOW_DEFAULT,
           hero_id: int | None = None) -> dict:
    """Performance over time for the scoped account: win rate plus every
    continuous metric (PERF_METRICS) as a chronological series, bucketed two ways
    the caller toggles -- a rolling window (moving average over the last
    `window_games` matches) or calendar buckets (per week / per month).

    The grouping is pure (stats.trends); this layer turns each bucket's matches
    into a point with the same Wilson / t-interval / VERDICT_FLOOR machinery the
    Performance screen uses, so thin windows read not-enough-data here exactly as
    they do there. Each metric carries one reference baseline drawn as the
    sparkline's line: win rate against the account's own overall rate over the
    series, continuous metrics against the live population mean at this scope
    (queries.baseline_performance, which excludes the account itself)."""
    if mode not in TRENDS_MODES:
        mode = "rolling"
    if granularity not in TRENDS_GRANULARITIES:
        granularity = "week"
    if window_games < 1:
        window_games = TRENDS_WINDOW_DEFAULT

    empty = {"mode": mode, "granularity": granularity,
             "window_games": window_games, "provisional": False, "metrics": []}
    scope = _resolved(conn, scope)
    if scope is None:
        return empty

    series = queries.performance_series(conn, scope, my_hero_id=hero_id)
    if not series:
        return empty

    if mode == "calendar":
        buckets = bucket_by_calendar(series, granularity)
    else:
        buckets = rolling_windows(series, window_games)

    played = sorted({r["hero_id"] for r in series})
    baseline = cache.cached_baseline_performance(conn, scope, played)
    base_overall = baseline.get("overall") or {}

    total_wins = sum(r["won"] for r in series)
    overall_rate = total_wins / len(series)

    # `tracked` is False for a stat this scope's mode never measures (tracker.modes).
    # Its values are already NULL in storage; the flag lets the UI say "not tracked
    # in this mode" instead of a bare dash that would read as "no data yet".
    metrics = [{
        "key": "win_rate", "label": "Win rate", "higher_is_better": True,
        "tracked": True,
        "baseline": _round(overall_rate),
        "baseline_games": len(series),   # my own games: a self-baseline
        "points": [_winrate_point(b["label"], b["items"]) for b in buckets],
    }]
    for mdef in queries.PERF_METRICS:
        k = mdef["key"]
        bmean = base_overall.get(k)
        metrics.append({
            "key": k, "label": mdef["label"],
            "higher_is_better": mdef["higher_is_better"],
            "tracked": reports(scope.game_mode, k),
            "baseline": _round(bmean, _METRIC_DP) if bmean is not None else None,
            "baseline_games": base_overall.get("n", 0) if bmean is not None else 0,
            "points": [_metric_point(b["label"], b["items"], k) for b in buckets],
        })

    return {"mode": mode, "granularity": granularity,
            "window_games": window_games,
            "provisional": _is_provisional(series), "metrics": metrics}


# ── Improvement digest ───────────────────────────────────────────────────────

def _played_hero_ids(conn: sqlite3.Connection, scope: Scope) -> list[int]:
    rows = conn.execute(
        "SELECT DISTINCT hero_id FROM match_players mp"
        " JOIN matches m ON m.match_id = mp.match_id"
        " WHERE mp.account_id = ? AND m.game_mode = ?",
        (scope.account_id, scope.game_mode),
    ).fetchall()
    return [r["hero_id"] for r in rows]


def _raw_delta(row: dict) -> float | None:
    if row["winrate"] is None or row["global_rate"] is None:
        return None
    return row["winrate"] - row["global_rate"]


# ── Win conditions ("what wins your games") ──────────────────────────────────
# Binary, EARLY-GAME conditions that split the scoped matches in two and ask
# whether the win rate is meaningfully higher when the condition holds. We pick
# lane-phase levers on purpose: full-game stats (final net worth, final KDA) are
# downstream of winning, so splitting on them mostly re-measures the outcome;
# lane-end numbers happen before the game is decided, so a gap there is a lever
# you can actually pull. Each condition reuses LANING_METRICS values
# (queries.personal_laning_outcomes) and, where it needs one, the live field
# baseline (queries.baseline_laning) for that match's hero.

CLEAN_LANE_MAX_DEATHS = 1   # "clean laning" threshold; tunable

# predict(row, hero_baseline) -> True (met) / False (not met) / None
# (unclassifiable -- e.g. no field baseline for this hero, so the match is
# dropped from this split rather than fabricated into one side).
def _won_lane(row: dict, base: dict | None) -> bool | None:
    if not base or base.get("net_worth") is None:
        return None
    return row["net_worth"] >= base["net_worth"]


def _clean_laning(row: dict, base: dict | None) -> bool | None:
    return row["lane_deaths"] <= CLEAN_LANE_MAX_DEATHS


def _last_hit_lead(row: dict, base: dict | None) -> bool | None:
    if not base or base.get("last_hits") is None:
        return None
    return row["last_hits"] > base["last_hits"]


# `metric` is the LANING_METRICS key the condition splits on: the digest summary
# cites a condition beside a lane-end habit about that same stat.
WIN_CONDITIONS = [
    {"key": "won_lane", "metric": "net_worth", "label": "Won the lane",
     "description": "Net worth at lane end at or above the field baseline",
     "predict": _won_lane},
    {"key": "clean_laning", "metric": "lane_deaths", "label": "Clean laning",
     "description": f"At most {CLEAN_LANE_MAX_DEATHS} lane death(s) before lane end",
     "predict": _clean_laning},
    {"key": "last_hit_lead", "metric": "last_hits", "label": "Last-hit lead",
     "description": "Last hits at lane end above the field baseline",
     "predict": _last_hit_lead},
]


def _condition_side(rows: list[dict]) -> dict:
    """Win rate + Wilson interval over one side (met or not-met) of a split."""
    n = len(rows)
    wins = sum(r["won"] for r in rows)
    low, high = wilson_interval(wins, n)
    return {"n": n, "wins": wins, "rate": _round(wins / n) if n else None,
            "ci_low": _round(low), "ci_high": _round(high)}


def win_conditions(conn: sqlite3.Connection, scope: Scope,
                   hero_id: int | None = None) -> list[dict]:
    """"What wins your games": for each WIN_CONDITION, split the scoped matches
    into met / not-met, compute each side's win rate + Wilson interval, and
    surface the condition only when both sides clear VERDICT_FLOOR and the
    intervals separate (stats.split_tier). The gap (rate_met - rate_notmet) is
    the signal; surfaced conditions sort by gap, biggest lever first.

    Honors hero_id by narrowing the rows to that hero's games, so a selected
    hero re-splits on just its matches against just its field baseline.

    Ignores the comparison group: the field is only a dividing line here, and
    moving it would change the win rates on both sides, which are personal numbers
    (presentation-spec "Comparison group")."""
    scope = dataclasses.replace(scope, compare_to=None, resolved_comparison=None)
    rows = queries.personal_laning_outcomes(conn, scope)
    if hero_id is not None:
        rows = [r for r in rows if r["hero_id"] == hero_id]
    if not rows:
        return []

    my_hero_ids = [hero_id] if hero_id is not None else sorted({r["hero_id"] for r in rows})
    baselines = cache.cached_baseline_laning(conn, scope, my_hero_ids)

    out = []
    for cond in WIN_CONDITIONS:
        met, notmet = [], []
        for r in rows:
            verdict_ = cond["predict"](r, baselines.get(r["hero_id"]))
            if verdict_ is True:
                met.append(r)
            elif verdict_ is False:
                notmet.append(r)
            # None -> unclassifiable for this condition, drop the row honestly
        tier = split_tier(sum(r["won"] for r in met), len(met),
                          sum(r["won"] for r in notmet), len(notmet))
        if tier is None:
            continue
        met_side, notmet_side = _condition_side(met), _condition_side(notmet)
        out.append({
            "key": cond["key"], "label": cond["label"],
            "description": cond["description"],
            "met": met_side, "not_met": notmet_side,
            "gap": _round(met_side["rate"] - notmet_side["rate"]),
            "tier": tier,
        })

    out.sort(key=lambda c: c["gap"], reverse=True)   # biggest lever first
    return out


# Which digest list a verdict belongs in. A verdict not named here (not enough
# data) is in none, and only a confirmed one can leave the watch list (scenario 5).
_DIGEST_LIST = {
    VERDICT_CLEAR_WEAKNESS: "confirmed_weaknesses",
    VERDICT_CLEAR_STRENGTH: "confirmed_strengths",
    VERDICT_LEANING_WEAKNESS: "watch_list",
    VERDICT_LEANING_STRENGTH: "watch_list",
}


def _priority_order(entry: dict) -> tuple:
    """Sort key: highest priority first, unknown (None) last."""
    p = entry["priority"]
    return (p is None, -(p or 0.0))


def _habit_group_order(group: dict) -> tuple:
    """Sort key: heroes with a confirmed weakness first, by their top one (the
    lists are already sorted); the rest A->Z."""
    weaknesses = group["confirmed_weaknesses"]
    top = _priority_order(weaknesses[0]) if weaknesses else ()
    return (not weaknesses, top, group["hero_name"].lower())


def _summary_hero_ids(conn: sqlite3.Connection, scope: Scope) -> set[int]:
    """Heroes with at least one scoped match still awaiting full metadata."""
    return {r["hero_id"] for r in queries.personal_performance(conn, scope)
            if _is_provisional([r])}


def _habits(conn: sqlite3.Connection, scope: Scope, hero_id: int | None) -> list[dict]:
    """The digest's third entry kind: per-hero metrics from Performance and Laning
    that earned a verdict there, one group per hero. Nothing is recomputed: each
    entry IS that screen's metric row, tagged with its hero and `report`. The
    pooled overall row is left out, since a habit is always about one hero.

    A group is provisional when it has a Performance entry and any of that hero's
    matches is a discovery summary; Laning only ever reads full metadata."""
    perf = performance(conn, scope)
    summary_heroes = _summary_hero_ids(conn, scope) if perf["provisional"] else set()

    groups: dict[int, dict] = {}
    for report, rows in (("performance", perf["rows"]), ("laning", laning(conn, scope))):
        for row in rows:
            hid = row["hero_id"]
            if hid is None or hero_id not in (None, hid):
                continue
            hero = {k: row[k] for k in ("hero_id", "hero_name", "hero_image_url")}
            for metric in row["metrics"]:
                target = _DIGEST_LIST.get(metric["verdict"])
                if target is None or metric["games"] < scope.min_games:
                    continue
                group = groups.setdefault(hid, {
                    **hero, "provisional": False,
                    "confirmed_weaknesses": [], "confirmed_strengths": [], "watch_list": []})
                group[target].append({**metric, "kind": "habit", "report": report, **hero})
                if report == "performance" and hid in summary_heroes:
                    group["provisional"] = True

    for group in groups.values():
        for name in ("confirmed_weaknesses", "confirmed_strengths", "watch_list"):
            group[name].sort(key=_priority_order)
    return sorted(groups.values(), key=_habit_group_order)


# ── Digest summary (what the digest leads with) ───────────────────────────────

_WORK_ON_LIMIT = 3
_STRENGTHS_LIMIT = 2

# Lane-end metrics whose full-game version has another key (denies and last hits
# share theirs). One stat on one hero takes one place in the summary.
_FULL_GAME_KEY = {"net_worth": "net_worth_per_min", "lane_deaths": "deaths"}


def _one_per_stat(habits: list[dict]) -> list[dict]:
    """Drop a habit that repeats an earlier one's stat on the same hero."""
    seen, kept = set(), []
    for h in habits:
        stat = (h["hero_id"], _FULL_GAME_KEY.get(h["key"], h["key"]))
        if stat not in seen:
            seen.add(stat)
            kept.append(h)
    return kept


def _take_turns(*ranked_lists: list[dict]) -> list[dict]:
    """The first of each list, then the second of each, and so on."""
    return [e for turn in itertools.zip_longest(*ranked_lists) for e in turn if e is not None]


def _summary_side(digest: dict, confirmed_list: str, confirmed: str, leaning: str,
                  limit: int) -> dict:
    """One side of the summary: confirmed entries first, then the watch-list entries
    leaning the same way. Within each tier the kinds take turns, each in its own
    order, because no single number ranks them fairly (docs/data-model.md, "Digest
    priority"). The counts cover every digest entry, not only the ones shown."""
    def of(list_name: str, verdict_: str) -> tuple[list[dict], list[dict]]:
        rates = [e for e in digest[list_name] if e["verdict"] == verdict_]
        habits = [{**e, "provisional": g["provisional"] and e["report"] == "performance"}
                  for g in digest["habits"] for e in g[list_name] if e["verdict"] == verdict_]
        return rates, sorted(habits, key=_priority_order)

    tiers = [of(confirmed_list, confirmed), of("watch_list", leaning)]
    # Across both tiers, so a leaning lane-end stat can't repeat a confirmed one.
    kept = _one_per_stat([h for _, habits in tiers for h in habits])
    entries = []
    for (rates, _), verdict_ in zip(tiers, (confirmed, leaning)):
        entries += _take_turns([h for h in kept if h["verdict"] == verdict_],
                               [e for e in rates if e["kind"] == "matchup"],
                               [e for e in rates if e["kind"] == "item"])
    n_confirmed, n_leaning = (len(rates) + len(habits) for rates, habits in tiers)
    return {"entries": entries[:limit], "confirmed": n_confirmed, "leaning": n_leaning}


def _association(entry: dict, conditions: list[dict]) -> dict | None:
    """The surfaced win condition about this lane-end habit's stat, when holding it
    goes with winning more of the player's games. An association, never an effect."""
    if entry["kind"] != "habit" or entry["report"] != "laning":
        return None
    keys = {c["key"] for c in WIN_CONDITIONS if c["metric"] == entry["key"]}
    return next((c for c in conditions if c["key"] in keys and c["gap"] > 0), None)


def _summary(digest: dict, hero_names: dict[int, str]) -> dict:
    """The digest's opening: a few things to work on and a few strengths, picked from
    its own lists so that no screen has to choose."""
    summary = {
        "work_on": _summary_side(digest, "confirmed_weaknesses", VERDICT_CLEAR_WEAKNESS,
                                 VERDICT_LEANING_WEAKNESS, _WORK_ON_LIMIT),
        "strengths": _summary_side(digest, "confirmed_strengths", VERDICT_CLEAR_STRENGTH,
                                   VERDICT_LEANING_STRENGTH, _STRENGTHS_LIMIT),
    }
    for side in summary.values():
        side["entries"] = [
            {**e, "association": _association(e, digest["win_conditions"]),
             **({"hero_name": hero_names.get(e["hero_id"], str(e["hero_id"]))}
                if e["kind"] == "item" else {})}
            for e in side["entries"]]
    return summary


def improvement(conn: sqlite3.Connection, scope: Scope,
                hero_id: int | None = None) -> dict:
    """A short ranked digest across matchups and items: confirmed weaknesses,
    confirmed strengths, and a watch list of large-but-unconfirmed deltas.
    An unconfirmed delta never appears outside the watch list (scenario 5).

    `habits` holds the third kind, per-hero metrics, in its own groups with the
    same three lists each (_habits). improvement_with_summary adds the short opening
    picked from all of these.

    When hero_id is given, the whole digest is scoped to that one hero: only its
    matchups, item rows and habits feed the digest. When it is None, the input is the
    across-all-heroes set (matchups aggregated over every played hero, item rows
    from each played hero)."""
    empty = {"confirmed_weaknesses": [], "confirmed_strengths": [],
             "watch_list": [], "win_conditions": [], "habits": []}
    resolved = _resolved(conn, scope)
    if resolved is None:
        return empty

    entries = [dict(r, kind="matchup", subject=r["enemy_hero_name"])
               for r in matchups(conn, resolved, hero_id=hero_id)]
    item_hero_ids = [hero_id] if hero_id is not None else _played_hero_ids(conn, resolved)
    for hid in item_hero_ids:
        entries += [dict(r, kind="item", subject=r["item_name"], hero_id=hid)
                    for r in items(conn, resolved, hid)]

    # matchups()/items() now return thin rows for the tables; the digest keeps
    # min_games as its own gate so "lower Min games to see softer signals" holds.
    entries = [e for e in entries if e["games"] >= resolved.min_games]

    weaknesses, strengths, watch = [], [], []
    for e in entries:
        v = e["verdict"]
        if v == VERDICT_CLEAR_WEAKNESS:
            weaknesses.append(e)
        elif v == VERDICT_CLEAR_STRENGTH:
            strengths.append(e)
        elif v in (VERDICT_LEANING_WEAKNESS, VERDICT_LEANING_STRENGTH):
            watch.append(e)        # a softer signal: real but not yet confirmed

    weaknesses.sort(key=lambda e: e["delta"])               # most negative first
    strengths.sort(key=lambda e: -e["delta"])               # most positive first
    watch.sort(key=lambda e: -abs(_raw_delta(e) or 0.0))    # biggest raw gap first
    return {"confirmed_weaknesses": weaknesses,
            "confirmed_strengths": strengths,
            "watch_list": watch,
            "win_conditions": win_conditions(conn, resolved, hero_id),
            "habits": _habits(conn, resolved, hero_id)}


# ── Across all your heroes (for a player with few games on every one) ─────────

# The overall row's metrics the block leads with, in display order. The rest stay on
# Performance.
_ACROSS_HEROES_METRICS = ("deaths", "net_worth_per_min")


def _early_deaths(conn: sqlite3.Connection, scope: Scope, hero_ids: list[int]) -> dict | None:
    """The share of the player's games with a death before the lane-end mark, against
    the field on the same heroes. A rate, so _stat_fields does the math; dying early is
    bad, so the tier is flipped as it is for deaths. None when no game can be judged
    (none analyzed yet), because an unknown share is not a share of zero."""
    mine = queries.personal_early_deaths(conn, scope)
    if mine["games"] == 0:
        return None
    field = cache.cached_baseline_early_deaths(conn, scope, hero_ids)
    stat = _stat_fields(mine["games_with"], mine["games"], field["games_with"],
                        field["games"], population=True, empty_reason=_empty_reason(scope))
    return {
        **mine,
        "rate": stat["winrate"], "ci_low": stat["ci_low"], "ci_high": stat["ci_high"],
        "baseline_rate": stat["global_rate"], "baseline_games": stat["global_matches"],
        "verdict": _VERDICT_FLIP[stat["verdict"]],
        "verdict_reason": stat["verdict_reason"],
        "games_needed": _games_needed(mine["games"], field["games"]),
    }


def _across_heroes(conn: sqlite3.Connection, scope: Scope) -> dict | None:
    """What the digest leads with when no single hero has enough games to judge: a few
    numbers pooled over all of them. None once any hero reaches the verdict floor, or
    with no games at all. The pooled metrics ARE Performance's overall row."""
    resolved = _resolved(conn, scope)
    if resolved is None:
        return None
    perf = performance(conn, resolved)
    heroes = [r for r in perf["rows"] if r["scope"] == "hero"]
    if not heroes or any(games_to_floor(r["games"]) == 0 for r in heroes):
        return None
    overall = next(r for r in perf["rows"] if r["scope"] == "overall")
    metrics = {m["key"]: m for m in overall["metrics"]}
    return {
        "games": overall["games"],
        "heroes": len(heroes),
        "provisional": perf["provisional"],
        "metrics": [metrics[key] for key in _ACROSS_HEROES_METRICS],
        "early_deaths": _early_deaths(conn, resolved, sorted(r["hero_id"] for r in heroes)),
    }


def improvement_with_summary(conn: sqlite3.Connection, scope: Scope,
                             hero_id: int | None = None) -> dict:
    """The /api/improvement response: the complete digest, plus what the screens open
    with: the short summary and, for a player with few games on every hero, the
    pooled block (which hero_id does not narrow)."""
    digest = improvement(conn, scope, hero_id=hero_id)
    return {**digest, "summary": _summary(digest, queries.hero_names(conn)),
            "across_heroes": _across_heroes(conn, scope)}


# ── Tilt (session-index and loss-streak performance) ─────────────────────────

def _index_label(bucket: dict) -> str:
    return f"{bucket['index']}+" if bucket["capped"] else str(bucket["index"])


def _streak_label(bucket: dict) -> str:
    n = bucket["streak"]
    noun = "loss" if (n == 1 and not bucket["capped"]) else "losses"
    return f"{n}+ {noun}" if bucket["capped"] else f"{n} {noun}"


def tilt(conn: sqlite3.Connection, scope: Scope) -> dict:
    """Performance by game-number-within-session and by preceding-loss-streak.

    Sessions are inferred from match-time gaps (stats.sessions); each bucket is
    compared to the account's OWN overall in-scope win rate -- "you vs your usual
    self" -- so a verdict means a real departure from your baseline, not from the
    global population. Thin buckets fall under the verdict floor and read as
    not_enough_data, exactly like every other screen."""
    empty = {
        "by_session_index": [], "by_loss_streak": [],
        "overall": {"games": 0, "wins": 0, "winrate": None},
        "sessions": 0, "session_gap_hours": SESSION_GAP_S / 3600,
        "provisional": False,
    }
    scope = _resolved(conn, scope)
    if scope is None:
        return empty

    # full_only=False: tilt needs only win/loss and match time, both of which a
    # provisional summary carries, so a fresh import gets a session view at once.
    results = queries.account_results(conn, scope, full_only=False)
    sessions = group_sessions(results)
    overall_games = len(results)
    overall_wins = sum(r["won"] for r in results)

    def _row(bucket: dict, label: str) -> dict:
        row = {**bucket, "label": label}
        row.update(_stat_fields(bucket["wins"], bucket["games"],
                                overall_wins, overall_games))
        return row

    return {
        "by_session_index": [_row(b, _index_label(b))
                             for b in by_session_index(sessions)],
        "by_loss_streak": [_row(b, _streak_label(b))
                           for b in by_loss_streak(sessions)],
        "overall": {
            "games": overall_games, "wins": overall_wins,
            "winrate": _round(overall_wins / overall_games) if overall_games else None,
        },
        "sessions": len(sessions),
        "session_gap_hours": SESSION_GAP_S / 3600,
        "provisional": _is_provisional(results),
    }


# ── Recurring players (teammates you win with, opponents you beat) ───────────

def recurring_players(conn: sqlite3.Connection, scope: Scope,
                      hero_id: int | None = None,
                      *, user_id: int | None = DEFAULT_USER_ID) -> dict:
    """Other real players who keep sharing the account's matches, split into
    recurring teammates (your win rate WITH them) and opponents (your win rate
    AGAINST them). Like tilt, each is judged against the account's OWN win rate
    over the same match set -- overall, or on `hero_id` when the hero filter is
    set -- so a verdict means you do better/worse with (or against) that player
    than your usual self. Co-players below stats.recurring.MIN_CO_OCCURRENCE
    shared games are dropped; thin survivors fall under the verdict floor and
    read not_enough_data. display_name is resolved for the VIEWER (user_id): their
    own manual label > Steam persona > bare account id, so one viewer's private
    labels never surface to another (user_id=None -> personas/ids only)."""
    empty = {
        "teammates": [], "opponents": [],
        "overall": {"games": 0, "wins": 0, "winrate": None},
        "min_co_occurrence": MIN_CO_OCCURRENCE, "hero_id": hero_id,
    }
    scope = _resolved(conn, scope)
    if scope is None:
        return empty

    # Self-baseline stays scope-wide even under in_lane: in_lane changes only which
    # co-players count inside each match, not which matches I played, so this is
    # judged against my overall win rate over the same set. Don't lane-filter it.
    results = queries.account_results(conn, scope, my_hero_id=hero_id)
    overall_games = len(results)
    overall_wins = sum(r["won"] for r in results)

    split = split_recurring(queries.recurring_co_players(conn, scope, my_hero_id=hero_id))
    names = queries.resolve_names(
        conn, [c["account_id"] for c in split["teammates"] + split["opponents"]],
        user_id)

    def _row(co: dict) -> dict:
        row = {
            "account_id": co["account_id"],
            "display_name": names.get(co["account_id"]),
            "games": co["games"],
            "wins": co["wins"],
        }
        row.update(_stat_fields(co["wins"], co["games"], overall_wins, overall_games))
        return row

    return {
        "teammates": [_row(c) for c in split["teammates"]],
        "opponents": [_row(c) for c in split["opponents"]],
        "overall": {
            "games": overall_games, "wins": overall_wins,
            "winrate": _round(overall_wins / overall_games) if overall_games else None,
        },
        "min_co_occurrence": MIN_CO_OCCURRENCE,
        "hero_id": hero_id,
    }


# ── Heroes the account plays (the "my hero" picker) ──────────────────────────

def played_heroes(conn: sqlite3.Connection, scope: Scope) -> list[dict]:
    """Heroes the scoped account has played, each with name + icon URL, sorted
    by name. Powers the matchups hero-perspective selector."""
    resolved = _resolved(conn, scope)
    if resolved is None:
        return []
    names = queries.hero_names(conn)
    images = queries.hero_images(conn)
    heroes = [
        {"hero_id": hid, "name": names.get(hid, str(hid)), "image_url": images.get(hid)}
        for hid in _played_hero_ids(conn, resolved)
    ]
    heroes.sort(key=lambda h: h["name"])
    return heroes


def hero_records(conn: sqlite3.Connection, scope: Scope) -> dict:
    """Per-hero win/loss record for the scoped account: {provisional, heroes:[...]}.
    Each hero row carries games, wins, a Wilson interval, and a verdict against the
    account's OWN overall in-scope win rate (the tilt/recurring self-baseline, via
    _stat_fields), plus a per-hero `provisional` flag set when any of that hero's
    contributing matches is still a discovery summary. The top-level `provisional`
    is the OR across all heroes.

    Reads v_account_matches (queries.hero_record_rows), so a freshly imported
    account gets a hero list from its provisional summaries and upgrades in place.
    Heroes sort by name, like played_heroes; the name/icon fall back to str(id) so
    a brand-new hero with no asset row yet still lists honestly."""
    empty = {"provisional": False, "heroes": []}
    resolved = _resolved(conn, scope)
    if resolved is None:
        return empty

    rows = queries.hero_record_rows(conn, resolved)
    if not rows:
        return empty

    names = queries.hero_names(conn)
    images = queries.hero_images(conn)
    overall_games = sum(r["games"] for r in rows)
    overall_wins = sum((r["wins"] or 0) for r in rows)

    heroes = []
    for r in rows:
        hid = r["hero_id"]
        wins = r["wins"] or 0
        row = {
            "hero_id": hid,
            "hero_name": names.get(hid, str(hid)),
            "hero_image_url": images.get(hid),
            "games": r["games"],
            "wins": wins,
            "provisional": bool(r["provisional"]),
        }
        row.update(_stat_fields(wins, r["games"], overall_wins, overall_games))
        row["games_needed"] = games_to_floor(r["games"])
        heroes.append(row)

    heroes.sort(key=lambda h: h["hero_name"].lower())
    return {"provisional": any(h["provisional"] for h in heroes), "heroes": heroes}


# ── Onboarding progress (polled while a fresh import ingests) ─────────────────

def account_progress(conn: sqlite3.Connection, account_id: int, *, now=utcnow) -> dict:
    """Ingestion progress for one account, for the onboarding UI's poll: how many
    matches we already know from discovery summaries (`known`), how many have full
    metadata analyzed (`analyzed`), and the remaining queue depth by tier
    (`prioritized_pending`, `backfill_pending`, `deferred`, `unavailable`). All cheap indexed
    counts (queries.account_progress_counts). As the drain loop works, `analyzed`
    climbs toward `known` and the pending tiers fall."""
    # Polled while a fresh import ingests, but also whenever an idle account is
    # reopened -- so nudge the daemon to re-check a stale account (mailbox write).
    _maybe_request_discovery(conn, account_id, now=now)
    return {"account_id": account_id, **queries.account_progress_counts(conn, account_id)}


# ── Data coverage (the permanent line under the printed scope) ───────────────

# A known-but-unanalyzed match's fetch_queue status -> the state the UI names in
# plain words. 'failed' is a retry in progress (a transient error or a not-yet-
# given-up 404), so it reads as queued. Any status not listed (no queue row at
# all, or a 'fetched' row whose metadata never produced this account's player
# row) is 'not_queued': nothing is going to analyze it for this account.
_QUEUE_STATE = {
    "pending": "queued",
    "backfill": "queued",
    "failed": "queued",
    "deferred": "waiting_upstream",
    "unavailable": "unavailable",
}
UNANALYZED_STATES = ("queued", "waiting_upstream", "unavailable", "not_queued")


def _analysis_state(source: str, queue_status: str | None) -> str:
    """One match's analysis state for this account: 'analyzed' once full
    metadata holds its player row, else its queue state. The ONE mapping both
    the coverage counts and Overview's recent-match rows use."""
    if source == "full":
        return "analyzed"
    return _QUEUE_STATE.get(queue_status, "not_queued")


def account_coverage(conn: sqlite3.Connection, account_id: int) -> dict:
    """How complete one account's data is, for the coverage line on every tab
    and on the public /player route.

    Side-effect-free on purpose (unlike account_progress): it never files a
    discovery request, so an anonymous /player visitor's read stays a read.
    Account-wide, all modes and eras -- not narrowed by the scope it sits next
    to. `known` = analyzed + every summary still waiting for metadata, so the
    four unanalyzed states always sum to known - analyzed."""
    counts = queries.account_coverage_counts(conn, account_id)
    states = dict.fromkeys(UNANALYZED_STATES, 0)
    for status, n in counts["unanalyzed_by_status"].items():
        states[_analysis_state("summary", status)] += n
    analyzed = counts["analyzed"]
    known = analyzed + sum(states.values())
    sync = queries.sync_info(conn, account_id)
    return {
        "account_id": account_id,
        "tracked": counts["tracked"],
        "known": known,
        "analyzed": analyzed,
        **states,
        "complete": known > 0 and analyzed == known,
        # Slice 0.3 (additive): the last-synced line. None = never synced or
        # untracked -- the UI must never render it as a time.
        "last_synced_at": sync["last_synced_at"],
        "discovery_requested": sync["requested"],
    }


# ── Rank tiers, rank systems and ranked seasons ──────────────────────────────

_RANK_ART_BASE = "https://assets-bucket.deadlock-api.com/assets-api-res/images/ranks"
# Each rank system has its own badge art on the CDN, and both paths still
# resolve (api-findings "Ranked seasons and rank systems", spike 15).
_RANK_ART_PATHS = {
    "legacy": "rank{tier}/badge_lg.png",
    "seasonal": "rank{tier:02d}_lg.png",
}


def _rank_badge_url(tier: int, rank_system: str) -> str:
    """Derive the tier badge-art URL from the assets CDN layout. The URL is a
    pure function of (system, tier), so we derive it rather than storing it."""
    return f"{_RANK_ART_BASE}/{_RANK_ART_PATHS[rank_system].format(tier=tier)}"


def resolve_badge(badge: int | None, rank_system: str, rank_tiers: list[dict]) -> dict | None:
    """Map a numeric badge (tier*10 + subtier, 0..116; api-findings spike 12) to a
    display rank IN ONE RANK SYSTEM: the tier name + accent color from that
    system's ranks rows, the subtier, and that system's badge art. The same badge
    names different ranks per system (55 = Ritualist 5 legacy, Mystic 5 seasonal),
    so the caller must say which. None for a missing badge, so "current rank" is
    simply absent rather than faked. rank_tiers is queries.list_ranks(conn)."""
    if badge is None:
        return None
    tier = badge // 10
    row = next((r for r in rank_tiers
                if r["rank_system"] == rank_system and r["tier"] == tier), None)
    return {
        "badge": badge,
        "tier": tier,
        "subtier": badge % 10,
        "name": row["name"] if row else None,
        "color": row["color"] if row else None,
        "badge_url": _rank_badge_url(tier, rank_system),
        "rank_system": rank_system,
    }


def _instant(iso: str) -> datetime:
    parsed = datetime.fromisoformat(iso)
    return parsed if parsed.tzinfo else parsed.replace(tzinfo=timezone.utc)


def season_for(seasons: list[dict], when: str) -> dict | None:
    """The ranked season an ISO timestamp falls in, or None before the first one.

    The ONLY code that interprets season dates; everything else asks this.
    seasons is queries.list_ranked_seasons(conn), oldest first; each covers
    [started_at, next started_at). Compares parsed instants, not strings: "...Z"
    and "...+00:00" spell the same instant but sort differently as text, which
    would misfile a timestamp at the exact boundary second."""
    at = _instant(when)
    found = None
    for season in seasons:
        if _instant(season["started_at"]) > at:
            break
        found = season
    return found


def _seasons_between(seasons: list[dict], first: str | None, last: str) -> list[dict]:
    """The seasons from the one `first` falls in to the one `last` falls in, oldest first.
    `first` None, or before every season, means from the start."""
    start, end = first and season_for(seasons, first), season_for(seasons, last)
    if end is None:
        return []
    return seasons[seasons.index(start) if start else 0:seasons.index(end) + 1]


def _seasons_of_eras(conn: sqlite3.Connection, era_ids: tuple[int, ...] | None) -> list[dict]:
    """The seasons that whole eras overlap, oldest first; None -> all time."""
    seasons, now = queries.list_ranked_seasons(conn), utcnow().isoformat()
    if era_ids is None:
        return _seasons_between(seasons, None, now)
    covered = []
    for era in _eras_with_ends(conn, era_ids):
        # An era ends the instant the next begins, so that instant is not part of it.
        last = (now if era["ended_at"] is None else
                (_instant(era["ended_at"]) - timedelta(microseconds=1)).isoformat())
        covered += _seasons_between(seasons, era["started_at"], last)
    return covered


def _tier_names(conn: sqlite3.Connection, covered: list[dict]) -> dict[int, dict]:
    """tier -> {name, earlier_name, renamed_at} for games played over the covered seasons
    (oldest first). The newest ladder gives the name; earlier_name is what an older one
    called that tier until renamed_at. With no season covered, the current ladder names it."""
    seasons = queries.list_ranked_seasons(conn)
    covered = covered or _seasons_between(seasons, utcnow().isoformat(), utcnow().isoformat())
    if not covered:
        return {}
    oldest, newest = covered[0]["rank_system"], covered[-1]["rank_system"]
    renamed_at = next(s["started_at"] for s in seasons if s["rank_system"] == newest)
    ladders: dict[str, dict[int, str]] = {}
    for r in queries.list_ranks(conn):
        ladders.setdefault(r["rank_system"], {})[r["tier"]] = r["name"]
    earlier = ladders.get(oldest, {})
    return {tier: {"name": name, "earlier_name": earlier[tier], "renamed_at": renamed_at}
            if earlier.get(tier, name) != name else {**_NO_RANK_NAME, "name": name}
            for tier, name in ladders.get(newest, {}).items()}


def rank_timeline(conn: sqlite3.Connection, account_id: int, *, now=utcnow) -> dict:
    """The rank-over-time block shared by overview() and player_profile().

    - mmr_series: every rank point resolved in its OWN season's rank system (plus
      its season slug). Points before the first season are left out: they predate
      ranked play and no rank system can name them.
    - seasons: the seasons that have started, newest first. is_current marks the
      one `now` falls in. peak is the season's highest point (the first time it was
      reached), or None when the season has no games -- and always None for the
      legacy period, which isn't a selectable season.
    - current_rank: the latest point (with its season), or None."""
    seasons = queries.list_ranked_seasons(conn)
    tiers = queries.list_ranks(conn)
    series = []
    for point in queries.mmr_series(conn, account_id):
        season = season_for(seasons, point["start_time"])
        if season is None:
            continue
        series.append({**point,
                       **resolve_badge(point["badge"], season["rank_system"], tiers),
                       "season": season["slug"]})

    current = season_for(seasons, now().isoformat())
    started = seasons[:seasons.index(current) + 1] if current else []
    return {
        "mmr_series": series,
        "seasons": [_season_entry(s, series, is_current=s is current)
                    for s in reversed(started)],
        "current_rank": series[-1] if series else None,
    }


def _season_entry(season: dict, series: list[dict], *, is_current: bool) -> dict:
    peak = None
    if season["rank_system"] == "seasonal":
        # badge > 0 keeps a calibration game (no rank yet) from ever being a
        # peak. Ingestion already skips them; this is belt and braces.
        in_season = [p for p in series if p["season"] == season["slug"] and p["badge"] > 0]
        # max() returns the FIRST maximal point; the series is oldest first.
        peak = max(in_season, key=lambda p: p["badge"]) if in_season else None
    return {**season, "is_current": is_current, "peak": peak}


def ranks(conn: sqlite3.Connection, scope: Scope) -> list[dict]:
    """Rank tiers (name + color from the DB) plus a derived badge-art URL. One
    entry per tier: the analytics badge filter only partitions cleanly at decade
    (tier) granularity, so the rank selector is tier-granular (api-findings
    finding 6). Named for the eras the scope's baselines cover. Colors are the same
    in both ladders. The art is still the legacy path the selector always used (a
    Follow-up)."""
    scope = _with_window(conn, _drop_account_settings(scope)[0])
    names = _tier_names(conn, _seasons_of_eras(conn, scope.baseline_era_ids))
    colors = {r["tier"]: r["color"] for r in queries.list_ranks(conn)}
    return [{"tier": tier, **named, "color": colors[tier],
             "badge_url": _rank_badge_url(tier, "legacy")}
            for tier, named in sorted(names.items())]


# ── Tracked accounts (the account switcher) ──────────────────────────────────

def accounts(conn: sqlite3.Connection, user_id: int = DEFAULT_USER_ID) -> list[dict]:
    """The user's accounts for their account switcher. display_name is resolved
    (manual label > Steam persona > bare account id) so the switcher reads the same
    names as the rest of the app; is_self is coerced to a bool so the JSON reads
    cleanly (mirrors overview's bool(won))."""
    rows = queries.list_tracked_accounts(conn, user_id)
    names = queries.resolve_names(conn, [a["account_id"] for a in rows], user_id)
    return [{"account_id": a["account_id"], "display_name": names[a["account_id"]],
             "is_self": bool(a["is_self"])}
            for a in rows]


def me(conn: sqlite3.Connection, user_id: int) -> dict:
    """The viewer's identity block for /api/auth/me: their user id, self account,
    and that account's resolved display name (None when they have no self account)."""
    self_id = queries.resolve_self_account_id(conn, user_id)
    name = (queries.resolve_names(conn, [self_id], user_id)[self_id]
            if self_id is not None else None)
    # profile_private: None when the user has no verified Steam account (nothing
    # they could hide), so the frontend shows the privacy control only when it works.
    return {"user_id": user_id, "account_id": self_id, "display_name": name,
            "profile_private": queries.profile_private_for_user(conn, user_id)}


class NotVerifiedOwnerError(Exception):
    """Someone other than the account's verified Steam owner tried to change its
    privacy (a linked-but-not-owned account, or the auth-off local user). API: 403."""


def set_profile_privacy(conn: sqlite3.Connection, account_id: int, private: bool,
                        *, user_id: int) -> dict:
    """Make account_id's profile private or public again. Only its verified
    owner -- the user whose Steam login is that account -- may; a user_accounts
    link is not proof of ownership. Raises NotVerifiedOwnerError otherwise."""
    if not queries.set_profile_private(conn, user_id, account_id, private):
        raise NotVerifiedOwnerError(
            "Only the Steam account's owner can change its privacy.")
    return {"account_id": account_id, "private": private}


def player_profile(conn: sqlite3.Connection, account_id: int, *, now=utcnow) -> dict:
    """Public profile header for /api/players/{id}/profile and the link-preview
    og tags: a label-free display name, the current rank, and whether we hold any
    data for the account.

    Deliberately viewer-agnostic and side-effect-free: names resolve with
    user_id=None (Steam persona > bare id, never anyone's private label), and it
    reads only counts/series -- it never calls overview()/account_progress(),
    which write a discovery request to the mailbox. That keeps this endpoint safe
    to serve to anonymous visitors and to crawlers hitting /player/{id}.

    has_data is true when the account appears anywhere in our data (as a tracked
    self account OR merely as a co-player), so a shared link to any real account
    renders a profile; an unknown id gets has_data=False and the caller shows a
    friendly "not tracked here" page instead of empty screens."""
    display_name = queries.resolve_names(conn, [account_id], user_id=None)[account_id]
    timeline = rank_timeline(conn, account_id, now=now)
    counts = queries.account_progress_counts(conn, account_id)
    has_data = counts["known"] > 0 or counts["analyzed"] > 0
    return {
        "account_id": account_id,
        "display_name": display_name,
        "current_rank": timeline["current_rank"],
        # The header labels current_rank with its season when it isn't the
        # current one; the series itself stays on the Overview payload.
        "seasons": timeline["seasons"],
        "has_data": has_data,
    }


def add_account(conn: sqlite3.Connection, identifier: int | str,
                display_name: str | None = None,
                *, user_id: int = DEFAULT_USER_ID) -> dict:
    """Import a tracked account for a user and return its stored row (the importer
    endpoint).

    Reuses the CLI's ingest.accounts.add_account, which idempotently inserts the
    tracked_accounts + sync_state rows and links the account to user_id. That insert
    IS the enqueue: the worker's discovery loop reads every tracked account each
    cycle, so nothing is fetched here -- the request returns at once and the worker
    does the ingestion later.

    is_self stays False on purpose: importing/claiming an account is not the same as
    flagging it as the user's self account. Re-adding an existing account returns its
    stored row unchanged (INSERT OR IGNORE), so the response is always the truth on
    disk.

    Raises ValueError (from to_account_id) on an unparseable identifier (400) and
    AccountLimitError once the user is at MAX_ACCOUNTS_PER_USER (409). Re-adding an
    account the user already has is idempotent and never counts against the cap.
    """
    # Normalize first so the "already linked?" check compares the stored id, not the
    # raw identifier (which may be a SteamID64 or profile URL).
    normalized = ingest_accounts.to_account_id(identifier)
    already_linked = conn.execute(
        "SELECT 1 FROM user_accounts WHERE user_id = ? AND account_id = ?",
        (user_id, normalized),
    ).fetchone() is not None
    if not already_linked:
        linked = conn.execute(
            "SELECT COUNT(*) FROM user_accounts WHERE user_id = ?", (user_id,)
        ).fetchone()[0]
        if linked >= MAX_ACCOUNTS_PER_USER:
            raise AccountLimitError(
                f"Account limit reached ({MAX_ACCOUNTS_PER_USER} accounts per user)."
            )
    account_id = ingest_accounts.add_account(conn, identifier,
                                             display_name=display_name, user_id=user_id)
    # account_labels is the single source of manual names, so an add-with-name also
    # writes a label -- otherwise the resolver (which no longer reads
    # tracked_accounts.display_name) wouldn't surface the name the importer just set.
    if display_name and display_name.strip():
        set_account_name(conn, account_id, display_name.strip(), user_id=user_id)
    stored = queries.get_tracked_account(conn, account_id, user_id)
    return {**stored, "is_self": bool(stored["is_self"])}


def set_account_name(conn: sqlite3.Connection, account_id: int, display_name: str,
                     *, user_id: int = DEFAULT_USER_ID, now=utcnow) -> dict:
    """Upsert a manual label for an account (the namer). Works for ANY account_id,
    tracked or not -- co-players and opponents are mostly untracked, and naming
    them is the whole point. user_id scopes the label to one user (the local/dev
    user today). Returns {account_id, display_name} where display_name is the
    now-effective resolved name."""
    conn.execute(
        "INSERT INTO account_labels(user_id, account_id, display_name, updated_at)"
        " VALUES (?, ?, ?, ?)"
        " ON CONFLICT(user_id, account_id) DO UPDATE SET"
        "   display_name = excluded.display_name, updated_at = excluded.updated_at",
        (user_id, account_id, display_name, now().isoformat()),
    )
    conn.commit()
    return {"account_id": account_id,
            "display_name": queries.resolve_names(conn, [account_id], user_id)[account_id]}


def clear_account_name(conn: sqlite3.Connection, account_id: int,
                       *, user_id: int = DEFAULT_USER_ID) -> dict:
    """Clear an account's manual label, reverting it to its Steam persona then its
    bare id. Idempotent: clearing a label that isn't there is a no-op, not a 404.
    Returns {account_id, display_name} with the reverted resolved name so the UI
    can show what it fell back to."""
    conn.execute(
        "DELETE FROM account_labels WHERE user_id = ? AND account_id = ?",
        (user_id, account_id),
    )
    conn.commit()
    return {"account_id": account_id,
            "display_name": queries.resolve_names(conn, [account_id], user_id)[account_id]}


# ── Overview / sync / eras ───────────────────────────────────────────────────

def sync_status(conn: sqlite3.Connection) -> dict:
    counts = queries.queue_counts(conn)
    # backfill (the older remainder of a first import) is its own bucket,
    # visible but excluded from queue_depth like deferred: both are
    # deprioritized background work, not a fresh backlog a user waits on.
    depth = counts.get("pending", 0) + counts.get("failed", 0)
    status = {
        "queue": counts,
        "queue_depth": depth,
        "fetched": counts.get("fetched", 0),
        "backfill": counts.get("backfill", 0),
        "unavailable": counts.get("unavailable", 0),
        "last_discovery_at": queries.last_discovery_at(conn),
        "last_maintenance_at": queries.last_maintenance_at(conn),
        "pending_era_candidates": queries.pending_candidate_count(conn),
    }
    if not counts:
        status["message"] = "Nothing queued yet. Add an account and run the worker."
    return status


# How stale an account's last discovery may be before a web hit asks the daemon
# to refresh it. Matches the daemon's active cadence: an account checked within
# the last 30 min is already current, so no request is worth filing.
STALE_DISCOVERY_S = 30 * 60


def _maybe_request_discovery(conn: sqlite3.Connection, account_id: int,
                             *, now=utcnow) -> None:
    """When an idle account's owner opens its Overview/progress, ask the daemon to
    re-check it so returning after days away doesn't show stale data. This is a
    MAILBOX write, not an API call: the web process must never hit the external
    API (rate limiting lives only in the daemon), so it inserts a discovery_requests
    row (INSERT OR IGNORE, keyed by account_id) and the daemon's next discover_due
    pass treats the account as due, then deletes the row.

    Only fires when the account has actually been synced (last_synced_at NOT NULL)
    and that sync is older than STALE_DISCOVERY_S -- a never-synced account belongs
    to the daemon's immediate first-import path, and a freshly-checked one is
    already current, so neither needs a request.

    Best-effort: if another connection holds the write lock past busy_timeout, the
    request is skipped rather than failing the read-only page that triggered it.
    The next page view files it."""
    row = conn.execute(
        "SELECT last_synced_at FROM sync_state WHERE account_id = ?", (account_id,)
    ).fetchone()
    if row is None or row["last_synced_at"] is None:
        return
    # ISO UTC timestamps compare lexicographically (same trick as maintenance_due).
    cutoff = (now() - timedelta(seconds=STALE_DISCOVERY_S)).isoformat()
    if row["last_synced_at"] >= cutoff:
        return   # checked recently enough; nothing to request
    try:
        conn.execute(
            "INSERT OR IGNORE INTO discovery_requests(account_id, requested_at)"
            " VALUES (?, ?)",
            (account_id, now().isoformat()),
        )
        conn.commit()
    except sqlite3.OperationalError as exc:
        # The low byte is the primary code; higher bits only say which kind of busy.
        # Anything else (missing table, disk error) is a real fault: let it surface.
        if exc.sqlite_errorcode & 0xFF != sqlite3.SQLITE_BUSY:
            raise
        conn.rollback()
        log.warning("discovery request for account %s skipped: database is locked", account_id)


# ── Manual Refresh (the owner's button; a mailbox write, never an API call) ───

# How long after an owner's Refresh press, or after a completed sync, another
# press is refused. Each press costs the daemon exactly one match-history call,
# so this caps manual cost at 6 calls/hour/account -- a user pressing all
# MAX_ACCOUNTS_PER_USER accounts non-stop adds ~60/hour, ~8% of the 720/hour
# budget (1 request per 5 s). It also outlasts the daemon's worst-case pickup
# (~3 min, one baseline span), so presses can't stack, and no Deadlock match is
# short enough to finish twice inside it. Unlike STALE_DISCOVERY_S (30 min, the
# automatic nudge), it is short enough to be useful right after a match.
REFRESH_COOLDOWN_S = 10 * 60


class NotOwnedError(Exception):
    """The user tried to refresh an account they haven't linked. API: 403."""


class NotSyncedError(Exception):
    """The account has never been synced; its first import is already immediate,
    and a mailbox row would be ignored until then. API: 409."""


class RefreshCooldownError(Exception):
    """A press inside REFRESH_COOLDOWN_S. API: 429 with Retry-After. `detail` is
    the plain-words reason the UI shows as-is."""

    def __init__(self, retry_after_s: int, detail: str):
        super().__init__(detail)
        self.retry_after_s = retry_after_s
        self.detail = detail


def _minutes(seconds: float) -> str:
    """'1 minute' / 'N minutes', rounded UP so 'again in N minutes' is never
    early (and never says 0)."""
    n = max(1, math.ceil(seconds / 60))
    return f"{n} minute" if n == 1 else f"{n} minutes"


def _minutes_ago(seconds: float) -> str:
    """'just now' / '1 minute ago' / 'N minutes ago', rounded DOWN (how long it
    has been, not how long to wait)."""
    n = int(seconds // 60)
    if n < 1:
        return "just now"
    return "1 minute ago" if n == 1 else f"{n} minutes ago"


def request_refresh(conn: sqlite3.Connection, account_id: int, *, user_id: int,
                    now=utcnow) -> dict:
    """The owner's Refresh: ask the daemon to re-check this account soon.

    Like _maybe_request_discovery this is a MAILBOX write (a discovery_requests
    row the daemon's next discover_due pass serves), never an external API call.
    Unlike it, it skips the 30-min STALE_DISCOVERY_S floor -- that floor would
    block almost every press right after a match -- and has its own, shorter
    per-account cooldown instead, measured from BOTH the last press
    (sync_state.refresh_requested_at) and the last completed sync.

    Checks, in order: owned (else NotOwnedError), synced at least once (else
    NotSyncedError), outside the cooldown (else RefreshCooldownError). Then:
    a request already waiting (e.g. from the automatic nudge) -> 'already_queued',
    filing nothing; otherwise stamp the press and file the row -> 'queued'.

    The stamp is a conditional UPDATE checked by rowcount, so two concurrent
    presses can't both pass the cooldown: the second UPDATE matches no row."""
    if not queries.owns_account(conn, user_id, account_id):
        raise NotOwnedError("You can only refresh accounts linked to your login.")
    sync = queries.sync_info(conn, account_id)
    if sync["last_synced_at"] is None:
        raise NotSyncedError("This account hasn't been synced yet. Its first import "
                             "starts automatically; there's nothing to refresh yet.")

    at = now()
    _check_refresh_cooldown(sync, at)
    if sync["requested"]:
        return {"account_id": account_id, "status": "already_queued",
                "requested_at": None}

    stamp = at.isoformat()
    cutoff = (at - timedelta(seconds=REFRESH_COOLDOWN_S)).isoformat()
    # ISO UTC timestamps compare lexicographically (same trick as maintenance_due).
    cur = conn.execute(
        "UPDATE sync_state SET refresh_requested_at = ?"
        " WHERE account_id = ?"
        "   AND (refresh_requested_at IS NULL OR refresh_requested_at < ?)",
        (stamp, account_id, cutoff),
    )
    if cur.rowcount == 0:
        # Another press won the race between our read and this write.
        conn.rollback()
        _check_refresh_cooldown(queries.sync_info(conn, account_id), at)
        raise RefreshCooldownError(REFRESH_COOLDOWN_S, "Refresh already requested "
                                   "just now. You can refresh again in "
                                   f"{_minutes(REFRESH_COOLDOWN_S)}.")
    conn.execute(
        "INSERT OR IGNORE INTO discovery_requests(account_id, requested_at) VALUES (?, ?)",
        (account_id, stamp),
    )
    conn.commit()
    return {"account_id": account_id, "status": "queued", "requested_at": stamp}


def _check_refresh_cooldown(sync: dict, at: datetime) -> None:
    """Raise RefreshCooldownError when the last press or the last completed sync
    is under REFRESH_COOLDOWN_S old. The more recent of the two names the reason."""
    candidates = [("pressed", sync["refresh_requested_at"]),
                  ("synced", sync["last_synced_at"])]
    recent = [(kind, _instant(iso)) for kind, iso in candidates if iso is not None]
    if not recent:
        return
    kind, latest = max(recent, key=lambda kv: kv[1])
    elapsed = (at - latest).total_seconds()
    remaining = REFRESH_COOLDOWN_S - elapsed
    if remaining <= 0:
        return
    if kind == "pressed":
        reason = f"Refresh already requested {_minutes_ago(elapsed)}."
    else:
        reason = f"This account was checked {_minutes_ago(elapsed)}."
    raise RefreshCooldownError(
        math.ceil(remaining),
        f"{reason} You can refresh again in {_minutes(remaining)}.",
    )


def overview(conn: sqlite3.Connection, scope: Scope, *, nudge: bool = True,
             now=utcnow) -> dict:
    sync = sync_status(conn)
    resolved = _resolved(conn, scope)
    if resolved is not None and nudge:
        # Returning to an idle account should feel current: nudge the daemon to
        # re-check it (a mailbox write, never a direct API call from the web).
        # The public /player route passes nudge=False: a visitor's read must
        # not write.
        _maybe_request_discovery(conn, resolved.account_id, now=now)
    if resolved is None:
        return {
            "account_id": None, "mmr_series": [], "current_rank": None, "seasons": [],
            "last_matches": [], "sync": sync, "provisional": False,
            "message": "No tracked account yet. Add one with:"
                       " python -m ingest add-account <id> --self",
        }

    names = queries.hero_names(conn)
    images = queries.hero_images(conn)
    recent = queries.last_matches(conn, resolved.account_id)
    for m in recent:
        m["hero_name"] = names.get(m["hero_id"], str(m["hero_id"]))
        m["image_url"] = images.get(m["hero_id"])
        m["won"] = bool(m["won"])
        # Name a summary row's real state (queued, waiting, unavailable, not
        # queued); the raw queue status stays internal.
        m["analysis_state"] = _analysis_state(m["source"], m.pop("queue_status"))
    # mmr_series + seasons + current_rank (the series' last point, which equals
    # the live rank -- api-findings spike 12/15), each named in its own season's
    # rank system.
    timeline = rank_timeline(conn, resolved.account_id, now=now)
    result = {
        "account_id": resolved.account_id,
        **timeline,
        "last_matches": recent,
        "sync": sync,
        # Provisional when any recent row is still a discovery summary; each row
        # also carries its own `source` so the UI can badge that row individually.
        "provisional": _is_provisional(recent),
    }
    if not recent:
        result["message"] = "No matches ingested yet — the worker may still be syncing."
    return result


def match_detail(conn: sqlite3.Connection, match_id: int,
                 account_id: int | None = None,
                 *, user_id: int | None = DEFAULT_USER_ID) -> dict | None:
    """One match, parsed for display: the 12-player roster, the perspective
    account's purchases, and the whole-match kill/death feed. None if the match
    isn't stored (the endpoint turns that into a 404).

    `account_id` is the "you" perspective -- carried from whichever Overview the
    click came from -- defaulting to the VIEWER's tracked self account. It decides
    which player is highlighted and whose purchases are shown, but never which
    match. The roster and feed are parsed from raw_json (the only place player_slot
    lives); names/images come from the lookup tables, mirroring overview(). Roster
    names resolve for the viewer (user_id): an anonymous viewer (None) sees personas
    / bare ids, never another user's private labels, and has no self account to
    anchor the "you" highlight to."""
    row = queries.match_core(conn, match_id)
    if row is None:
        return None

    raw = rawstore.load(row["raw_json"])   # transparently decompresses; legacy TEXT passes through
    meta = json.loads(raw) if raw else {}
    parsed = detail.parse_detail(meta)
    perspective = (account_id if account_id is not None
                   else queries.resolve_self_account_id(conn, user_id)
                   if user_id is not None else None)

    names = queries.hero_names(conn)
    images = queries.hero_images(conn)
    account_names = queries.resolve_names(
        conn, [p["account_id"] for p in parsed["players"]], user_id)

    players = []
    for p in parsed["players"]:
        players.append({
            **p,
            "hero_name": names.get(p["hero_id"], str(p["hero_id"])),
            "image_url": images.get(p["hero_id"]),
            "display_name": account_names.get(p["account_id"], str(p["account_id"])),
            "is_you": p["account_id"] == perspective,
        })

    deaths = []
    for d in parsed["deaths"]:
        killer_id = d["killer_hero_id"]
        deaths.append({
            **d,
            "killer_hero_name": names.get(killer_id) if killer_id is not None else None,
            "killer_image_url": images.get(killer_id) if killer_id is not None else None,
            "victim_hero_name": names.get(d["victim_hero_id"], str(d["victim_hero_id"])),
            "victim_image_url": images.get(d["victim_hero_id"]),
            "killer_is_you": d["killer_slot"] is not None
                             and _slot_account(parsed["players"], d["killer_slot"]) == perspective,
            "victim_is_you": _slot_account(parsed["players"], d["victim_slot"]) == perspective,
        })

    # Purchases are keyed on player_slot now, so resolve the perspective account
    # to its slot in this match's roster (a tracked account is never anonymized,
    # so this is unambiguous). None means the perspective didn't play this match.
    perspective_slot = next(
        (p["player_slot"] for p in parsed["players"] if p["account_id"] == perspective),
        None,
    )
    item_names = queries.item_names(conn)
    item_images = queries.item_images(conn)
    purchases = []
    if perspective_slot is not None:
        for b in queries.match_purchases(conn, match_id, perspective_slot):
            purchases.append({
                **b,
                "item_name": item_names.get(b["item_id"], str(b["item_id"])),
                "item_image_url": item_images.get(b["item_id"]),
            })

    # The perspective player's ability level-up order (skill order), decorated with
    # names/icons from the abilities reference table. Descriptive only: raw sequence
    # in game order, compared with nothing here (the Heroes tab has the comparison).
    ability_lookup = queries.ability_assets(conn)
    abilities = []
    if perspective_slot is not None:
        for e in queries.match_ability_events(conn, match_id, perspective_slot):
            asset = ability_lookup.get(e["ability_id"], {})
            abilities.append({
                **e,
                "ability_name": asset.get("name") or str(e["ability_id"]),
                "ability_type": asset.get("ability_type"),
                "image_url": asset.get("image_url"),
            })

    # Per-match kill trades vs each opponent (design note 2): raw counts in both
    # directions, attributed by slot off kill_events so an anonymized opponent
    # (account_id = 0) is still counted, with its hero surfaced for labelling.
    # Enemy team only -- kills are cross-team, so a teammate row would be 0/0.
    # No verdict here: a kill-trade verdict needs a baseline and lives in stats/.
    trades = []
    if perspective_slot is not None:
        perspective_team = next(
            (p["team"] for p in players if p["player_slot"] == perspective_slot), None)
        counts = {(t["killer_slot"], t["victim_slot"]): t["n"]
                  for t in queries.match_kill_trades(conn, match_id)}
        for p in players:
            if p["team"] == perspective_team:        # skips the perspective and its team
                continue
            slot = p["player_slot"]
            trades.append({
                "player_slot": slot,
                "account_id": p["account_id"],
                "display_name": p["display_name"],
                "hero_id": p["hero_id"],
                "hero_name": p["hero_name"],
                "image_url": p["image_url"],
                "team": p["team"],
                "kills_by_them_on_you": counts.get((slot, perspective_slot), 0),
                "kills_by_you_on_them": counts.get((perspective_slot, slot), 0),
            })
        trades.sort(key=lambda t: t["player_slot"])

    return {
        "match_id": row["match_id"],
        "start_time": row["start_time"],
        "duration_s": row["duration_s"],
        "game_mode": row["game_mode"],
        "winning_team": row["winning_team"],
        "average_badge_team0": row["average_badge_team0"],
        "average_badge_team1": row["average_badge_team1"],
        "account_id": perspective,
        "players": players,
        "purchases": purchases,
        "abilities": abilities,
        "deaths": deaths,
        "trades": trades,
    }


def _slot_account(players: list[dict], slot: int | None) -> int | None:
    """The account_id at a given player_slot, for the "is this you?" checks."""
    if slot is None:
        return None
    for p in players:
        if p["player_slot"] == slot:
            return p["account_id"]
    return None


def eras(conn: sqlite3.Connection) -> dict:
    era_rows = queries.list_eras(conn)
    result = {"eras": era_rows, "pending_candidates": queries.list_pending_candidates(conn)}
    if not era_rows:
        result["message"] = "No eras defined yet."
    return result


# ── Writes (admin era management) ────────────────────────────────────────────

def rebin_eras(conn: sqlite3.Connection) -> int:
    """Recompute every match's era_id from its start_time against the current
    era boundaries. A single UPDATE, no re-ingestion: redrawing a boundary
    re-scopes every era-scoped stat (scenario 3). Returns rows updated."""
    cur = conn.execute(
        "UPDATE matches SET era_id = ("
        "  SELECT e.era_id FROM patch_eras e"
        "  WHERE e.started_at <= matches.start_time"
        "  ORDER BY e.started_at DESC LIMIT 1)"
    )
    conn.commit()
    return cur.rowcount


def confirm_candidate(conn: sqlite3.Connection, candidate_id: int) -> dict:
    """Confirm an era candidate: create the era boundary (which closes the prior
    era, since an era runs until the next one's start), mark it confirmed, and
    re-bin matches so the new era has correctly-scoped stats from day one."""
    cand = queries.get_candidate(conn, candidate_id)
    if cand is None:
        return {"ok": False, "error": "candidate not found"}

    label = cand["post_title"] or f"Era from candidate {candidate_id}"
    conn.execute(
        "INSERT OR IGNORE INTO patch_eras(label, started_at) VALUES (?, ?)",
        (label, cand["posted_at"]),
    )
    era_row = conn.execute(
        "SELECT era_id FROM patch_eras WHERE started_at = ?", (cand["posted_at"],)
    ).fetchone()
    conn.execute(
        "UPDATE era_candidates SET status = 'confirmed' WHERE candidate_id = ?",
        (candidate_id,),
    )
    conn.commit()
    rebinned = rebin_eras(conn)
    return {"ok": True, "era_id": era_row["era_id"] if era_row else None,
            "rebinned": rebinned}


def dismiss_candidate(conn: sqlite3.Connection, candidate_id: int) -> dict:
    cand = queries.get_candidate(conn, candidate_id)
    if cand is None:
        return {"ok": False, "error": "candidate not found"}
    conn.execute(
        "UPDATE era_candidates SET status = 'dismissed' WHERE candidate_id = ?",
        (candidate_id,),
    )
    conn.commit()
    return {"ok": True}
