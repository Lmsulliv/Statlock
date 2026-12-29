"""Parameterized read queries: SQL in, raw count rows out. No statistics math
(that's stats/), no FastAPI. Shared by the API and the CLI through api.service.

Why direct SQL instead of the v_my_matchups / v_my_item_stats views: those
views group by era only and never expose a badge, so they cannot support the
rank-range slider. These queries keep the views' shape and add the badge and
game-mode predicates the presentation layer needs.

Rank-range basis: there is no per-player rank (api-findings #1); the only ranks
are the match-level team averages. Personal rows filter on the player's OWN
team's average badge -- the personal analogue of the baseline's match
team-average filter.
"""
import sqlite3

from api.scope import Scope, is_full_range
from ingest.util import DEFAULT_USER_ID
from stats.ability_order import PathGame
from stats.bought_against import PlayerGame
from stats.laning import LANE_END_S


def resolve_self_account_id(conn: sqlite3.Connection,
                            user_id: int = DEFAULT_USER_ID) -> int | None:
    """The user's default account: the one they flagged is_self (on user_accounts).
    None if they have none. user_id defaults to the local/dev user (Phase 1)."""
    row = conn.execute(
        "SELECT account_id FROM user_accounts WHERE user_id = ? AND is_self = 1"
        " ORDER BY account_id LIMIT 1",
        (user_id,),
    ).fetchone()
    return row["account_id"] if row else None


def list_tracked_accounts(conn: sqlite3.Connection,
                          user_id: int = DEFAULT_USER_ID) -> list[dict]:
    """The user's accounts (is_self first, then by id) for the account picker.
    display_name comes from tracked_accounts; is_self from the per-user link."""
    rows = conn.execute(
        "SELECT ua.account_id, ta.display_name, ua.is_self"
        " FROM user_accounts ua"
        " JOIN tracked_accounts ta ON ta.account_id = ua.account_id"
        " WHERE ua.user_id = ?"
        " ORDER BY ua.is_self DESC, ua.account_id",
        (user_id,),
    ).fetchall()
    return [dict(r) for r in rows]


def get_tracked_account(conn: sqlite3.Connection, account_id: int,
                        user_id: int = DEFAULT_USER_ID) -> dict | None:
    """One of the user's accounts, or None if they don't track it (lets the namer
    404). is_self comes from the per-user link, display_name from tracked_accounts."""
    row = conn.execute(
        "SELECT ua.account_id, ta.display_name, ua.is_self"
        " FROM user_accounts ua"
        " JOIN tracked_accounts ta ON ta.account_id = ua.account_id"
        " WHERE ua.account_id = ? AND ua.user_id = ?",
        (account_id, user_id),
    ).fetchone()
    return dict(row) if row else None


def latest_snapshot_id(conn: sqlite3.Connection) -> int | None:
    row = conn.execute("SELECT MAX(snapshot_id) AS s FROM baseline_snapshots").fetchone()
    return row["s"] if row and row["s"] is not None else None


def baseline_version(conn: sqlite3.Connection) -> tuple:
    """A cheap token that changes whenever the baseline data the read layer sees
    could have changed. Used to invalidate the in-process baseline cache.

    Three signals are needed: a brand-new snapshot bumps MAX(snapshot_id),
    but the nightly staggered refresh keeps the SAME snapshot_id and only rewrites
    the due eras' rows in place (ingest.maintenance.refresh_baselines), recording
    the fetch in baseline_refresh_state.last_refreshed_at. So a snapshot-id-only
    token would miss a staggered refresh and serve stale baselines; pairing it
    with MAX(last_refreshed_at) catches both. Third, a retry of one failed call
    (ingest.maintenance.retry_failed_baselines) moves neither, so it stamps
    worker_meta.last_baseline_retry_at. All are single-row reads over small tables
    -- cheap on every request."""
    snap = conn.execute("SELECT MAX(snapshot_id) AS s FROM baseline_snapshots").fetchone()
    refreshed = conn.execute(
        "SELECT MAX(last_refreshed_at) AS r FROM baseline_refresh_state").fetchone()
    retried = conn.execute(
        "SELECT value FROM worker_meta WHERE key = 'last_baseline_retry_at'").fetchone()
    return (snap["s"] if snap else None, refreshed["r"] if refreshed else None,
            retried["value"] if retried else None)


def ingest_version(conn: sqlite3.Connection) -> tuple:
    """A cheap token that changes whenever a new match has been ingested. Used to
    invalidate the LIVE baseline cache (baseline_performance / baseline_laning),
    which AVGs over every match_players / laning_stats row rather than over the
    stored snapshot tables, so it moves with ingestion, not the nightly refresh.

    MAX(match_id) is O(1) on the INTEGER PRIMARY KEY and advances on every
    ingested match; because one match is one transaction (hard rule 4), the
    match_players / laning_stats / kill_events rows a live baseline reads land
    together with the matches row this token watches. Known gap: a
    `reprocess-archive` backfill rewrites kill_events (lane_deaths) WITHOUT moving
    MAX(match_id), so the live cache would keep serving pre-backfill lane_deaths
    means until the paired TTL floor lapses or a real match ingests -- an
    acceptable bound for a population mean over thousands of games."""
    row = conn.execute("SELECT MAX(match_id) AS m FROM matches").fetchone()
    return (row["m"] if row else None,)


def _era_in(era_ids: tuple[int, ...] | None, column: str) -> tuple[str, list]:
    """`AND column IN (...)`, or no filter for None (all-time)."""
    if era_ids is None:
        return "", []
    placeholders = ",".join("?" for _ in era_ids)
    return f" AND {column} IN ({placeholders})", list(era_ids)


def _time_clause(scope: Scope, alias: str) -> tuple[str, list]:
    """When-it-was-played predicate for PERSONAL rows: the era selection AND the
    date window, in one clause so no query can honour one and miss the other.
    `alias` is the table carrying era_id and start_time (matches or the
    v_account_matches view). date_from is a bare 'YYYY-MM-DD', which sorts before
    every ISO start_time on that day, so the day's first instant is included."""
    sql, params = _era_in(scope.era_ids, f"{alias}.era_id")
    if scope.date_from is not None:
        sql += f" AND {alias}.start_time >= ?"
        params.append(scope.date_from)
    return sql, params


def _baseline_time_clause(scope: Scope, alias: str) -> tuple[str, list]:
    """The LIVE baselines' twin of _time_clause: whole eras, never the window's
    dates (see Scope.baseline_era_ids), matching the stored baselines."""
    return _era_in(scope.baseline_era_ids, f"{alias}.era_id")


def _baseline_era_ids(scope: Scope) -> tuple[int, ...]:
    """Era ids to SUM on the STORED baseline side. All-time uses the era_id=0
    sentinel (a single snapshot covering the whole timeline); a specific selection
    sums those eras' per-era baseline rows."""
    return (0,) if scope.baseline_era_ids is None else scope.baseline_era_ids


def _badge_clause(scope: Scope, team_column: str,
                  badge_table: str = "m") -> tuple[str, list]:
    """Personal badge predicate on the player's own team average. Dropped at
    full range so NULL-badge matches still count (see Scope.is_full_badge_range).

    `badge_table` is the alias carrying average_badge_team0/1: the `matches` join
    alias ("m") for the metadata-only queries, or the v_account_matches alias for
    the view-backed ones (whose summary rows have NULL badge columns, so a
    narrowed range drops them -- exactly the honest behaviour we want)."""
    return _badge_between(scope.badge_min, scope.badge_max, team_column, badge_table)


def _baseline_badge_clause(scope: Scope, team_column: str,
                           badge_table: str = "m") -> tuple[str, list]:
    """The LIVE baselines' twin of _badge_clause: the comparison group's range,
    never the personal one (see Scope.baseline_badges). With no bracket to compare
    with it matches no rows, which every caller already reads as "no baseline"."""
    if scope.baseline_badges is None:
        return " AND 0", []
    return _badge_between(*scope.baseline_badges, team_column, badge_table)


def _badge_between(badge_min: int, badge_max: int, team_column: str,
                   badge_table: str) -> tuple[str, list]:
    if is_full_range(badge_min, badge_max):
        return "", []
    expr = (
        f"(CASE WHEN {team_column} = 0 THEN {badge_table}.average_badge_team0"
        f" ELSE {badge_table}.average_badge_team1 END)"
    )
    return f" AND {expr} BETWEEN ? AND ?", [badge_min, badge_max]


# ── Personal aggregates ──────────────────────────────────────────────────────

def _matchup_games(scope: Scope, my_hero_id: int | None,
                   enemy_hero_id: int | None = None) -> tuple[str, list]:
    """FROM and WHERE for the account's games against enemy heroes: one row per (my
    player, enemy player) pair. Shared, so the games listed for a matchup are exactly
    the ones its row counts."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "me.team")
    hero_sql, hero_params = ("", [])
    if my_hero_id is not None:
        hero_sql, hero_params = " AND me.hero_id = ?", [my_hero_id]
    enemy_sql, enemy_params = ("", [])
    if enemy_hero_id is not None:
        enemy_sql, enemy_params = " AND opp.hero_id = ?", [enemy_hero_id]
    # In-lane: keep only enemies in the SAME lane pair as me. Lane slots pair as
    # {1,2}/{3,4}/{5,6}; (lane+1)/2 is the integer group id (1,1,2,2,3,3), so this
    # captures both laners I faced, not a single 1v1. Personal side only -- the
    # global comparison switches to the same-lane baseline in baseline_matchups.
    lane_sql = (" AND (me.lane + 1) / 2 = (opp.lane + 1) / 2") if scope.in_lane else ""

    sql = (
        " FROM match_players me"
        " JOIN match_players opp"
        "   ON opp.match_id = me.match_id AND opp.team != me.team"
        " JOIN matches m ON m.match_id = me.match_id"
        " WHERE me.account_id = ? AND m.game_mode = ?"
        + era_sql + badge_sql + hero_sql + enemy_sql + lane_sql
    )
    params = ([scope.account_id, scope.game_mode] + era_params + badge_params
              + hero_params + enemy_params)
    return sql, params


def personal_matchups(conn: sqlite3.Connection, scope: Scope,
                      my_hero_id: int | None = None) -> list[dict]:
    """Personal record per (my hero, enemy hero) for the scoped account."""
    games_sql, params = _matchup_games(scope, my_hero_id)
    sql = (
        "SELECT me.hero_id AS my_hero, opp.hero_id AS enemy_hero,"
        " COUNT(*) AS games, SUM(me.won) AS wins"
        + games_sql +
        " GROUP BY me.hero_id, opp.hero_id"
    )
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


def personal_matchup_games(conn: sqlite3.Connection, scope: Scope, my_hero_id: int,
                           enemy_hero_id: int) -> list[dict]:
    """The games behind one personal_matchups row, newest first."""
    games_sql, params = _matchup_games(scope, my_hero_id, enemy_hero_id)
    sql = (
        "SELECT m.match_id, m.start_time, me.won, me.kills, me.deaths, me.assists,"
        " m.duration_s"
        + games_sql +
        " ORDER BY m.start_time DESC, m.match_id DESC"
    )
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


def personal_kill_trades(conn: sqlite3.Connection, scope: Scope,
                         my_hero_id: int | None = None) -> list[dict]:
    """Kill counts per enemy hero for the scoped account, in both directions:
    {enemy_hero, kills_by_you_on_them, kills_by_them_on_you}. The kill-trade twin
    of personal_matchups -- the same me/opponent self-join and the SAME scope
    clauses, so these counts line up with that query's games-faced figures -- but
    it also joins kill_events on the (me, opp) slot pair and tallies each
    direction. Killer/victim resolve to a hero through match_players by
    (match_id, player_slot), so an anonymized opponent (account_id = 0) still
    counts under the hero it piloted.

    Kept separate from personal_matchups on purpose: folding this kill_events join
    into that query would multiply its rows and corrupt its COUNT(*)/SUM(won)
    games-faced counts. An enemy hero faced but never traded with simply doesn't
    appear here, and the caller merges it back in as 0. NULL killer_slot rows
    (tower/creep) match neither slot condition, so non-player kills never count."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "me.team")
    hero_sql, hero_params = ("", [])
    if my_hero_id is not None:
        hero_sql, hero_params = " AND me.hero_id = ?", [my_hero_id]
    lane_sql = (" AND (me.lane + 1) / 2 = (opp.lane + 1) / 2") if scope.in_lane else ""

    sql = (
        "SELECT opp.hero_id AS enemy_hero,"
        " SUM(CASE WHEN ke.killer_slot = me.player_slot"
        "          AND ke.victim_slot = opp.player_slot THEN 1 ELSE 0 END)"
        "   AS kills_by_you_on_them,"
        " SUM(CASE WHEN ke.killer_slot = opp.player_slot"
        "          AND ke.victim_slot = me.player_slot THEN 1 ELSE 0 END)"
        "   AS kills_by_them_on_you"
        " FROM match_players me"
        " JOIN match_players opp"
        "   ON opp.match_id = me.match_id AND opp.team != me.team"
        " JOIN matches m ON m.match_id = me.match_id"
        " JOIN kill_events ke ON ke.match_id = me.match_id"
        "   AND ((ke.killer_slot = me.player_slot AND ke.victim_slot = opp.player_slot)"
        "     OR (ke.killer_slot = opp.player_slot AND ke.victim_slot = me.player_slot))"
        " WHERE me.account_id = ? AND m.game_mode = ?"
        + era_sql + badge_sql + hero_sql + lane_sql +
        " GROUP BY opp.hero_id"
    )
    params = [scope.account_id, scope.game_mode] + era_params + badge_params + hero_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


# ── Death patterns (kill_events aggregated across the scoped match set) ───────

def death_by_enemy_hero(conn: sqlite3.Connection, scope: Scope) -> list[dict]:
    """Per enemy hero across the scoped matches: {enemy_hero, games_faced, deaths}
    -- how often each enemy hero you faced was the one that killed you.

    Modeled on personal_kill_trades' me/opponent self-join with the SAME scope
    clauses, but a LEFT JOIN to kill_events on the (killer = opp, victim = me)
    slot pair, so an enemy hero you faced but never died to still appears at 0
    deaths. COUNT(DISTINCT me.match_id) is robust to the same enemy hero showing
    up on two enemy players in one match. Killer/victim resolve to a hero through
    match_players by (match_id, player_slot), so an anonymized opponent
    (account_id = 0) still counts under the hero it piloted. A NULL killer_slot
    (tower / creep) matches no opp.player_slot, so environment deaths are excluded
    from the by-hero ranking -- there is no hero to attribute them to. Raw counts
    only; no verdict (there is no stored per-matchup death baseline)."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "me.team")
    sql = (
        "SELECT opp.hero_id AS enemy_hero,"
        " COUNT(DISTINCT me.match_id) AS games_faced,"
        " SUM(CASE WHEN ke.event_id IS NOT NULL THEN 1 ELSE 0 END) AS deaths"
        " FROM match_players me"
        " JOIN match_players opp"
        "   ON opp.match_id = me.match_id AND opp.team != me.team"
        " JOIN matches m ON m.match_id = me.match_id"
        " LEFT JOIN kill_events ke ON ke.match_id = me.match_id"
        "   AND ke.killer_slot = opp.player_slot AND ke.victim_slot = me.player_slot"
        " WHERE me.account_id = ? AND m.game_mode = ?"
        + era_sql + badge_sql +
        " GROUP BY opp.hero_id"
    )
    params = [scope.account_id, scope.game_mode] + era_params + badge_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


def damage_taken_by_enemy_hero(conn: sqlite3.Connection, scope: Scope) -> list[dict]:
    """Per enemy hero across the scoped matches: {enemy_hero, games_faced,
    total_damage} -- how much GROSS damage each enemy hero you faced dealt TO you
    (damage_matrix, materialized into damage_taken_sources).

    The twin of death_by_enemy_hero: the same me/opponent self-join and scope
    clauses, but a LEFT JOIN to damage_taken_sources on the (source = opp,
    victim = me) slot pair, so an enemy hero you faced but who never damaged you
    still appears at 0. COUNT(DISTINCT me.match_id) counts games faced (robust to
    the same hero on two enemy players in one match); SUM(dts.damage_taken) is the
    gross total, which the service divides by games faced for an average. Source
    resolves to a hero through match_players by (match_id, player_slot), so an
    anonymized opponent (account_id = 0) still counts under the hero it piloted. A
    NULL source_slot (environment) matches no opp.player_slot, so non-hero damage
    is excluded. Raw, GROSS, RELATIVE totals only; no verdict and no baseline
    (api-findings: damage_matrix is pre-mitigation and does not reconcile with the
    net damage-taken total)."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "me.team")
    sql = (
        "SELECT opp.hero_id AS enemy_hero,"
        " COUNT(DISTINCT me.match_id) AS games_faced,"
        " SUM(dts.damage_taken) AS total_damage"
        " FROM match_players me"
        " JOIN match_players opp"
        "   ON opp.match_id = me.match_id AND opp.team != me.team"
        " JOIN matches m ON m.match_id = me.match_id"
        " LEFT JOIN damage_taken_sources dts ON dts.match_id = me.match_id"
        "   AND dts.source_slot = opp.player_slot AND dts.victim_slot = me.player_slot"
        " WHERE me.account_id = ? AND m.game_mode = ?"
        + era_sql + badge_sql +
        " GROUP BY opp.hero_id"
    )
    params = [scope.account_id, scope.game_mode] + era_params + badge_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


def scoped_match_count(conn: sqlite3.Connection, scope: Scope) -> int:
    """How many scoped games the account played -- the zero-fill denominator for
    the death timeline. Same era/badge/game-mode predicates and the duration_s > 0
    guard as personal_performance, so it counts exactly the games the population
    death baseline does."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "mp.team")
    sql = (
        "SELECT COUNT(*) AS n"
        " FROM match_players mp"
        " JOIN matches m ON m.match_id = mp.match_id"
        " WHERE mp.account_id = ? AND m.game_mode = ? AND m.duration_s > 0"
        + era_sql + badge_sql
    )
    params = [scope.account_id, scope.game_mode] + era_params + badge_params
    row = conn.execute(sql, params).fetchone()
    return row["n"] if row else 0


def personal_death_times(conn: sqlite3.Connection, scope: Scope) -> list[dict]:
    """The account's deaths as {match_id, game_time_s}, one row per kill_event in
    which the account was the victim. Untimed deaths (game_time_s IS NULL) are
    dropped -- they can't be placed on the timeline. Same scope predicates and the
    duration_s > 0 guard as scoped_match_count, so every returned match is one of
    the counted games."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "me.team")
    sql = (
        "SELECT me.match_id AS match_id, ke.game_time_s AS game_time_s"
        " FROM match_players me"
        " JOIN kill_events ke ON ke.match_id = me.match_id"
        "   AND ke.victim_slot = me.player_slot"
        " JOIN matches m ON m.match_id = me.match_id"
        " WHERE me.account_id = ? AND m.game_mode = ? AND m.duration_s > 0"
        "   AND ke.game_time_s IS NOT NULL"
        + era_sql + badge_sql
    )
    params = [scope.account_id, scope.game_mode] + era_params + badge_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


def population_death_timeline(conn: sqlite3.Connection,
                             scope: Scope) -> tuple[int, dict[int, int]]:
    """The live "field" death baseline, the timeline twin of baseline_performance:
    (population_games, {minute: deaths}) computed straight from kill_events +
    match_players over the same era/badge/game-mode scope. The scoped account is
    excluded (v.account_id != ?) so the comparison is "you vs the field"; each
    population row is badge-scoped by its OWN team average, exactly like the
    personal side. `minute` is the uncapped game-minute (game_time_s / 60); the
    pure stats.deaths layer folds the long tail into the trailing bin so the cap
    lives in one place. population_games counts the same scoped player-games as
    the deaths numerator, so deaths/games is an honest per-game death rate."""
    era_sql, era_params = _baseline_time_clause(scope, "m")
    badge_sql, badge_params = _baseline_badge_clause(scope, "v.team")
    params = [scope.account_id, scope.game_mode] + era_params + badge_params
    population_games = population_size(conn, scope)["games"]

    deaths_sql = (
        "SELECT (ke.game_time_s / 60) AS minute, COUNT(*) AS deaths"
        " FROM kill_events ke"
        " JOIN match_players v ON v.match_id = ke.match_id"
        "   AND v.player_slot = ke.victim_slot"
        " JOIN matches m ON m.match_id = ke.match_id"
        " WHERE v.account_id != ? AND m.game_mode = ? AND m.duration_s > 0"
        "   AND ke.game_time_s IS NOT NULL"
        + era_sql + badge_sql +
        " GROUP BY minute"
    )
    by_minute = {r["minute"]: r["deaths"]
                 for r in conn.execute(deaths_sql, params).fetchall()}
    return population_games, by_minute


def population_size(conn: sqlite3.Connection, scope: Scope) -> dict:
    """How many player-games the live baselines draw on at this scope, all heroes,
    and when the newest was played: {games, newest_at}."""
    era_sql, era_params = _baseline_time_clause(scope, "m")
    badge_sql, badge_params = _baseline_badge_clause(scope, "v.team")
    row = conn.execute(
        "SELECT COUNT(*) AS games, MAX(m.start_time) AS newest_at"
        " FROM match_players v"
        " JOIN matches m ON m.match_id = v.match_id"
        " WHERE v.account_id != ? AND m.game_mode = ? AND m.duration_s > 0"
        + era_sql + badge_sql,
        [scope.account_id, scope.game_mode] + era_params + badge_params,
    ).fetchone()
    return dict(row)


def bought_against_population(conn: sqlite3.Connection, scope: Scope, item_id: int) -> dict:
    """The input of stats.bought_against for one item, live from the ingested matches:

    - games: one PlayerGame per player at the baseline eras and ranks, grouped by their
      hero and the match's era. Players with no recorded purchase at all are left out:
      what they bought is unknown, not nothing.
    - purchases_by_item: {item_id: player-games that bought it}, for every item.
    - matches: how many matches those players come from.
    - unranked_matches_left_out: see _unranked_matches_left_out.
    - ranked_from, ranked_to: see _ranked_match_dates.

    Unlike the other live baselines this never excludes the scoped account, so nothing
    here depends on who is asking."""
    era_sql, era_params = _baseline_time_clause(scope, "m")
    badge_sql, badge_params = _baseline_badge_clause(scope, "mp.team")
    in_eras = " WHERE m.game_mode = ? AND m.duration_s > 0" + era_sql
    era_params = [scope.game_mode] + era_params

    # Lineups ignore the rank range: a buyer in range can face a team outside it.
    lineups: dict[tuple[int, int], set[int]] = {}
    for r in conn.execute(
            "SELECT mp.match_id, mp.team, mp.hero_id FROM match_players mp"
            " JOIN matches m ON m.match_id = mp.match_id" + in_eras, era_params):
        lineups.setdefault((r["match_id"], r["team"]), set()).add(r["hero_id"])
    # Team is 0 or 1. Frozen once per team, since its six opponents share the set.
    facing = {(match_id, 1 - team): frozenset(heroes)
              for (match_id, team), heroes in lineups.items()}

    params = era_params + badge_params
    players = conn.execute(
        "SELECT mp.match_id, mp.team, mp.hero_id, m.era_id,"
        " MAX(ip.item_id = ?) AS bought"
        " FROM match_players mp"
        " JOIN matches m ON m.match_id = mp.match_id"
        " JOIN match_item_purchases ip"
        "   ON ip.match_id = mp.match_id AND ip.player_slot = mp.player_slot"
        + in_eras + badge_sql +
        " GROUP BY mp.match_id, mp.player_slot", [item_id] + params).fetchall()
    purchases = conn.execute(
        "SELECT ip.item_id, COUNT(*) AS n FROM match_players mp"
        " JOIN matches m ON m.match_id = mp.match_id"
        " JOIN match_item_purchases ip"
        "   ON ip.match_id = mp.match_id AND ip.player_slot = mp.player_slot"
        + in_eras + badge_sql + " GROUP BY ip.item_id", params).fetchall()

    return {
        "games": [PlayerGame(r["match_id"], (r["hero_id"], r["era_id"]),
                             facing.get((r["match_id"], r["team"]), frozenset()),
                             bool(r["bought"])) for r in players],
        "purchases_by_item": {r["item_id"]: r["n"] for r in purchases},
        "matches": len({r["match_id"] for r in players}),
        "unranked_matches_left_out": _unranked_matches_left_out(conn, scope),
        **_ranked_match_dates(conn, scope),
    }


def _ranked_match_dates(conn: sqlite3.Connection, scope: Scope) -> dict:
    """When the first and last match with a rank inside a narrowed range were played, so
    the range can be named in the ladder of that time. Both None without such a match."""
    if scope.baseline_badges is None or is_full_range(*scope.baseline_badges):
        return {"ranked_from": None, "ranked_to": None}
    era_sql, era_params = _baseline_time_clause(scope, "m")
    badge_min, badge_max = scope.baseline_badges
    # Badges 0-9 are matches with no recorded rank, whatever their date.
    badge_sql, badge_params = _badge_between(max(badge_min, 10), badge_max, "mp.team", "m")
    row = conn.execute(
        "SELECT MIN(m.start_time) AS ranked_from, MAX(m.start_time) AS ranked_to"
        " FROM match_players mp JOIN matches m ON m.match_id = mp.match_id"
        " WHERE m.game_mode = ? AND m.duration_s > 0" + era_sql + badge_sql,
        [scope.game_mode] + era_params + badge_params).fetchone()
    return dict(row)


def _unranked_matches_left_out(conn: sqlite3.Connection, scope: Scope) -> int:
    """Matches at the baseline eras that the rank range drops only because they carry no
    rank. That is badge 0 in every match since August 2026, or NULL. A range starting at
    0 keeps the badge-0 ones, and the full range drops nothing."""
    if scope.baseline_badges is None or is_full_range(*scope.baseline_badges):
        return 0
    era_sql, era_params = _baseline_time_clause(scope, "m")
    return conn.execute(
        "SELECT COUNT(*) FROM matches m WHERE m.game_mode = ? AND m.duration_s > 0"
        " AND COALESCE(m.average_badge_team0, 0) = 0"
        " AND COALESCE(m.average_badge_team1, 0) = 0"
        " AND COALESCE(m.average_badge_team0, -1) < ?" + era_sql,
        [scope.game_mode, scope.baseline_badges[0]] + era_params).fetchone()[0]


def personal_item_stats(conn: sqlite3.Connection, scope: Scope,
                        hero_id: int) -> list[dict]:
    """Personal record per item for one hero for the scoped account."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "mp.team")
    sql = (
        "SELECT ip.item_id AS item_id, COUNT(*) AS games, SUM(mp.won) AS wins,"
        " AVG(ip.purchase_time_s) AS avg_purchase_s"
        " FROM match_players mp"
        " JOIN match_item_purchases ip"
        "   ON ip.match_id = mp.match_id AND ip.player_slot = mp.player_slot"
        " JOIN matches m ON m.match_id = mp.match_id"
        " WHERE mp.account_id = ? AND mp.hero_id = ? AND m.game_mode = ?"
        + era_sql + badge_sql +
        " GROUP BY ip.item_id"
    )
    params = [scope.account_id, hero_id, scope.game_mode] + era_params + badge_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


def personal_item_use(conn: sqlite3.Connection, scope: Scope, item_id: int) -> list[dict]:
    """One item across every hero the scoped account played: {hero_id, hero_games,
    games, wins, avg_purchase_s}, most games first. games/wins/avg_purchase_s cover the
    games it was bought in, and equal personal_item_stats' row for that hero.

    hero_games counts match_players rows, so analyzed games only: a discovery summary
    has no purchases, and counting it would read as "didn't buy"."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "mp.team")
    sql = (
        "SELECT mp.hero_id AS hero_id, COUNT(*) AS hero_games,"
        " COUNT(ip.item_id) AS games,"
        " SUM(CASE WHEN ip.item_id IS NOT NULL THEN mp.won END) AS wins,"
        " AVG(ip.purchase_time_s) AS avg_purchase_s"
        " FROM match_players mp"
        " JOIN matches m ON m.match_id = mp.match_id"
        " LEFT JOIN match_item_purchases ip"
        "   ON ip.match_id = mp.match_id AND ip.player_slot = mp.player_slot"
        "   AND ip.item_id = ?"
        " WHERE mp.account_id = ? AND m.game_mode = ?"
        + era_sql + badge_sql +
        " GROUP BY mp.hero_id"
        " ORDER BY hero_games DESC, mp.hero_id"
    )
    params = [item_id, scope.account_id, scope.game_mode] + era_params + badge_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


def personal_hero_games(conn: sqlite3.Connection, scope: Scope, hero_id: int) -> int:
    """The account's analyzed games on one hero: personal_item_use's hero_games, for when
    no item is involved."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "mp.team")
    sql = (
        "SELECT COUNT(*) AS games FROM match_players mp"
        " JOIN matches m ON m.match_id = mp.match_id"
        " WHERE mp.account_id = ? AND mp.hero_id = ? AND m.game_mode = ?"
        + era_sql + badge_sql
    )
    params = [scope.account_id, hero_id, scope.game_mode] + era_params + badge_params
    return conn.execute(sql, params).fetchone()["games"]


def personal_ability_points(conn: sqlite3.Connection, scope: Scope,
                            hero_id: int) -> list[dict]:
    """Every ability point the scoped account spent on one hero, as {match_id, won,
    ability_id, point_number, game_time_s}, ordered by match then skill-up order. The won flag
    comes from joining match_players (the played hero's win/loss), so the stats
    layer can split the skill order by result. Same era/badge/game_mode predicates
    as personal_item_stats keep it consistent with the rest of the app."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "mp.team")
    sql = (
        "SELECT ae.match_id AS match_id, mp.won AS won, ae.ability_id AS ability_id,"
        " ae.point_number AS point_number, ae.game_time_s AS game_time_s"
        " FROM match_players mp"
        " JOIN ability_events ae"
        "   ON ae.match_id = mp.match_id AND ae.player_slot = mp.player_slot"
        " JOIN matches m ON m.match_id = mp.match_id"
        " WHERE mp.account_id = ? AND mp.hero_id = ? AND m.game_mode = ?"
        + era_sql + badge_sql +
        " ORDER BY ae.match_id, ae.point_number"
    )
    params = [scope.account_id, hero_id, scope.game_mode] + era_params + badge_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


# The average badge of a player's own team; badges 0-9 and NULL mean no recorded rank.
_TEAM_BADGE = ("(CASE WHEN mp.team = 0 THEN m.average_badge_team0"
               " ELSE m.average_badge_team1 END)")


def ability_path_population(conn: sqlite3.Connection, scope: Scope, hero_id: int) -> dict:
    """The input of stats.ability_order's paths for everyone else on one hero, live from
    the ingested matches at the baseline eras and ranks, the scoped account excluded:

    - games: one PathGame per player-game with ability data.
    - ranks: per game, in the same order, (badge or None, start_time).
    - unranked_games_left_out: see _unranked_hero_games_left_out."""
    era_sql, era_params = _baseline_time_clause(scope, "m")
    badge_sql, badge_params = _baseline_badge_clause(scope, "mp.team")
    rows = conn.execute(
        "SELECT mp.match_id, mp.player_slot, mp.account_id, m.start_time,"
        f" {_TEAM_BADGE} AS badge, ae.ability_id, ae.game_time_s"
        " FROM match_players mp"
        " JOIN matches m ON m.match_id = mp.match_id"
        " JOIN ability_events ae"
        "   ON ae.match_id = mp.match_id AND ae.player_slot = mp.player_slot"
        " WHERE mp.hero_id = ? AND mp.account_id != ? AND m.game_mode = ?"
        "   AND m.duration_s > 0" + era_sql + badge_sql,
        [hero_id, scope.account_id, scope.game_mode] + era_params + badge_params).fetchall()
    played: dict[tuple[int, int], dict] = {}
    for r in rows:
        game = played.setdefault((r["match_id"], r["player_slot"]), {"row": r, "points": []})
        game["points"].append((r["ability_id"], r["game_time_s"]))
    return {
        "games": [PathGame(g["row"]["account_id"], tuple(g["points"]))
                  for g in played.values()],
        "ranks": [(badge if (badge := g["row"]["badge"]) and badge >= 10 else None,
                   g["row"]["start_time"]) for g in played.values()],
        "unranked_games_left_out": _unranked_hero_games_left_out(conn, scope, hero_id),
    }


def _unranked_hero_games_left_out(conn: sqlite3.Connection, scope: Scope,
                                  hero_id: int) -> int:
    """Other players' games on the hero that the rank range drops only because they carry
    no rank. The per-hero twin of _unranked_matches_left_out, with its rules."""
    if scope.baseline_badges is None or is_full_range(*scope.baseline_badges):
        return 0
    era_sql, era_params = _baseline_time_clause(scope, "m")
    return conn.execute(
        "SELECT COUNT(*) FROM match_players mp JOIN matches m ON m.match_id = mp.match_id"
        " WHERE mp.hero_id = ? AND mp.account_id != ? AND m.game_mode = ? AND m.duration_s > 0"
        f" AND COALESCE({_TEAM_BADGE}, 0) < 10 AND COALESCE({_TEAM_BADGE}, -1) < ?"
        " AND EXISTS (SELECT 1 FROM ability_events ae"
        "   WHERE ae.match_id = mp.match_id AND ae.player_slot = mp.player_slot)" + era_sql,
        [hero_id, scope.account_id, scope.game_mode, scope.baseline_badges[0]]
        + era_params).fetchone()[0]


def account_match_times(conn: sqlite3.Connection, account_id: int) -> list[dict]:
    """Every known match of the account as {start_time}, oldest first. No scope
    filter on purpose, and unanalyzed summaries count: this answers "was the
    player active", which a mode, era or missing metadata must not change."""
    rows = conn.execute(
        "SELECT start_time FROM v_account_matches WHERE account_id = ?"
        " ORDER BY start_time",
        (account_id,),
    ).fetchall()
    return [dict(r) for r in rows]


def is_tracked(conn: sqlite3.Connection, account_id: int) -> bool:
    """Whether the account's own match history is discovered. If not, we only
    know the games it shared with tracked players."""
    return conn.execute(
        "SELECT 1 FROM tracked_accounts WHERE account_id = ?", (account_id,)
    ).fetchone() is not None


def account_results(conn: sqlite3.Connection, scope: Scope,
                    my_hero_id: int | None = None,
                    full_only: bool = True) -> list[dict]:
    """Every scoped match for the account as {match_id, start_time, won, source},
    ordered oldest-first. This is the raw time-ordered stream tilt analysis groups
    into sessions (stats.sessions); the same era/badge/mode predicates as the other
    personal queries keep it consistent with what the rest of the app counts.

    `my_hero_id` optionally restricts to matches where the account played that
    hero -- recurring-player analysis uses it so the self-baseline matches the
    hero-filtered co-occurrence set (the rest of the app's "my hero" filter).

    Reads v_account_matches. `full_only` controls whether provisional summaries
    are included: tilt (which only needs win/loss and match time) passes False so
    a fresh import gets a session view immediately, while recurring-players keeps
    the default True so its self-baseline stays aligned with its metadata-only
    co-player counts (recurring can't see co-players from a summary). Either way a
    summary row with an unknown result is dropped (`won IS NOT NULL`): it can't
    join a win/loss stream without being silently miscounted as a loss."""
    era_sql, era_params = _time_clause(scope, "mp")
    badge_sql, badge_params = _badge_clause(scope, "mp.team", badge_table="mp")
    hero_sql, hero_params = ("", [])
    if my_hero_id is not None:
        hero_sql, hero_params = " AND mp.hero_id = ?", [my_hero_id]
    full_sql = " AND mp.source = 'full'" if full_only else ""
    sql = (
        "SELECT mp.match_id, mp.start_time, mp.won, mp.source"
        " FROM v_account_matches mp"
        " WHERE mp.account_id = ? AND mp.game_mode = ? AND mp.won IS NOT NULL"
        + full_sql + era_sql + badge_sql + hero_sql +
        " ORDER BY mp.start_time ASC, mp.match_id ASC"
    )
    params = [scope.account_id, scope.game_mode] + era_params + badge_params + hero_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


def hero_record_rows(conn: sqlite3.Connection, scope: Scope) -> list[dict]:
    """Per-hero win/loss record for the scoped account, as {hero_id, games, wins,
    provisional}. Reads v_account_matches so a fresh import gets a hero list from
    its provisional summaries; `provisional` is 1 for a hero any of whose
    contributing rows is summary-backed (MAX over the boolean), so the service can
    flag heroes still awaiting metadata. Same era/badge/game-mode predicates as the
    rest of the personal reads. A summary row with an unknown result (won IS NULL)
    can't be scored win/loss and is dropped; a NULL hero_id (shouldn't happen) is
    excluded so it never forms a bogus bucket."""
    era_sql, era_params = _time_clause(scope, "mp")
    badge_sql, badge_params = _badge_clause(scope, "mp.team", badge_table="mp")
    sql = (
        "SELECT mp.hero_id AS hero_id, COUNT(*) AS games, SUM(mp.won) AS wins,"
        " MAX(mp.source = 'summary') AS provisional"
        " FROM v_account_matches mp"
        " WHERE mp.account_id = ? AND mp.game_mode = ?"
        "   AND mp.won IS NOT NULL AND mp.hero_id IS NOT NULL"
        + era_sql + badge_sql +
        " GROUP BY mp.hero_id"
    )
    params = [scope.account_id, scope.game_mode] + era_params + badge_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


def recurring_co_players(conn: sqlite3.Connection, scope: Scope,
                         my_hero_id: int | None = None) -> list[dict]:
    """Every other player who shared the account's scoped matches, as
    {account_id, same_team, games, wins}. The structural twin of
    personal_matchups: a self-join of match_players on the same match, but keyed
    on the OTHER player's account_id instead of their hero, and split by whether
    they were on my team (same_team=1) or against me (0) rather than always
    opponents. `wins` sums me.won -- the same value for every row of a match --
    so it counts the shared games I won (with that teammate / against that
    opponent). No co-occurrence floor here: stats.recurring owns that gate."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "me.team")
    hero_sql, hero_params = ("", [])
    if my_hero_id is not None:
        hero_sql, hero_params = " AND me.hero_id = ?", [my_hero_id]

    # In-lane: keep only co-players in the SAME lane pair as me. Same lane-pair
    # predicate personal_matchups uses ({1,2}/{3,4}/{5,6}; (lane+1)/2 is the group
    # id), but team-agnostic on purpose -- it keeps any co-player who shared my lane
    # pairing whether teammate or opponent, so a shared-game count drops to just the
    # lane-pair games. When in_lane is false this is empty and behaviour is as before.
    # The self-baseline is deliberately NOT lane-filtered here: it's account_results
    # (the service's overall win rate over the same matches), and in_lane changes only
    # which co-players count inside those matches, not which matches I played -- so
    # account_results stays scope-wide. Don't "fix" it to match this predicate.
    lane_sql = (" AND (me.lane + 1) / 2 = (other.lane + 1) / 2") if scope.in_lane else ""

    # Exclude anonymized players (account_id = 0) on the OTHER side only. Two
    # reasons: an account_id = 0 co-player is not a real recurring person, and --
    # because account_id is no longer unique within a match -- all of a lobby's
    # zeros would otherwise collapse into one GROUP BY other.account_id bucket,
    # inflating its games/wins. This is deliberately NOT done where hero identity
    # is what's counted (personal_matchups): an anonymized opponent still played a
    # known hero and must count toward matchups.
    sql = (
        "SELECT other.account_id AS account_id,"
        " (other.team = me.team) AS same_team,"
        " COUNT(*) AS games, SUM(me.won) AS wins"
        " FROM match_players me"
        " JOIN match_players other"
        "   ON other.match_id = me.match_id AND other.account_id != me.account_id"
        "   AND other.account_id != 0"
        " JOIN matches m ON m.match_id = me.match_id"
        " WHERE me.account_id = ? AND m.game_mode = ?"
        + era_sql + badge_sql + hero_sql + lane_sql +
        " GROUP BY other.account_id, same_team"
    )
    params = [scope.account_id, scope.game_mode] + era_params + badge_params + hero_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


# ── Global baselines (re-summed across stored brackets) ──────────────────────

def baseline_matchups(conn: sqlite3.Connection, scope: Scope,
                      snapshot_id: int) -> dict[tuple[int, int], dict]:
    """SUM(wins)/SUM(matches) per (hero, enemy) across every stored bracket
    contained in the requested badge range and across the scoped eras.
    Keyed by (hero_id, enemy_hero_id)."""
    if scope.baseline_badges is None:   # no bracket to compare with
        return {}
    era_ids = _baseline_era_ids(scope)
    era_ph = ",".join("?" for _ in era_ids)
    # In-lane compares against the same-lane (laning-phase) baseline; otherwise
    # the overall one. The two never mix (same_lane is part of the PK).
    same_lane = 1 if scope.in_lane else 0
    sql = (
        "SELECT hero_id, enemy_hero_id, SUM(wins) AS wins, SUM(matches) AS matches"
        " FROM baseline_hero_matchups"
        " WHERE snapshot_id = ?"
        f"   AND era_id IN ({era_ph})"
        "   AND badge_min >= ? AND badge_max <= ?"
        "   AND same_lane = ?"
        " GROUP BY hero_id, enemy_hero_id"
    )
    params = [snapshot_id, *era_ids, *scope.baseline_badges, same_lane]
    out: dict[tuple[int, int], dict] = {}
    for r in conn.execute(sql, params).fetchall():
        out[(r["hero_id"], r["enemy_hero_id"])] = {"wins": r["wins"], "matches": r["matches"]}
    return out


def baseline_item_stats(conn: sqlite3.Connection, scope: Scope, hero_id: int,
                        snapshot_id: int) -> dict[int, dict]:
    """SUM(wins)/SUM(matches) per item for one hero, re-summed across the
    bracket subset and eras. avg_purchase_s is matches-weighted across brackets.
    Keyed by item_id."""
    if scope.baseline_badges is None:   # no bracket to compare with
        return {}
    era_ids = _baseline_era_ids(scope)
    era_ph = ",".join("?" for _ in era_ids)
    sql = (
        "SELECT item_id, SUM(wins) AS wins, SUM(matches) AS matches,"
        " SUM(avg_purchase_s * matches) / NULLIF(SUM(matches), 0) AS avg_purchase_s"
        " FROM baseline_hero_item_stats"
        " WHERE snapshot_id = ? AND hero_id = ?"
        f"   AND era_id IN ({era_ph})"
        "   AND badge_min >= ? AND badge_max <= ?"
        " GROUP BY item_id"
    )
    params = [snapshot_id, hero_id, *era_ids, *scope.baseline_badges]
    out: dict[int, dict] = {}
    for r in conn.execute(sql, params).fetchall():
        out[r["item_id"]] = {
            "wins": r["wins"], "matches": r["matches"],
            "avg_purchase_s": r["avg_purchase_s"],
        }
    return out


def _buy_rate_brackets(conn: sqlite3.Connection, scope: Scope,
                       snapshot_id: int) -> tuple[list[tuple], list[tuple]]:
    """(used, skipped) (era_id, badge_min, badge_max) triples in scope. A bracket is
    used only when it has both item rows and hero totals; one with a single side is
    skipped, because counting its games but not its purchases (or the reverse) would
    bend the rate. One with neither side is in neither list."""
    era_ids = _baseline_era_ids(scope)
    era_ph = ",".join("?" for _ in era_ids)

    def brackets(table: str) -> set[tuple]:
        return {tuple(r) for r in conn.execute(
            f"SELECT DISTINCT era_id, badge_min, badge_max FROM {table}"
            f" WHERE snapshot_id = ? AND era_id IN ({era_ph})"
            "   AND badge_min >= ? AND badge_max <= ?",
            (snapshot_id, *era_ids, *scope.baseline_badges))}

    items = brackets("baseline_hero_item_stats")
    totals = brackets("baseline_hero_totals")
    return sorted(items & totals), sorted(items ^ totals)


def _in_brackets(brackets: list[tuple]) -> tuple[str, list]:
    """A predicate keeping only the given (era_id, badge_min, badge_max) triples."""
    sql = "(era_id, badge_min, badge_max) IN (VALUES " + \
        ",".join("(?, ?, ?)" for _ in brackets) + ")"
    return sql, [value for bracket in brackets for value in bracket]


def baseline_buy_counts(conn: sqlite3.Connection, scope: Scope, snapshot_id: int,
                        item_id: int) -> dict:
    """How many of each hero's baseline games included a purchase of one item, for
    stats.items.buy_rate. Both counts cover exactly the `used` brackets.

    heroes: hero_id -> {buyers, games}. buyers is None, not 0, when the API reported
    no row: it omits pairs under 20 matches (data-model.md, "Buy rate")."""
    if scope.baseline_badges is None:   # no bracket to compare with
        return {"heroes": {}, "used": [], "skipped": []}
    used, skipped = _buy_rate_brackets(conn, scope, snapshot_id)
    if not used:
        return {"heroes": {}, "used": [], "skipped": skipped}

    in_used, used_params = _in_brackets(used)
    buyers = {r["hero_id"]: r["buyers"] for r in conn.execute(
        "SELECT hero_id, SUM(matches) AS buyers FROM baseline_hero_item_stats"
        f" WHERE snapshot_id = ? AND item_id = ? AND {in_used} GROUP BY hero_id",
        (snapshot_id, item_id, *used_params))}
    heroes = {r["hero_id"]: {"buyers": buyers.get(r["hero_id"]), "games": r["games"]}
              for r in conn.execute(
                  "SELECT hero_id, SUM(matches) AS games FROM baseline_hero_totals"
                  f" WHERE snapshot_id = ? AND {in_used} GROUP BY hero_id",
                  (snapshot_id, *used_params))}
    return {"heroes": heroes, "used": used, "skipped": skipped}


def baseline_item_population(conn: sqlite3.Connection, scope: Scope, snapshot_id: int,
                             item_id: int) -> dict:
    """baseline_buy_counts plus `purchase_times`: hero_id -> mean purchase time over the
    same `used` brackets, weighted by buyers. A row without a time carries no weight."""
    counts = baseline_buy_counts(conn, scope, snapshot_id, item_id)
    if not counts["used"]:
        return {**counts, "purchase_times": {}}
    in_used, used_params = _in_brackets(counts["used"])
    times = {r["hero_id"]: r["avg_purchase_s"] for r in conn.execute(
        "SELECT hero_id, SUM(avg_purchase_s * matches)"
        "   / NULLIF(SUM(CASE WHEN avg_purchase_s IS NOT NULL THEN matches END), 0)"
        "   AS avg_purchase_s"
        " FROM baseline_hero_item_stats"
        f" WHERE snapshot_id = ? AND item_id = ? AND {in_used} GROUP BY hero_id",
        (snapshot_id, item_id, *used_params))}
    return {**counts, "purchase_times": times}


def baseline_hero_buy_counts(conn: sqlite3.Connection, scope: Scope, snapshot_id: int,
                             hero_id: int) -> dict:
    """baseline_buy_counts turned around: one hero's baseline games, and how many of them
    included each item. An item the API reported no row for is absent, not 0."""
    if scope.baseline_badges is None:   # no bracket to compare with
        return {"games": 0, "buyers": {}, "used": [], "skipped": []}
    used, skipped = _buy_rate_brackets(conn, scope, snapshot_id)
    if not used:
        return {"games": 0, "buyers": {}, "used": [], "skipped": skipped}

    in_used, used_params = _in_brackets(used)
    params = (snapshot_id, hero_id, *used_params)
    games = conn.execute(
        "SELECT COALESCE(SUM(matches), 0) AS games FROM baseline_hero_totals"
        f" WHERE snapshot_id = ? AND hero_id = ? AND {in_used}", params).fetchone()["games"]
    buyers = {r["item_id"]: r["buyers"] for r in conn.execute(
        "SELECT item_id, SUM(matches) AS buyers FROM baseline_hero_item_stats"
        f" WHERE snapshot_id = ? AND hero_id = ? AND {in_used} GROUP BY item_id", params)}
    return {"games": games, "buyers": buyers, "used": used, "skipped": skipped}


def baseline_bracket_games(conn: sqlite3.Connection, scope: Scope,
                           snapshot_id: int) -> dict[tuple, int]:
    """(era_id, badge_min, badge_max) -> player-games in every bracket the scope's
    baseline asks for, whether or not its item call worked."""
    era_ids = _baseline_era_ids(scope)
    rows = conn.execute(
        "SELECT era_id, badge_min, badge_max, SUM(matches) AS games"
        " FROM baseline_hero_totals WHERE snapshot_id = ?"
        f" AND era_id IN ({','.join('?' for _ in era_ids)})"
        " AND badge_min >= ? AND badge_max <= ?"
        " GROUP BY era_id, badge_min, badge_max",
        (snapshot_id, *era_ids, *scope.baseline_badges)).fetchall()
    return {(r["era_id"], r["badge_min"], r["badge_max"]): r["games"] for r in rows}


def failed_baseline_calls(conn: sqlite3.Connection) -> set[tuple]:
    """(era_id, endpoint, badge_min) of every baseline call waiting for a retry."""
    return {tuple(r) for r in conn.execute(
        "SELECT era_id, endpoint, badge_min FROM baseline_fetch_failures")}


def fetched_baseline_eras(conn: sqlite3.Connection) -> set[int]:
    """Era ids (0 = all-time) whose baseline calls have all been made at least once."""
    return {r["era_id"] for r in conn.execute("SELECT era_id FROM baseline_refresh_state")}


# ── Continuous-metric performance ────────────────────────────────────────────
#
# The single source of truth for the continuous metrics surfaced on the
# Performance screen. Every SQL expr references ONLY the `mp` alias, so one
# formula serves both the personal per-match values and the population AVG -- and
# the same expr reads correctly whether `mp` is match_players (metadata) or the
# v_account_matches view (which carries duration_s too, so net worth / min needs
# no `matches` join). `label` and `higher_is_better` are presentation metadata,
# not statistics math: the verdict itself is computed in stats/ (CLAUDE.md hard
# rule 1); higher_is_better only tells the service which direction counts as
# "good" (see api.service).
PERF_METRICS = [
    {"key": "net_worth_per_min", "label": "Net worth / min",
     "expr": "mp.net_worth * 60.0 / mp.duration_s", "higher_is_better": True},
    {"key": "kills", "label": "Kills", "expr": "mp.kills", "higher_is_better": True},
    {"key": "deaths", "label": "Deaths", "expr": "mp.deaths", "higher_is_better": False},
    {"key": "assists", "label": "Assists", "expr": "mp.assists", "higher_is_better": True},
    {"key": "last_hits", "label": "Last hits", "expr": "mp.last_hits", "higher_is_better": True},
    {"key": "denies", "label": "Denies", "expr": "mp.denies", "higher_is_better": True},
    {"key": "player_damage", "label": "Player damage",
     "expr": "mp.player_damage", "higher_is_better": True},
    {"key": "obj_damage", "label": "Obj damage",
     "expr": "mp.obj_damage", "higher_is_better": True},
    {"key": "healing", "label": "Healing", "expr": "mp.healing", "higher_is_better": True},
    {"key": "player_damage_taken", "label": "Damage taken",
     "expr": "mp.player_damage_taken", "higher_is_better": False},
]


def personal_performance(conn: sqlite3.Connection, scope: Scope) -> list[dict]:
    """One row per scoped match the account played: hero_id, source, plus each
    metric's per-match value (PERF_METRICS). Raw rows, not aggregates -- the
    service buckets them per hero and overall and hands the value lists to
    stats.mean_interval / mean_verdict (which need the spread, not just a mean).

    Reads v_account_matches, so a freshly imported account's provisional history
    summaries feed the screen before full metadata is drained (and drop out under
    a narrowed era/badge scope, whose NULL columns fail the predicates). The
    duration guard allows NULL (a summary row may not know its duration): the row
    still contributes its known metrics, and net-worth-per-minute is NULL for it
    (x / NULL) rather than a fabricated number. Same era/badge/game-mode
    predicates as personal_matchups."""
    era_sql, era_params = _time_clause(scope, "mp")
    badge_sql, badge_params = _badge_clause(scope, "mp.team", badge_table="mp")
    select = ", ".join(f"({mdef['expr']}) AS {mdef['key']}" for mdef in PERF_METRICS)
    sql = (
        f"SELECT mp.hero_id AS hero_id, mp.source AS source, {select}"
        " FROM v_account_matches mp"
        " WHERE mp.account_id = ? AND mp.game_mode = ?"
        "   AND (mp.duration_s IS NULL OR mp.duration_s > 0)"
        + era_sql + badge_sql
    )
    params = [scope.account_id, scope.game_mode] + era_params + badge_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


def performance_series(conn: sqlite3.Connection, scope: Scope,
                       my_hero_id: int | None = None) -> list[dict]:
    """The time-ordered twin of personal_performance: one row per scoped match,
    carrying start_time and won alongside each metric's per-match value, ordered
    oldest-first. Trends buckets this single stream into rolling windows and
    calendar buckets (stats.trends), so win rate and the continuous metrics are
    always aligned to the same matches. Same era/badge/game-mode predicates and
    the same duration guard as personal_performance; `my_hero_id` optionally
    restricts to one hero, the trends analogue of the matchups perspective.

    Reads v_account_matches like personal_performance, so summaries feed the
    series too. `AND mp.won IS NOT NULL` drops a summary row whose result is
    unknown: the win-rate series sums `won`, and a NULL there can neither win nor
    lose a bucket -- it must not silently count as a loss."""
    era_sql, era_params = _time_clause(scope, "mp")
    badge_sql, badge_params = _badge_clause(scope, "mp.team", badge_table="mp")
    hero_sql, hero_params = ("", [])
    if my_hero_id is not None:
        hero_sql, hero_params = " AND mp.hero_id = ?", [my_hero_id]
    select = ", ".join(f"({mdef['expr']}) AS {mdef['key']}" for mdef in PERF_METRICS)
    sql = (
        f"SELECT mp.match_id AS match_id, mp.start_time AS start_time,"
        f" mp.hero_id AS hero_id, mp.won AS won, mp.source AS source, {select}"
        " FROM v_account_matches mp"
        " WHERE mp.account_id = ? AND mp.game_mode = ?"
        "   AND (mp.duration_s IS NULL OR mp.duration_s > 0)"
        "   AND mp.won IS NOT NULL"
        + era_sql + badge_sql + hero_sql +
        " ORDER BY mp.start_time ASC, mp.match_id ASC"
    )
    params = [scope.account_id, scope.game_mode] + era_params + badge_params + hero_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


def baseline_performance(conn: sqlite3.Connection, scope: Scope,
                         my_hero_ids: list[int]) -> dict:
    """Population mean of each continuous metric, computed live from match_players.

    There is no stored continuous baseline (the baseline_* snapshot tables carry
    only win/loss + item timing; see docs/data-model.md), but every player's
    per-match stats are ingested, so "the typical player at this scope" is just an
    AVG over the same era/badge/game-mode predicates. The scoped account itself is
    excluded so the comparison is "you vs the field" -- the live analogue of the
    snapshot baselines being external to you. Each population row is badge-scoped
    by its OWN team average, exactly like the personal side.

    Returns {hero_id: {"n": games, <metric_key>: mean_or_None, ...}} plus an
    "overall" entry pooled across exactly the heroes you played (my_hero_ids) --
    the continuous analogue of matchups()'s hero-mix-matched overall baseline.
    A metric that is NULL for the whole population comes back as None, which the
    service reads as "no baseline" and shows personal-only.

    Reads v_account_matches restricted to source = 'full': a population baseline
    must rest only on real ingested metadata, never on another account's
    provisional summary (which carries no damage/badge context anyway). That
    `source = 'full'` slice is byte-for-byte the old match_players JOIN matches, so
    baseline numbers are unchanged; the view is used only so PERF_METRICS' single
    duration expr (mp.duration_s) resolves here exactly as on the personal side."""
    era_sql, era_params = _baseline_time_clause(scope, "mp")
    badge_sql, badge_params = _baseline_badge_clause(scope, "mp.team", badge_table="mp")
    avg_select = ", ".join(f"AVG({mdef['expr']}) AS {mdef['key']}" for mdef in PERF_METRICS)
    base_from = (
        " FROM v_account_matches mp"
        " WHERE mp.source = 'full' AND mp.account_id != ? AND mp.game_mode = ?"
        "   AND mp.duration_s > 0"
        + era_sql + badge_sql
    )
    base_params = [scope.account_id, scope.game_mode] + era_params + badge_params

    out: dict = {}
    per_hero_sql = (f"SELECT mp.hero_id AS hero_id, COUNT(*) AS n, {avg_select}"
                    + base_from + " GROUP BY mp.hero_id")
    for r in conn.execute(per_hero_sql, base_params).fetchall():
        out[r["hero_id"]] = {k: r[k] for k in r.keys() if k != "hero_id"}

    if my_hero_ids:
        hero_ph = ",".join("?" for _ in my_hero_ids)
        overall_sql = (f"SELECT COUNT(*) AS n, {avg_select}"
                       + base_from + f" AND mp.hero_id IN ({hero_ph})")
        row = conn.execute(overall_sql, base_params + list(my_hero_ids)).fetchone()
        if row is not None:
            out["overall"] = {k: row[k] for k in row.keys()}
    return out


# ── Laning (early-game continuous metrics at the lane-end mark) ───────────────

# The laning analogue of PERF_METRICS: the early-game numbers the laning report
# compares, read off the lane-end snapshot materialized in laning_stats (the `ls`
# alias both queries below use). Unlike PERF_METRICS these are RAW cumulative
# values, not per-minute -- every player is read at ~the same fixed mark
# (LANE_END_S), so the values are directly comparable without normalizing by time.
# net worth at end of laning is the headline; last hits (the snapshot's
# creep_kills) and denies are the supporting laning fundamentals. label /
# higher_is_better are presentation metadata; the verdict math lives in stats/.
#
# lane_deaths is the combat half of "did you lose your lane" and the one metric not
# read off the laning_stats snapshot: it counts kill_events where you were the
# victim of a lane-pair opponent (opposite team, same (lane+1)/2 pairing -- the
# app's "in lane" rule everywhere else) at or before LANE_END_S. Its expr is a
# correlated subquery over the outer ls (match_id, player_slot) and mp (team, lane)
# aliases that BOTH personal_laning and baseline_laning expose, so it rides the
# same select-building loops with no special-casing. COUNT(*) is never NULL, so a
# played match with no qualifying death contributes a real 0 (a player with no
# laning_stats row stays absent); the baseline AVGs that same count over the field
# for an honest per-game comparison -- never a fabricated 0. NULL killer_slot
# (tower/creep) and untimed deaths (game_time_s IS NULL) fail the join/predicate
# and are excluded -- neither can be attributed to a lane opponent. LANE_END_S is
# inlined as an int literal (a trusted stats/ constant, not user input): the shared
# loops concatenate exprs without per-metric bind params, so a placeholder here
# would desync the parameter list.
LANING_METRICS = [
    {"key": "net_worth", "label": "Net worth @ lane end",
     "expr": "ls.net_worth", "higher_is_better": True},
    {"key": "last_hits", "label": "Last hits @ lane end",
     "expr": "ls.last_hits", "higher_is_better": True},
    {"key": "denies", "label": "Denies @ lane end",
     "expr": "ls.denies", "higher_is_better": True},
    {"key": "lane_deaths", "label": "Lane deaths @ lane end",
     "expr": (
         "(SELECT COUNT(*) FROM kill_events ke"
         "  JOIN match_players opp ON opp.match_id = ke.match_id"
         "    AND opp.player_slot = ke.killer_slot"
         "  WHERE ke.match_id = ls.match_id"
         "    AND ke.victim_slot = ls.player_slot"
         "    AND opp.team != mp.team"
         "    AND (opp.lane + 1) / 2 = (mp.lane + 1) / 2"
         f"    AND ke.game_time_s <= {LANE_END_S})"),
     "higher_is_better": False},
]


def personal_laning(conn: sqlite3.Connection, scope: Scope) -> list[dict]:
    """One row per scoped match the account played, carrying hero_id plus each
    laning metric's value at the lane-end snapshot (LANING_METRICS). The laning
    twin of personal_performance: raw rows, not aggregates -- the service buckets
    them per hero and overall and hands the value lists to stats.mean_interval /
    mean_verdict. laning_stats holds only the snapshot values, so hero/account/
    team come from match_players joined on (match_id, player_slot); same era/badge/
    game-mode predicates as personal_performance. A match with no lane-end snapshot
    simply has no laning_stats row, so it drops out honestly."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "mp.team")
    select = ", ".join(f"({mdef['expr']}) AS {mdef['key']}" for mdef in LANING_METRICS)
    sql = (
        f"SELECT mp.hero_id AS hero_id, {select}"
        " FROM laning_stats ls"
        " JOIN match_players mp ON mp.match_id = ls.match_id"
        "   AND mp.player_slot = ls.player_slot"
        " JOIN matches m ON m.match_id = ls.match_id"
        " WHERE mp.account_id = ? AND m.game_mode = ? AND m.duration_s > 0"
        + era_sql + badge_sql
    )
    params = [scope.account_id, scope.game_mode] + era_params + badge_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


def personal_laning_outcomes(conn: sqlite3.Connection, scope: Scope) -> list[dict]:
    """One row per scoped match: hero_id, won, and each LANING_METRICS value at
    the lane-end snapshot. The win-condition twin of personal_laning -- same
    joins/predicates, plus mp.won so the service can split a match into met /
    not-met by a laning condition and read off each side's win rate."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "mp.team")
    select = ", ".join(f"({mdef['expr']}) AS {mdef['key']}" for mdef in LANING_METRICS)
    sql = (
        f"SELECT mp.hero_id AS hero_id, mp.won AS won, {select}"
        " FROM laning_stats ls"
        " JOIN match_players mp ON mp.match_id = ls.match_id"
        "   AND mp.player_slot = ls.player_slot"
        " JOIN matches m ON m.match_id = ls.match_id"
        " WHERE mp.account_id = ? AND m.game_mode = ? AND m.duration_s > 0"
        + era_sql + badge_sql
    )
    params = [scope.account_id, scope.game_mode] + era_params + badge_params
    return [dict(r) for r in conn.execute(sql, params).fetchall()]


def baseline_laning(conn: sqlite3.Connection, scope: Scope,
                    my_hero_ids: list[int]) -> dict:
    """Population mean of each laning metric at the lane-end mark, computed live
    from laning_stats -- the laning analogue of baseline_performance. There is no
    stored continuous baseline; every player's lane-end snapshot is materialized,
    so "the typical player at this scope" is an AVG over the same era/badge/
    game-mode predicates, with the scoped account excluded ("you vs the field").
    Each population row is badge-scoped by its OWN team average, like the personal
    side. Returns {hero_id: {"n": games, <metric_key>: mean_or_None, ...}} plus an
    "overall" entry pooled across exactly the heroes you played (my_hero_ids)."""
    era_sql, era_params = _baseline_time_clause(scope, "m")
    badge_sql, badge_params = _baseline_badge_clause(scope, "mp.team")
    avg_select = ", ".join(f"AVG({mdef['expr']}) AS {mdef['key']}" for mdef in LANING_METRICS)
    base_from = (
        " FROM laning_stats ls"
        " JOIN match_players mp ON mp.match_id = ls.match_id"
        "   AND mp.player_slot = ls.player_slot"
        " JOIN matches m ON m.match_id = ls.match_id"
        " WHERE mp.account_id != ? AND m.game_mode = ? AND m.duration_s > 0"
        + era_sql + badge_sql
    )
    base_params = [scope.account_id, scope.game_mode] + era_params + badge_params

    out: dict = {}
    per_hero_sql = (f"SELECT mp.hero_id AS hero_id, COUNT(*) AS n, {avg_select}"
                    + base_from + " GROUP BY mp.hero_id")
    for r in conn.execute(per_hero_sql, base_params).fetchall():
        out[r["hero_id"]] = {k: r[k] for k in r.keys() if k != "hero_id"}

    if my_hero_ids:
        hero_ph = ",".join("?" for _ in my_hero_ids)
        overall_sql = (f"SELECT COUNT(*) AS n, {avg_select}"
                       + base_from + f" AND mp.hero_id IN ({hero_ph})")
        row = conn.execute(overall_sql, base_params + list(my_hero_ids)).fetchone()
        if row is not None:
            out["overall"] = {k: row[k] for k in row.keys()}
    return out


# ── Early deaths (share of games with a death before the lane-end mark) ───────

# One player-game's answer to "did they die by the lane-end mark?": 1, 0, or NULL
# when the death records can't say. It is only 0 when every recorded death has a
# time and none is early, so a missing or untimed one never passes for a "no".
# LANE_END_S is inlined for the same reason as in LANING_METRICS.
_EARLY_DEATH_EXPR = (
    "(SELECT CASE WHEN COUNT(CASE WHEN ke.game_time_s"
    f" <= {LANE_END_S} THEN 1 END) > 0 THEN 1"
    "             WHEN COUNT(ke.game_time_s) >= mp.deaths THEN 0 END"
    "   FROM kill_events ke"
    "  WHERE ke.match_id = mp.match_id AND ke.victim_slot = mp.player_slot)")

# Both sides count the same way: COUNT and SUM skip the NULL (unknown) games, and a
# match that ended before the mark is left out. Reading match_players directly keeps
# provisional summaries, which have no death times, out of it.
_EARLY_DEATH_COUNTS = (
    f"SELECT COUNT({_EARLY_DEATH_EXPR}) AS games,"
    f" COALESCE(SUM({_EARLY_DEATH_EXPR}), 0) AS games_with"
    " FROM match_players mp"
    " JOIN matches m ON m.match_id = mp.match_id"
    f" WHERE m.game_mode = ? AND m.duration_s >= {LANE_END_S}")


def personal_early_deaths(conn: sqlite3.Connection, scope: Scope) -> dict:
    """{games, games_with}: the account's scoped games that can be judged, and those
    with at least one death at or before the lane-end mark. Same era/badge/game-mode
    predicates as personal_laning."""
    era_sql, era_params = _time_clause(scope, "m")
    badge_sql, badge_params = _badge_clause(scope, "mp.team")
    return dict(conn.execute(
        _EARLY_DEATH_COUNTS + " AND mp.account_id = ?" + era_sql + badge_sql,
        [scope.game_mode, scope.account_id] + era_params + badge_params).fetchone())


def baseline_early_deaths(conn: sqlite3.Connection, scope: Scope,
                          my_hero_ids: list[int]) -> dict:
    """The same two counts over everyone else's games on the heroes you played:
    the rate twin of baseline_performance's pooled "overall" entry."""
    era_sql, era_params = _baseline_time_clause(scope, "m")
    badge_sql, badge_params = _baseline_badge_clause(scope, "mp.team")
    hero_ph = ",".join("?" for _ in my_hero_ids)
    return dict(conn.execute(
        _EARLY_DEATH_COUNTS + f" AND mp.account_id != ? AND mp.hero_id IN ({hero_ph})"
        + era_sql + badge_sql,
        [scope.game_mode, scope.account_id, *my_hero_ids] + era_params + badge_params
    ).fetchone())


# ── Reference name lookups ───────────────────────────────────────────────────

def hero_names(conn: sqlite3.Connection) -> dict[int, str]:
    return {r["hero_id"]: r["name"] for r in
            conn.execute("SELECT hero_id, name FROM heroes").fetchall()}


def hero_images(conn: sqlite3.Connection) -> dict[int, str | None]:
    """hero_id -> icon URL (heroes.image_url, from assets images.icon_hero_card).
    May be None for heroes whose asset row has no image."""
    return {r["hero_id"]: r["image_url"] for r in
            conn.execute("SELECT hero_id, image_url FROM heroes").fetchall()}


def item_names(conn: sqlite3.Connection) -> dict[int, str]:
    return {r["item_id"]: r["name"] for r in
            conn.execute("SELECT item_id, name FROM items").fetchall()}


def item_reference(conn: sqlite3.Connection, item_id: int) -> dict | None:
    """One item's stored reference fields, or None if we don't know the item."""
    row = conn.execute(
        "SELECT item_id, name, image_url, tier, slot_type, cost, is_active, is_disabled,"
        " details_json FROM items WHERE item_id = ?", (item_id,)).fetchone()
    return dict(row) if row else None


def item_list(conn: sqlite3.Connection) -> list[dict]:
    """Every shop item with a readable name, by tier then name. Some items carry only
    an internal `upgrade_...` id as their name (docs/api-findings.md)."""
    return [dict(r) for r in conn.execute(
        "SELECT item_id, name, image_url, tier, slot_type, is_disabled FROM items"
        " WHERE name NOT GLOB 'upgrade_*' ORDER BY tier, name")]


def item_components(conn: sqlite3.Connection, item_id: int) -> list[dict]:
    """The items an item is built from, cheapest first."""
    return [dict(r) for r in conn.execute(
        "SELECT i.item_id, i.name, i.image_url FROM item_components c"
        " JOIN items i ON i.item_id = c.component_item_id"
        " WHERE c.item_id = ? ORDER BY i.cost, i.name", (item_id,))]


# ── Name resolution (manual label > Steam persona > bare account id) ─────────

# Manual labels are keyed by user_id (account_labels) and are PRIVATE to that user.
# resolve_names() defaults to DEFAULT_USER_ID (the local/dev user) so the CLI and
# local mode read their own labels, but every request-scoped caller must thread the
# viewer's own user_id -- and pass None for an anonymous viewer (auth on, nobody
# logged in), which skips labels entirely so one user's names never leak to another.


def _labels_for(conn: sqlite3.Connection, account_ids: list[int],
                user_id: int) -> dict[int, str]:
    """{account_id: display_name} from account_labels for one user, restricted to
    the requested ids."""
    if not account_ids:
        return {}
    placeholders = ",".join("?" for _ in account_ids)
    rows = conn.execute(
        f"SELECT account_id, display_name FROM account_labels"
        f" WHERE user_id = ? AND account_id IN ({placeholders})",
        [user_id, *account_ids],
    ).fetchall()
    return {r["account_id"]: r["display_name"] for r in rows}


def _persona_names(conn: sqlite3.Connection, account_ids: list[int]) -> dict[int, str]:
    """{account_id: persona_name} from steam_personas, skipping NULL placeholders
    (private/unresolved profiles must lose to the bare-id fallback)."""
    if not account_ids:
        return {}
    placeholders = ",".join("?" for _ in account_ids)
    rows = conn.execute(
        f"SELECT account_id, persona_name FROM steam_personas"
        f" WHERE account_id IN ({placeholders}) AND persona_name IS NOT NULL",
        list(account_ids),
    ).fetchall()
    return {r["account_id"]: r["persona_name"] for r in rows}


def resolve_names(conn: sqlite3.Connection, account_ids,
                  user_id: int | None = DEFAULT_USER_ID) -> dict[int, str]:
    """{account_id: name} for every requested id, with precedence: this user's
    manual label > steam_personas.persona_name > str(account_id). Every id resolves
    to a string (never None), so callers can surface co-players and opponents --
    mostly untracked -- by their best name.

    user_id=None means an anonymous viewer (auth on, nobody logged in): skip the
    private labels entirely and resolve from Steam personas / bare ids only, so one
    user's labels are never shown to another viewer."""
    ids = list(dict.fromkeys(account_ids))   # dedupe, preserve order
    labels = _labels_for(conn, ids, user_id) if user_id is not None else {}
    personas = _persona_names(conn, ids)
    return {
        aid: (labels.get(aid) or personas.get(aid) or str(aid))
        for aid in ids
    }


def item_images(conn: sqlite3.Connection) -> dict[int, str | None]:
    """item_id -> shop-art URL (items.image_url, from the assets loader).
    May be None for items whose asset row has no image."""
    return {r["item_id"]: r["image_url"] for r in
            conn.execute("SELECT item_id, image_url FROM items").fetchall()}


def ability_assets(conn: sqlite3.Connection) -> dict[int, dict]:
    """ability_id -> {name, ability_type, image_url} from the abilities reference
    table (loaded by tracker.reference.load_abilities). Abilities live nowhere in
    the items table, so this is the only name/icon source for a skill-up. name/type/
    image may be None for a sparse asset row -- callers fall back to str(id)."""
    return {r["ability_id"]: {"name": r["name"], "ability_type": r["ability_type"],
                              "image_url": r["image_url"]}
            for r in conn.execute(
                "SELECT ability_id, name, ability_type, image_url FROM abilities"
            ).fetchall()}


def list_ranks(conn: sqlite3.Connection) -> list[dict]:
    """Rank tiers of both rank systems, ordered low to high (name + color; art
    derived in service)."""
    return [dict(r) for r in conn.execute(
        "SELECT rank_system, tier, name, color FROM ranks ORDER BY rank_system, tier"
    ).fetchall()]


def list_ranked_seasons(conn: sqlite3.Connection) -> list[dict]:
    """Ranked seasons, oldest first. Each covers [started_at, next started_at)."""
    return [dict(r) for r in conn.execute(
        "SELECT slug, label, rank_system, started_at FROM ranked_seasons ORDER BY started_at"
    ).fetchall()]


# ── Overview / sync / eras ───────────────────────────────────────────────────

def mmr_series(conn: sqlite3.Connection, account_id: int) -> list[dict]:
    """The full rank-over-time series for an account, ordered by the rank rows'
    OWN timestamp (account_rank_history.recorded_at: the match's start_time, from
    match-history since Nov 2026 and mmr-history before). Deliberately no join to
    matches: the old INNER JOIN dropped every rank point whose match we never
    ingested (api-findings, spike 12)."""
    rows = conn.execute(
        "SELECT match_id, badge, recorded_at AS start_time"
        " FROM account_rank_history"
        " WHERE account_id = ? AND recorded_at IS NOT NULL"
        " ORDER BY recorded_at",
        (account_id,),
    ).fetchall()
    return [dict(r) for r in rows]


def last_matches(conn: sqlite3.Connection, account_id: int, limit: int = 10) -> list[dict]:
    """The account's most recent matches for the Overview card. Reads
    v_account_matches so a freshly imported account sees its latest games at once
    (from provisional summaries), each row carrying `source` so the UI can badge a
    summary-backed row as provisional and upgrade it in place once metadata lands.
    No game_mode filter: Overview shows the raw recent history across modes.

    `queue_status` is the match's own fetch_queue status (NULL when it was never
    queued), joined on match_id rather than on the discovering account, so the
    service can name a summary row's real state (service._analysis_state)."""
    rows = conn.execute(
        "SELECT mp.match_id, mp.hero_id, mp.won, mp.kills, mp.deaths, mp.assists,"
        " mp.net_worth, mp.start_time, mp.game_mode, mp.source,"
        " q.status AS queue_status"
        " FROM v_account_matches mp"
        " LEFT JOIN fetch_queue q ON q.match_id = mp.match_id"
        " WHERE mp.account_id = ?"
        " ORDER BY mp.start_time DESC, mp.match_id DESC"
        " LIMIT ?",
        (account_id, limit),
    ).fetchall()
    return [dict(r) for r in rows]


def match_core(conn: sqlite3.Connection, match_id: int) -> dict | None:
    """The match-level row for the detail view, raw_json included so the service
    can parse the roster and death feed out of it. None if no such match."""
    row = conn.execute(
        "SELECT match_id, start_time, duration_s, game_mode, winning_team,"
        " average_badge_team0, average_badge_team1, era_id, raw_json"
        " FROM matches WHERE match_id = ?",
        (match_id,),
    ).fetchone()
    return dict(row) if row else None


def match_purchases(conn: sqlite3.Connection, match_id: int,
                    player_slot: int) -> list[dict]:
    """One player's item purchases in a match, ordered by buy time. Keyed on
    player_slot, not account_id: with anonymized players a match can hold several
    account_id = 0 rows, so the slot is the only key that isolates one player's
    buys. Already filtered to real shop items at ingest, so no upgrade/ability
    rows leak in."""
    rows = conn.execute(
        "SELECT item_id, purchase_time_s, sold_time_s"
        " FROM match_item_purchases WHERE match_id = ? AND player_slot = ?"
        " ORDER BY purchase_time_s",
        (match_id, player_slot),
    ).fetchall()
    return [dict(r) for r in rows]


def match_ability_events(conn: sqlite3.Connection, match_id: int,
                         player_slot: int) -> list[dict]:
    """One player's ability points in a match, in skill-up order (point_number).
    Keyed on player_slot like match_purchases, so an anonymized account_id = 0
    row is still isolated to one player. ability_id joins the abilities reference
    table for name/icon at the service layer."""
    rows = conn.execute(
        "SELECT ability_id, point_number, game_time_s"
        " FROM ability_events WHERE match_id = ? AND player_slot = ?"
        " ORDER BY point_number",
        (match_id, player_slot),
    ).fetchall()
    return [dict(r) for r in rows]


def match_kill_trades(conn: sqlite3.Connection, match_id: int) -> list[dict]:
    """Per-(killer_slot, victim_slot) kill counts for one match, read straight
    from kill_events, as {killer_slot, victim_slot, n}. Slot-keyed, so it
    attributes kills even to anonymized opponents (account_id = 0) whose slot is
    still unique within the match. NULL-killer rows (tower/creep) are returned as
    stored; the service never looks them up, since a trade needs two players."""
    rows = conn.execute(
        "SELECT killer_slot, victim_slot, COUNT(*) AS n"
        " FROM kill_events WHERE match_id = ?"
        " GROUP BY killer_slot, victim_slot",
        (match_id,),
    ).fetchall()
    return [dict(r) for r in rows]


def account_progress_counts(conn: sqlite3.Connection, account_id: int) -> dict[str, int]:
    """The onboarding-progress counts for one account, for the polled progress
    endpoint. Every query is a single indexed COUNT -- cheap enough to poll:

    - known:    summary rows we hold (discovery materialized them). idx_ams_account_start.
    - analyzed: matches with full metadata ingested. idx_mp_account_match -- this
                is the view's source='full' count for the account, read without
                paying for the UNION.
    - prioritized_pending / backfill_pending / deferred / unavailable: this
      account's remaining queue depth by tier, keyed on discovered_for_account
      (the first discoverer; schema v18). All hit the
      idx_fetch_queue_account(status, discovered_for_account) prefix. 'pending'
      is split by priority so the fresh, user-facing tier (priority > 0) is
      distinguished from any legacy priority-0 pending rows. 'unavailable' is
      included so the UI can hint that the match salts were likely never
      submitted to deadlock-api (the ingest-coverage note)."""
    known = conn.execute(
        "SELECT COUNT(*) AS n FROM account_match_summaries WHERE account_id = ?",
        (account_id,),
    ).fetchone()["n"]
    analyzed = conn.execute(
        "SELECT COUNT(*) AS n FROM match_players WHERE account_id = ?",
        (account_id,),
    ).fetchone()["n"]
    prioritized_pending = conn.execute(
        "SELECT COUNT(*) AS n FROM fetch_queue"
        " WHERE discovered_for_account = ? AND status = 'pending' AND priority > 0",
        (account_id,),
    ).fetchone()["n"]
    backfill_pending = conn.execute(
        "SELECT COUNT(*) AS n FROM fetch_queue"
        " WHERE discovered_for_account = ? AND status = 'backfill'",
        (account_id,),
    ).fetchone()["n"]
    deferred = conn.execute(
        "SELECT COUNT(*) AS n FROM fetch_queue"
        " WHERE discovered_for_account = ? AND status = 'deferred'",
        (account_id,),
    ).fetchone()["n"]
    unavailable = conn.execute(
        "SELECT COUNT(*) AS n FROM fetch_queue"
        " WHERE discovered_for_account = ? AND status = 'unavailable'",
        (account_id,),
    ).fetchone()["n"]
    return {
        "known": known, "analyzed": analyzed,
        "prioritized_pending": prioritized_pending,
        "backfill_pending": backfill_pending, "deferred": deferred,
        "unavailable": unavailable,
    }


def account_coverage_counts(conn: sqlite3.Connection, account_id: int) -> dict:
    """The raw inputs of the coverage line: how many of the account's matches
    are analyzed, and the queue status of each one that isn't.

    - analyzed: the account's match_players rows (full metadata).
    - unanalyzed_by_status: {fetch_queue.status or None: n} over the summary
      rows that have no match_players twin (the same anti-join v_account_matches
      uses). Joined on match_id, NOT discovered_for_account: a match first found
      through another account, or queued before v18 (NULL owner), still belongs
      to this account's coverage. None = the match has no queue row at all.
    - tracked: the account is tracked, i.e. its own history is discovered. An
      untracked co-player has analyzed rows but no summaries.

    Read-only and cheap: an indexed count plus one grouped anti-join over the
    account's summaries (idx_mp_account_match serves the probe)."""
    analyzed = conn.execute(
        "SELECT COUNT(*) AS n FROM match_players WHERE account_id = ?",
        (account_id,),
    ).fetchone()["n"]
    rows = conn.execute(
        "SELECT q.status AS status, COUNT(*) AS n"
        " FROM account_match_summaries s"
        " LEFT JOIN fetch_queue q ON q.match_id = s.match_id"
        " WHERE s.account_id = ?"
        "   AND NOT EXISTS (SELECT 1 FROM match_players mp"
        "                    WHERE mp.account_id = s.account_id"
        "                      AND mp.match_id = s.match_id)"
        " GROUP BY q.status",
        (account_id,),
    ).fetchall()
    tracked = conn.execute(
        "SELECT 1 FROM tracked_accounts WHERE account_id = ?", (account_id,)
    ).fetchone() is not None
    return {
        "analyzed": analyzed,
        "unanalyzed_by_status": {r["status"]: r["n"] for r in rows},
        "tracked": tracked,
    }


def sync_info(conn: sqlite3.Connection, account_id: int) -> dict:
    """One account's sync bookkeeping, for the last-synced line and the Refresh
    gate: when discovery last completed (`last_synced_at`), when an owner last
    pressed Refresh (`refresh_requested_at`), and whether a discovery request is
    waiting in the mailbox (`requested`). An account with no sync_state row
    (untracked) reads as all-None / False. Two indexed point lookups."""
    row = conn.execute(
        "SELECT last_synced_at, refresh_requested_at FROM sync_state WHERE account_id = ?",
        (account_id,),
    ).fetchone()
    requested = conn.execute(
        "SELECT 1 FROM discovery_requests WHERE account_id = ?", (account_id,)
    ).fetchone() is not None
    return {
        "last_synced_at": row["last_synced_at"] if row else None,
        "refresh_requested_at": row["refresh_requested_at"] if row else None,
        "requested": requested,
    }


def owns_account(conn: sqlite3.Connection, user_id: int, account_id: int) -> bool:
    """Whether the user has this account linked (a user_accounts row) -- the
    ownership the Refresh write is gated on."""
    return conn.execute(
        "SELECT 1 FROM user_accounts WHERE user_id = ? AND account_id = ?",
        (user_id, account_id),
    ).fetchone() is not None


def private_owner_user_id(conn: sqlite3.Connection, account_id: int) -> int | None:
    """The user id of account_id's verified owner when they have made it private,
    else None (public, or no verified owner). Served by idx_users_steam."""
    row = conn.execute(
        "SELECT user_id FROM users WHERE steam_account_id = ? AND profile_private = 1",
        (account_id,),
    ).fetchone()
    return row["user_id"] if row else None


def profile_private_for_user(conn: sqlite3.Connection, user_id: int) -> bool | None:
    """The user's own privacy flag, or None when they have no verified Steam
    account (the seeded local user) -- there is then nothing they could hide."""
    row = conn.execute(
        "SELECT steam_account_id, profile_private FROM users WHERE user_id = ?",
        (user_id,),
    ).fetchone()
    if row is None or row["steam_account_id"] is None:
        return None
    return bool(row["profile_private"])


def set_profile_private(conn: sqlite3.Connection, user_id: int, account_id: int,
                        private: bool) -> bool:
    """Set the flag on account_id iff user_id is its verified owner (their Steam
    login is that account). Returns False, writing nothing, for anyone else --
    including a user who merely linked the account. Commits on success."""
    cur = conn.execute(
        "UPDATE users SET profile_private = ? WHERE user_id = ? AND steam_account_id = ?",
        (int(private), user_id, account_id),
    )
    if cur.rowcount == 0:
        conn.rollback()
        return False
    conn.commit()
    return True


def queue_counts(conn: sqlite3.Connection) -> dict[str, int]:
    rows = conn.execute(
        "SELECT status, COUNT(*) AS n FROM fetch_queue GROUP BY status"
    ).fetchall()
    return {r["status"]: r["n"] for r in rows}


def last_discovery_at(conn: sqlite3.Connection) -> str | None:
    row = conn.execute("SELECT MAX(last_synced_at) AS t FROM sync_state").fetchone()
    return row["t"] if row else None


def last_maintenance_at(conn: sqlite3.Connection) -> str | None:
    row = conn.execute(
        "SELECT value FROM worker_meta WHERE key = 'last_maintenance_at'"
    ).fetchone()
    return row["value"] if row else None


def pending_candidate_count(conn: sqlite3.Connection) -> int:
    return conn.execute(
        "SELECT COUNT(*) AS n FROM era_candidates WHERE status = 'pending'"
    ).fetchone()["n"]


def list_eras(conn: sqlite3.Connection) -> list[dict]:
    rows = conn.execute(
        "SELECT era_id, label, started_at FROM patch_eras ORDER BY started_at"
    ).fetchall()
    return [dict(r) for r in rows]


def list_pending_candidates(conn: sqlite3.Connection) -> list[dict]:
    rows = conn.execute(
        "SELECT candidate_id, post_url, post_title, posted_at, change_lines, score, status"
        " FROM era_candidates WHERE status = 'pending' ORDER BY posted_at DESC"
    ).fetchall()
    return [dict(r) for r in rows]


def get_candidate(conn: sqlite3.Connection, candidate_id: int) -> dict | None:
    row = conn.execute(
        "SELECT candidate_id, post_url, post_title, posted_at, status"
        " FROM era_candidates WHERE candidate_id = ?",
        (candidate_id,),
    ).fetchone()
    return dict(row) if row else None
