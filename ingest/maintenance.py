"""Loop 3: maintenance (nightly housekeeping).

- Second chances: yesterday's 'unavailable' may be fetchable today, because
  Valve's unlock throttle releases old match reports in batches. Reviving
  stale unavailables is the whole automation story for old match reports.
- Refresh global baselines (decade brackets) into a single evolving snapshot,
  staggered by era mutability (open era nightly, closed eras weekly/monthly).
  NEVER omit the date params: the analytics endpoint defaults to a trailing
  30-day window, which would silently store recent-meta numbers under an older
  era's label (api-findings contradiction 7).
- Refresh heroes/items from the assets API.
- Detect new era candidates from Steam News.
- Log a one-line summary.
"""
import json
import logging
from dataclasses import dataclass
from datetime import timedelta

from api import auth
from api.config import steam_api_key
from ingest.client import BASE_URL, archive_response, rate_limit_wait_s
from ingest.eras import detect_era_candidates
from ingest.personas import build_steam_client, refresh_personas
from ingest.util import iso_to_unix, utcnow
from tracker import rawstore
from tracker.reference import load_abilities, load_heroes, load_items, load_ranks

log = logging.getLogger(__name__)

REQUEUE_WINDOW_S = 24 * 3600
ALL_TIME_ERA_ID = 0           # sentinel: NULL breaks SQLite composite-PK dedup

# The exact last_error the drain loop stamps on a not-yet-parsed match that aged
# out of the patient deferral path (drain._handle_not_parsed). Shared here so the
# nightly revive can EXCLUDE these rows and the string can't drift between the
# writer (drain) and the reader (revive).
GAVE_UP_ERROR = "not parsed (gave up)"

# Gapless decade brackets tiling 0..116 (12). Each baseline call fetches one
# bracket; the query layer (api/queries.py) re-sums the brackets a scope
# contains. Decades are the FINEST CLEAN partition the analytics badge filter
# supports: narrower brackets drop matches whose fractional team-average badge
# falls in the gaps between integer edges (gate spike 09 + width sweep 11 ->
# api-findings finding 6; width-5 already leaks ~4%, width-1 ~15%). Must stay
# aligned with api.scope.snap_badge_range, which snaps a requested range to these
# same decade edges so containment never splits one.
DECADE_BRACKETS = [(0, 9)] + [(t * 10, t * 10 + 9) for t in range(1, 11)] + [(110, 116)]

# Staggered-refresh cadence (cache-by-mutability): the open era changes every
# night, a recently-closed era barely changes (only late-arriving matches), an
# old closed era and the all-time sentinel are effectively immutable. Re-fetching
# every era's brackets nightly is wasteful, so we pull rarely-changing eras
# rarely. These are the staleness thresholds.
DAY_S = 24 * 3600
WEEKLY_S = 7 * DAY_S
MONTHLY_S = 30 * DAY_S
RECENTLY_CLOSED_S = 30 * DAY_S    # a closed era younger than this refreshes weekly
MONTHLY_REVIVE_S = 30 * DAY_S     # how often the gave-up second chance runs

COUNTER_ENDPOINT = "hero-counter-stats"
ITEM_ENDPOINT = "item-stats"
HERO_ENDPOINT = "hero-stats"
# Backoff for a single failed baseline call. Starts at an hour, not minutes: the
# API times out on these heavy queries, and stale baselines aren't urgent.
BASELINE_RETRY_BASE_S = 3600
BASELINE_RETRY_CAP_S = DAY_S
# Pause after a 429 that doesn't say how long to wait: the API's quota window.
BASELINE_RATE_LIMIT_PAUSE_S = 3600


class BaselineRateLimited(Exception):
    """A baseline call got a 429. Not that call's failure but a stop signal for the
    whole pass: the quota is shared with match-history, so pushing on would block
    discovery of new matches."""


def revive_unavailable(conn, *, now=utcnow) -> int:
    """Re-queue 'unavailable' matches whose last attempt is older than 24h.

    EXCLUDES 'not parsed (gave up)' rows: those aged out of the patient deferral
    path, and re-queueing them nightly burns one API call each per night forever
    (their stale deferred_since instantly flips them back to unavailable). They
    get a real second chance from the monthly revive_gave_up pass instead.
    COALESCE because `last_error != x` is NULL for rows with no error, which would
    silently drop every ordinary unavailable (whose last_error is NULL)."""
    cutoff = (now() - timedelta(seconds=REQUEUE_WINDOW_S)).isoformat()
    cursor = conn.execute(
        "UPDATE fetch_queue SET status = 'pending', attempts = 0, next_retry_at = NULL"
        " WHERE status = 'unavailable' AND last_attempt_at < ?"
        "   AND COALESCE(last_error, '') != ?",
        (cutoff, GAVE_UP_ERROR),
    )
    conn.commit()
    if cursor.rowcount:
        log.info("maintenance: revived %d unavailable match(es)", cursor.rowcount)
    return cursor.rowcount


def revive_gave_up(conn, *, now=utcnow) -> int:
    """Monthly second chance for 'not parsed (gave up)' matches. Runs at most once
    per MONTHLY_REVIVE_S (tracked in worker_meta), because a fully reset gave-up
    match costs a fresh discovery+drain attempt and most are permanently dead.

    Resets deferred_since to NULL along with status/attempts/last_error -- that's
    the whole point: the stale deferred_since is what instantly flipped a naively
    revived row back to unavailable, so clearing it lets a genuinely recovered old
    match restart the patient clock cleanly. Returns rows reset (0 when not due)."""
    row = conn.execute(
        "SELECT value FROM worker_meta WHERE key = 'last_gave_up_revive_at'"
    ).fetchone()
    now_iso = now().isoformat()
    if row is not None:
        due_at = (now() - timedelta(seconds=MONTHLY_REVIVE_S)).isoformat()
        if row["value"] >= due_at:
            return 0  # ran within the last MONTHLY_REVIVE_S: not due yet

    cursor = conn.execute(
        "UPDATE fetch_queue"
        " SET status = 'pending', attempts = 0, next_retry_at = NULL,"
        "     deferred_since = NULL, last_error = NULL"
        " WHERE status = 'unavailable' AND last_error = ?",
        (GAVE_UP_ERROR,),
    )
    conn.execute(
        "INSERT INTO worker_meta(key, value) VALUES('last_gave_up_revive_at', ?)"
        " ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (now_iso,),
    )
    conn.commit()
    if cursor.rowcount:
        log.info("maintenance: monthly pass revived %d gave-up match(es)", cursor.rowcount)
    return cursor.rowcount


@dataclass(frozen=True)
class EraSpan:
    """One baseline time window. is_open marks the live era (ends at now, so it
    refreshes every run); closed_at is the unix time the era ended (the next
    era's start), None for the open era and the all-time sentinel."""
    era_id: int
    min_unix: int
    max_unix: int
    is_open: bool
    closed_at: int | None


def _era_spans(conn, now_unix: int) -> list[EraSpan]:
    """One EraSpan per patch era (each bounded by the next era's start; the last
    one is open and ends at now), plus the all-time sentinel span."""
    eras = conn.execute(
        "SELECT era_id, started_at FROM patch_eras ORDER BY started_at"
    ).fetchall()
    spans = []
    for i, era in enumerate(eras):
        min_unix = iso_to_unix(era["started_at"])
        is_open = i + 1 == len(eras)
        if is_open:
            spans.append(EraSpan(era["era_id"], min_unix, now_unix, True, None))
        else:
            closed_at = iso_to_unix(eras[i + 1]["started_at"])
            spans.append(EraSpan(era["era_id"], min_unix, closed_at, False, closed_at))
    spans.append(EraSpan(ALL_TIME_ERA_ID, 0, now_unix, False, None))
    return spans


def _refresh_due(span: EraSpan, now_unix: int, last_refreshed_at: str | None) -> bool:
    """Whether a span's baselines are stale enough to re-fetch (see the cadence
    constants). Never-fetched spans are always due, which is what makes the first
    per-badge run rebuild every era.

    The open era is due NIGHTLY (>= DAY_S), not unconditionally: the daemon now
    re-checks due-ness on every idle pass (chunked refresh), and an always-due
    open era would re-fetch its ~37 calls continuously whenever the queue is
    empty. Under the old once-nightly caller the two rules were equivalent."""
    if last_refreshed_at is None:
        return True
    age_s = now_unix - iso_to_unix(last_refreshed_at)
    if span.is_open:
        return age_s >= DAY_S
    if span.era_id == ALL_TIME_ERA_ID:
        return age_s >= MONTHLY_S
    recently_closed = span.closed_at is not None and now_unix - span.closed_at <= RECENTLY_CLOSED_S
    return age_s >= (WEEKLY_S if recently_closed else MONTHLY_S)


def _counter_url(min_unix: int, max_unix: int, badge_min: int, badge_max: int,
                 same_lane: bool = False) -> str:
    # game_mode=normal: the analytics endpoints take the STRING variant
    # (normal/street_brawl/...), NOT the numeric 1 that match metadata uses --
    # game_mode=1 returns HTTP 400 "unknown variant `1`" (api-findings
    # contradiction 8). Normal keeps baselines comparable to personal stats;
    # Street Brawl must never be lumped in.
    #
    # same_lane_filter=true restricts to lane-opponent pairs, giving the
    # laning-phase baseline the in-lane view compares against. ALWAYS send it: the
    # API defaults to true, so leaving it out does not mean "all matchups".
    return (
        f"{BASE_URL}/v1/analytics/hero-counter-stats"
        f"?min_unix_timestamp={min_unix}&max_unix_timestamp={max_unix}"
        f"&min_average_badge={badge_min}&max_average_badge={badge_max}"
        f"&game_mode=normal"
        f"&same_lane_filter={'true' if same_lane else 'false'}"
    )


def _item_stats_url(min_unix: int, max_unix: int, badge_min: int, badge_max: int) -> str:
    # bucket=hero returns per-hero-per-item rows in one call; the `bucket`
    # field carries the hero_id (api-findings, verified 2026-06-13). bucket=hero
    # honors min/max_average_badge (gate spike 08), so we bracket it too.
    # game_mode=normal (string variant) for the same reason as _counter_url.
    return (
        f"{BASE_URL}/v1/analytics/item-stats"
        f"?bucket=hero&min_unix_timestamp={min_unix}&max_unix_timestamp={max_unix}"
        f"&min_average_badge={badge_min}&max_average_badge={badge_max}"
        f"&game_mode=normal"
    )


def _hero_stats_url(min_unix: int, max_unix: int) -> str:
    # bucket=avg_badge returns every badge in one call, so no badge filter: the rows
    # are summed into decade brackets, which matches the filtered calls exactly
    # (spike 16, api-findings "Hero totals").
    return (
        f"{BASE_URL}/v1/analytics/hero-stats"
        f"?bucket=avg_badge&min_unix_timestamp={min_unix}&max_unix_timestamp={max_unix}"
        f"&game_mode=normal"
    )


def _last_refreshed_by_era(conn) -> dict[int, str]:
    """era_id -> ISO timestamp of its last real fetch (baseline_refresh_state)."""
    return {r["era_id"]: r["last_refreshed_at"]
            for r in conn.execute(
                "SELECT era_id, last_refreshed_at FROM baseline_refresh_state")}


def _latest_snapshot_id(conn) -> int | None:
    row = conn.execute("SELECT MAX(snapshot_id) AS s FROM baseline_snapshots").fetchone()
    return row["s"] if row else None


def refresh_baselines(conn, client, *, now=utcnow, max_spans: int | None = None) -> int:
    """Refresh global baselines into a SINGLE evolving snapshot, staggered by era
    mutability. Each run re-fetches only the eras that are due (the open era
    nightly; closed eras weekly/monthly; the all-time sentinel monthly) and
    replaces just those eras' rows in place (bracket by bracket, on success), so
    the latest snapshot stays complete for the read layer (which reads
    MAX(snapshot_id)). Baselines are
    decade-bracketed and Normal-only (game_mode=normal) so they line up with
    personal stats.

    max_spans caps how many due spans one call refreshes (the daemon passes 1 so
    baselines fill in one span per IDLE pass, never ahead of drain work); None
    means all due spans (the run-once / nightly shape). Chunked runs are
    resumable by construction: baseline_refresh_state records each era as it
    lands, so the next call picks up the next still-due span. Returns the number
    of spans refreshed (0 = nothing was due, or a 429 has baselines paused). A 429
    mid-span leaves that era due, so it restarts once the pause is over."""
    if _baselines_paused(conn, now=now):
        return 0
    fetched_at = now().isoformat()
    now_unix = iso_to_unix(fetched_at)

    refreshed = _last_refreshed_by_era(conn)
    due = []
    for span in _era_spans(conn, now_unix):
        if _refresh_due(span, now_unix, refreshed.get(span.era_id)):
            due.append(span)
        else:
            # debug, not info: the daemon runs this check every idle pass.
            log.debug("baselines: era %s not due yet, skipping", span.era_id)
    if max_spans is not None:
        due = due[:max_spans]
    if not due:
        return 0

    # First staggered run (no refresh state yet): start a fresh snapshot, and
    # because the state is empty every era is due, so this run (or the chunked
    # runs that follow it) rebuilds them all. Later runs evolve that same
    # snapshot, replacing only the due eras.
    snapshot_id = _latest_snapshot_id(conn) if refreshed else None
    if snapshot_id is None:
        cursor = conn.execute(
            "INSERT INTO baseline_snapshots(fetched_at, notes) VALUES (?, ?)",
            (fetched_at, "staggered baselines"),
        )
        snapshot_id = cursor.lastrowid
        conn.commit()   # never hold the write lock into client.get()

    for done, span in enumerate(due):
        # Failed calls keep their old rows and are retried individually, so the era
        # still counts as refreshed (see retry_failed_baselines).
        calls = _span_calls(span)
        try:
            succeeded = sum(_fetch_baseline(conn, client, snapshot_id, call, now=now)
                            for call in calls)
        except BaselineRateLimited:
            return done
        conn.execute(
            "INSERT INTO baseline_refresh_state(era_id, last_refreshed_at) VALUES (?, ?)"
            " ON CONFLICT(era_id) DO UPDATE SET last_refreshed_at = excluded.last_refreshed_at",
            (span.era_id, fetched_at),
        )
        conn.commit()   # commit per era so a mid-run failure keeps finished eras
        log.info("baselines: era %s refreshed into snapshot %d (%d/%d calls succeeded)",
                 span.era_id, snapshot_id, succeeded, len(calls))
    return len(due)


def _parse_baseline_rows(body: str, url: str) -> list | None:
    """Parse an analytics response body into a list of rows, or None if the 200
    carries no usable JSON list. HTTP 200 only says the request succeeded: the
    analytics endpoints sometimes answer 200 with an empty or truncated body.
    None (a failed call, retry later) is distinct from [] (a valid "no data")."""
    if not body or not body.strip():
        log.warning("baselines: empty 200 body from %s; will retry", url)
        return None
    try:
        rows = json.loads(body)
    except json.JSONDecodeError as exc:
        log.warning("baselines: malformed 200 body from %s (%s); will retry", url, exc)
        return None
    if not isinstance(rows, list):
        log.warning("baselines: non-list 200 body from %s; will retry", url)
        return None
    return rows


@dataclass(frozen=True)
class BaselineCall:
    """One analytics request within an era span, and the unit of retry. The
    fields besides the span are the key of a baseline_fetch_failures row."""
    span: EraSpan
    endpoint: str
    badge_min: int   # always 0 for hero-stats, whose one call covers every bracket
    same_lane: int   # 0/1; always 0 for item-stats and hero-stats

    @property
    def badge_max(self) -> int:
        return dict(DECADE_BRACKETS)[self.badge_min]

    @property
    def url(self) -> str:
        if self.endpoint == HERO_ENDPOINT:
            return _hero_stats_url(self.span.min_unix, self.span.max_unix)
        window = (self.span.min_unix, self.span.max_unix, self.badge_min, self.badge_max)
        if self.endpoint == ITEM_ENDPOINT:
            return _item_stats_url(*window)
        return _counter_url(*window, same_lane=bool(self.same_lane))

    @property
    def failure_key(self) -> tuple:
        return (self.span.era_id, self.endpoint, self.badge_min, self.same_lane)


def _span_calls(span: EraSpan) -> list[BaselineCall]:
    """Every call one era span needs: per decade bracket, matchups overall
    (same_lane=0), matchups between lane opponents only (same_lane=1, the in-lane
    view's baseline), and items. Then one call for hero totals in all brackets."""
    bracketed = [BaselineCall(span, endpoint, badge_min, same_lane)
                 for badge_min, _badge_max in DECADE_BRACKETS
                 for endpoint, same_lane in ((COUNTER_ENDPOINT, 0), (COUNTER_ENDPOINT, 1),
                                             (ITEM_ENDPOINT, 0))]
    return bracketed + [BaselineCall(span, HERO_ENDPOINT, 0, 0)]


def _fetch_baseline(conn, client, snapshot_id: int, call: BaselineCall, *, now) -> bool:
    """Make one baseline call and, only if it succeeds, swap its bracket's rows.
    A failed call leaves the previous rows readable and schedules a retry.
    Returns whether it succeeded; raises BaselineRateLimited on a 429."""
    status, headers, body = client.get(call.url)
    fetched_at = now().isoformat()
    archive_response(conn, call.url, status, body, fetched_at)
    if status == 429:
        _pause_baselines(conn, rate_limit_wait_s(headers, body,
                                                 default=BASELINE_RATE_LIMIT_PAUSE_S), now=now)
        raise BaselineRateLimited
    if status == 200:
        rows = _parse_baseline_rows(body, call.url)
    else:
        rows = None
        log.warning("baselines: %s HTTP %s for era %s badge %d-%d same_lane=%d; will retry",
                    call.endpoint, status, call.span.era_id,
                    call.badge_min, call.badge_max, call.same_lane)

    if rows is None:
        _record_failure(conn, call, now=now)
    else:
        _replace_rows(conn, snapshot_id, call, rows, fetched_at)
        conn.execute(
            "DELETE FROM baseline_fetch_failures"
            " WHERE era_id = ? AND endpoint = ? AND badge_min = ? AND same_lane = ?",
            call.failure_key,
        )
    # One transaction per call, closed before the next client.get(): an open one
    # would hold SQLite's single write lock through the rate-limited wait (5 s+,
    # longer than the busy_timeout) and fail every API write in the meantime.
    conn.commit()
    return rows is not None


def _replace_rows(conn, snapshot_id: int, call: BaselineCall, rows: list,
                  fetched_at: str) -> None:
    """Swap one bracket's rows (every bracket's, for hero totals) for freshly fetched
    ones. The caller commits, so readers see either the old rows or the new ones,
    never a gap."""
    if call.endpoint == HERO_ENDPOINT:
        _replace_hero_totals(conn, snapshot_id, call.span.era_id, rows, fetched_at)
        return
    era_id, badge_min, badge_max = call.span.era_id, call.badge_min, call.badge_max
    if call.endpoint == ITEM_ENDPOINT:
        conn.execute(
            "DELETE FROM baseline_hero_item_stats"
            " WHERE snapshot_id = ? AND era_id = ? AND badge_min = ?",
            (snapshot_id, era_id, badge_min),
        )
        conn.executemany(
            "INSERT INTO baseline_hero_item_stats"
            " (snapshot_id, hero_id, item_id, era_id, badge_min, badge_max,"
            "  wins, matches, avg_purchase_s, fetched_at)"
            " VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            # item-stats?bucket=hero: the `bucket` field is the hero_id.
            [(snapshot_id, r["bucket"], r["item_id"], era_id, badge_min, badge_max,
              r["wins"], r["matches"], r.get("avg_buy_time_s"), fetched_at)
             for r in rows],
        )
    else:
        conn.execute(
            "DELETE FROM baseline_hero_matchups"
            " WHERE snapshot_id = ? AND era_id = ? AND badge_min = ? AND same_lane = ?",
            (snapshot_id, era_id, badge_min, call.same_lane),
        )
        conn.executemany(
            "INSERT INTO baseline_hero_matchups"
            " (snapshot_id, hero_id, enemy_hero_id, era_id, badge_min, badge_max,"
            "  same_lane, wins, matches, fetched_at)"
            " VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            [(snapshot_id, r["hero_id"], r["enemy_hero_id"], era_id, badge_min, badge_max,
              call.same_lane, r["wins"], r["matches_played"], fetched_at)
             for r in rows],
        )


def _replace_hero_totals(conn, snapshot_id: int, era_id: int, rows: list,
                         fetched_at: str) -> None:
    """Sum per-badge hero rows into the decade brackets and swap the era's totals."""
    totals: dict[tuple, list[int]] = {}
    for r in rows:
        # The `bucket` field is the badge. DECADE_BRACKETS tiles 0..116.
        bracket = next(b for b in DECADE_BRACKETS if b[0] <= r["bucket"] <= b[1])
        total = totals.setdefault((r["hero_id"], *bracket), [0, 0])
        total[0] += r["wins"]
        total[1] += r["matches"]
    conn.execute("DELETE FROM baseline_hero_totals WHERE snapshot_id = ? AND era_id = ?",
                 (snapshot_id, era_id))
    conn.executemany(
        "INSERT INTO baseline_hero_totals"
        " (snapshot_id, hero_id, era_id, badge_min, badge_max, wins, matches, fetched_at)"
        " VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        [(snapshot_id, hero_id, era_id, badge_min, badge_max, wins, matches, fetched_at)
         for (hero_id, badge_min, badge_max), (wins, matches) in totals.items()],
    )


def _pause_baselines(conn, wait_s: float, *, now) -> None:
    """Stop all baseline calls for wait_s. Stored in the database so a restart
    can't resume hammering an exhausted quota."""
    until = (now() + timedelta(seconds=wait_s)).isoformat()
    conn.execute(
        "INSERT INTO worker_meta(key, value) VALUES('baselines_paused_until', ?)"
        " ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (until,),
    )
    conn.commit()
    log.warning("baselines: HTTP 429, pausing baseline calls until %s", until)


def _baselines_paused(conn, *, now) -> bool:
    row = conn.execute(
        "SELECT value FROM worker_meta WHERE key = 'baselines_paused_until'").fetchone()
    return row is not None and now().isoformat() < row["value"]


def _record_failure(conn, call: BaselineCall, *, now) -> None:
    """Schedule a retry with exponential backoff: each consecutive failure doubles
    the wait, up to a cap, so a query the server can't finish isn't hammered."""
    row = conn.execute(
        "SELECT attempts FROM baseline_fetch_failures"
        " WHERE era_id = ? AND endpoint = ? AND badge_min = ? AND same_lane = ?",
        call.failure_key,
    ).fetchone()
    attempts = (row["attempts"] if row else 0) + 1
    delay_s = min(BASELINE_RETRY_BASE_S * 2 ** (attempts - 1), BASELINE_RETRY_CAP_S)
    conn.execute(
        "INSERT OR REPLACE INTO baseline_fetch_failures"
        " (era_id, endpoint, badge_min, same_lane, attempts, next_retry_at)"
        " VALUES (?, ?, ?, ?, ?, ?)",
        (*call.failure_key, attempts, (now() + timedelta(seconds=delay_s)).isoformat()),
    )


def retry_failed_baselines(conn, client, *, now=utcnow, max_calls: int | None = None) -> int:
    """Re-fetch the individual baseline calls that failed and whose backoff has
    elapsed, at most max_calls of them. Returns the number of calls made (0 =
    nothing was due, or a 429 has baselines paused)."""
    if _baselines_paused(conn, now=now):
        return 0
    snapshot_id = _latest_snapshot_id(conn)
    if snapshot_id is None:
        return 0
    # Re-seeding patch_eras hands out new era ids; failures for old ones are moot.
    conn.execute(
        "DELETE FROM baseline_fetch_failures"
        " WHERE era_id != ? AND era_id NOT IN (SELECT era_id FROM patch_eras)",
        (ALL_TIME_ERA_ID,),
    )
    conn.commit()

    due = conn.execute(
        "SELECT era_id, endpoint, badge_min, same_lane FROM baseline_fetch_failures"
        " WHERE next_retry_at <= ? ORDER BY next_retry_at, era_id, badge_min LIMIT ?",
        (now().isoformat(), -1 if max_calls is None else max_calls),   # -1 = no limit
    ).fetchall()
    spans = {span.era_id: span for span in _era_spans(conn, int(now().timestamp()))}
    recovered = attempted = 0
    for row in due:
        call = BaselineCall(spans[row["era_id"]], row["endpoint"],
                            row["badge_min"], row["same_lane"])
        try:
            succeeded = _fetch_baseline(conn, client, snapshot_id, call, now=now)
        except BaselineRateLimited:
            break
        attempted += 1
        if succeeded:
            recovered += 1
            # The API's baseline cache watches this stamp (queries.baseline_version).
            # last_refreshed_at must not move: it drives the whole era's cadence.
            conn.execute(
                "INSERT INTO worker_meta(key, value) VALUES('last_baseline_retry_at', ?)"
                " ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                (now().isoformat(),),
            )
            conn.commit()
    if attempted:
        log.info("baselines: retried %d failed call(s), %d recovered", attempted, recovered)
    return attempted


def refresh_assets(conn, client, *, now=utcnow) -> None:
    """Reload heroes, items, abilities and ranks from the assets API (archive raw
    first). The /v1/assets/items response feeds BOTH load_items (type=="upgrade")
    and load_abilities (type=="ability"), so one fetch populates both tables -- no
    extra request."""
    fetched_at = now().isoformat()
    for path, loaders in (("/v1/assets/heroes", (load_heroes,)),
                          ("/v1/assets/items", (load_items, load_abilities)),
                          ("/v1/assets/ranks", (load_ranks,))):
        url = f"{BASE_URL}{path}"
        status, _headers, body = client.get(url)
        archive_response(conn, url, status, body, fetched_at)
        if status == 200:
            parsed = json.loads(body)
            for loader in loaders:
                loader(conn, parsed, fetched_at)
        else:
            log.warning("assets: %s HTTP %s", path, status)


# ── One-time archive housekeeping (CLI-triggered, not on the nightly schedule) ──
#
# These converge a legacy database onto the deduplicated + compressed archive
# layout. They are one-shot by design: after the drain-loop change a successful
# metadata 200 is never duplicated into raw_api_responses again, and a compressed
# raw_json never reverts to text -- so wiring them into the nightly job would be a
# permanent no-op scan. Both are idempotent (a second run does nothing) and batch
# their writes so the single SQLite writer lock never starves the API.

def prune_metadata_archive(conn, *, batch_size: int = 500) -> int:
    """Delete redundant raw_api_responses rows: a successful (200) match-metadata
    body whose match is stored with a non-empty raw_json (THE archive now). Batched
    ~500 rows per transaction so a big prune can't hold the writer lock for long.

    Safety: the EXISTS predicate matches a row ONLY to a stored match with a
    non-empty raw_json, so an empty-200 body or a never-ingested match's body is
    never deleted -- the recovery path (reprocess-archive's raw_api_responses
    fallback) keeps everything it still needs. Idempotent: once the duplicates are
    gone, no row matches and a re-run removes 0. Returns rows removed."""
    prefix = f"{BASE_URL}/v1/matches/"
    total = 0
    while True:
        ids = [r["id"] for r in conn.execute(
            "SELECT r.id FROM raw_api_responses r"
            " WHERE r.status_code = 200 AND r.url LIKE '%/v1/matches/%/metadata'"
            "   AND EXISTS (SELECT 1 FROM matches m"
            "               WHERE r.url = ? || m.match_id || '/metadata'"
            "                 AND m.raw_json IS NOT NULL AND length(m.raw_json) > 0)"
            " LIMIT ?",
            (prefix, batch_size),
        ).fetchall()]
        if not ids:
            break
        placeholders = ",".join("?" for _ in ids)
        conn.execute(
            f"DELETE FROM raw_api_responses WHERE id IN ({placeholders})", ids)
        conn.commit()   # commit per batch: release the writer lock between chunks
        total += len(ids)
    if total:
        log.info("prune-archive: removed %d duplicate metadata body(ies)", total)
    return total


def compress_legacy_raw_json(conn, *, batch_size: int = 500) -> int:
    """Compress any matches.raw_json still stored as uncompressed TEXT (rows written
    before compression landed). Detected with typeof(raw_json) = 'text' -- a
    compressed body is a BLOB, so converted rows drop out of the next batch and the
    loop terminates. Batched per transaction to keep the writer lock short; a
    re-run finds no text rows and returns 0. Returns rows compressed."""
    total = 0
    while True:
        rows = conn.execute(
            "SELECT match_id, raw_json FROM matches"
            " WHERE typeof(raw_json) = 'text' LIMIT ?",
            (batch_size,),
        ).fetchall()
        if not rows:
            break
        for r in rows:
            conn.execute(
                "UPDATE matches SET raw_json = ? WHERE match_id = ?",
                (rawstore.dump(r["raw_json"]), r["match_id"]),
            )
        conn.commit()   # commit per batch: release the writer lock between chunks
        total += len(rows)
    if total:
        log.info("compress-raw-json: compressed %d legacy raw_json row(s)", total)
    return total


def _queue_counts(conn) -> dict[str, int]:
    rows = conn.execute(
        "SELECT status, COUNT(*) AS n FROM fetch_queue GROUP BY status"
    ).fetchall()
    return {r["status"]: r["n"] for r in rows}


def run_fast_maintenance(conn, client, *, now=utcnow) -> dict:
    """The nightly job MINUS the baseline refresh: revive passes, assets,
    personas, era candidates, the summary log line, and the last_maintenance_at
    stamp. Split out so the daemon can run this cheap part on schedule while the
    ~480-call baseline refresh fills in incrementally during idle passes (see
    ingest/runner.py) instead of blocking a first boot's draining for an hour.
    Returns the summary dict."""
    revived = revive_unavailable(conn, now=now)
    revived_gave_up = revive_gave_up(conn, now=now)
    expired_sessions = auth.delete_expired_sessions(conn, now=now)
    refresh_assets(conn, client, now=now)
    # Personas ride their OWN client/token bucket (separate budget). Gate on the
    # key so contributors without one build no throwaway client and skip cleanly.
    personas = 0
    if steam_api_key():
        personas = refresh_personas(conn, build_steam_client(), now=now)
    candidates = detect_era_candidates(conn, client, now=now)

    counts = _queue_counts(conn)
    # Deferred and backfill rows are deliberately NOT part of queue depth: they
    # are deprioritized background work, not a fresh backlog a user waits on.
    queue_depth = counts.get("pending", 0) + counts.get("failed", 0)
    conn.execute(
        "INSERT INTO worker_meta(key, value) VALUES('last_maintenance_at', ?)"
        " ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (now().isoformat(),),
    )
    conn.commit()

    summary = {
        "revived": revived,
        "revived_gave_up": revived_gave_up,
        "expired_sessions": expired_sessions,
        "candidates": candidates,
        "personas": personas,
        "queue": counts,
        "queue_depth": queue_depth,
    }
    log.info(
        "maintenance summary: fetched %d, failed %d, backfill %d, deferred %d, "
        "unavailable %d, queue depth %d, revived %d (+%d gave-up), "
        "new era candidates %d, personas %d, expired sessions %d",
        counts.get("fetched", 0), counts.get("failed", 0), counts.get("backfill", 0),
        counts.get("deferred", 0), counts.get("unavailable", 0), queue_depth,
        revived, revived_gave_up, candidates, personas, expired_sessions,
    )
    return summary
