"""Failed baseline calls (HTTP 5xx, empty or malformed bodies): the old rows
survive, the failure is recorded, and only the failed call is retried later."""
from datetime import datetime, timezone

import pytest

from api import queries
from ingest import runner
from ingest.client import rate_limit_wait_s
from ingest.maintenance import (
    BASELINE_RETRY_BASE_S,
    BASELINE_RETRY_CAP_S,
    DAY_S,
    DECADE_BRACKETS,
    refresh_baselines,
    retry_failed_baselines,
)
from tests.fakes import FakeClient, FakeSleep, ManualNow, ok
from tracker.db import connect
from tracker.migrate import _STEPS, migrate

NOW = datetime(2026, 6, 11, 12, 0, 0, tzinfo=timezone.utc)
GATEWAY_TIMEOUT = (504, {}, "error code: 504")


def counter_rows(wins: int = 5):
    return [{"hero_id": 1, "enemy_hero_id": 2, "wins": wins, "matches_played": 10}]


def item_rows(wins: int = 5):
    return [{"bucket": 1, "item_id": 7, "wins": wins, "matches": 10, "avg_buy_time_s": 300}]


def client_with(item_response, *, counter_response=None) -> FakeClient:
    """Item calls for badge 50-59 get item_response; every other call succeeds."""
    client = FakeClient()
    client.add("hero-counter-stats", counter_response or ok(counter_rows()))
    client.add("min_average_badge=50", item_response)
    client.add("item-stats", ok(item_rows()))
    client.add("hero-stats", ok([]))
    return client


@pytest.fixture
def one_era(db):
    """A single open era, so spans are just that era plus the all-time sentinel."""
    db.execute("DELETE FROM patch_eras")
    db.execute("INSERT INTO patch_eras(label, started_at)"
               " VALUES ('jun', '2026-06-01T00:00:00+00:00')")
    db.commit()
    return db.execute("SELECT era_id FROM patch_eras").fetchone()["era_id"]


def failures(db):
    return db.execute("SELECT * FROM baseline_fetch_failures ORDER BY era_id").fetchall()


def item_wins(db, era_id, badge_min=50):
    return [r["wins"] for r in db.execute(
        "SELECT wins FROM baseline_hero_item_stats WHERE era_id = ? AND badge_min = ?",
        (era_id, badge_min))]


@pytest.mark.parametrize("bad", [
    GATEWAY_TIMEOUT, (200, {}, ""), (200, {}, "not json"),
    (200, {}, '{"error": "x"}'),
])
def test_failed_call_keeps_old_rows_and_is_recorded(db, one_era, bad):
    now = ManualNow(NOW)
    refresh_baselines(db, client_with(ok(item_rows(5))), now=now)
    now.advance(DAY_S)

    refresh_baselines(db, client_with(bad), now=now)   # only the open era is due

    assert item_wins(db, one_era) == [5]
    [failure] = failures(db)
    assert (failure["era_id"], failure["endpoint"], failure["badge_min"],
            failure["same_lane"], failure["attempts"]) == (one_era, "item-stats", 50, 0, 1)


def test_success_replaces_old_rows_and_valid_empty_list_clears_them(db, one_era):
    now = ManualNow(NOW)
    refresh_baselines(db, client_with(ok(item_rows(5))), now=now)
    now.advance(DAY_S)
    refresh_baselines(db, client_with(ok(item_rows(9))), now=now)
    assert item_wins(db, one_era) == [9]

    now.advance(DAY_S)
    refresh_baselines(db, client_with(ok([])), now=now)
    assert item_wins(db, one_era) == []      # "no data" is an answer, not a failure
    assert failures(db) == []


def test_retry_fetches_only_failed_calls_once_due(db, one_era):
    now = ManualNow(NOW)
    refresh_baselines(db, client_with(GATEWAY_TIMEOUT), now=now)
    assert len(failures(db)) == 2             # the era and the all-time span
    client = client_with(ok(item_rows(8)))

    assert retry_failed_baselines(db, client, now=now) == 0
    assert client.calls == []                 # still backing off

    now.advance(BASELINE_RETRY_BASE_S)
    assert retry_failed_baselines(db, client, now=now) == 2
    assert len(client.calls) == 2
    assert all("item-stats" in u and "min_average_badge=50&max_average_badge=59" in u
               for u in client.calls)
    assert item_wins(db, one_era) == [8]
    assert failures(db) == []


def test_repeated_failures_back_off_up_to_the_cap(db, one_era):
    now = ManualNow(NOW)
    client = client_with(GATEWAY_TIMEOUT)
    refresh_baselines(db, client, now=now)

    delays = []
    for _ in range(7):
        next_retry = datetime.fromisoformat(failures(db)[0]["next_retry_at"])
        delays.append((next_retry - now()).total_seconds())
        now.t = next_retry
        retry_failed_baselines(db, client, now=now)

    assert delays[:3] == [BASELINE_RETRY_BASE_S * n for n in (1, 2, 4)]
    assert delays[-1] == BASELINE_RETRY_CAP_S


def test_retry_respects_max_calls(db, one_era):
    now = ManualNow(NOW)
    refresh_baselines(db, client_with(GATEWAY_TIMEOUT), now=now)
    now.advance(BASELINE_RETRY_BASE_S)

    assert retry_failed_baselines(db, client_with(ok(item_rows())), now=now, max_calls=1) == 1
    assert len(failures(db)) == 1


# ── A 429 stops the whole pass (the quota is shared with match-history) ──────

# Real body shape (archived 2026-12-23).
QUOTA_EXHAUSTED = (429, {}, '{"status":429,"error":{"type":"IP","quota":{"limit":65000,'
                            '"period":3600},"requests":66071,"remaining":0,'
                            '"next_request_in":1539}}')


def test_429_stops_refresh_until_the_server_says_so(db, one_era):
    now = ManualNow(NOW)
    refresh_baselines(db, client_with(ok(item_rows(5))), now=now)
    now.advance(DAY_S)
    limited = client_with(QUOTA_EXHAUSTED)

    assert refresh_baselines(db, limited, now=now) == 0
    assert "min_average_badge=50" in limited.calls[-1]    # nothing after the 429
    assert item_wins(db, one_era) == [5]                   # old rows kept
    assert failures(db) == []                              # not that call's fault

    healthy = client_with(ok(item_rows(9)))
    now.advance(1538)
    assert refresh_baselines(db, healthy, now=now) == 0
    assert healthy.calls == []
    now.advance(1)
    assert refresh_baselines(db, healthy, now=now) == 1    # the era stayed due
    assert item_wins(db, one_era) == [9]


def test_429_stops_retries_without_counting_an_attempt(db, one_era):
    now = ManualNow(NOW)
    refresh_baselines(db, client_with(GATEWAY_TIMEOUT), now=now)
    now.advance(BASELINE_RETRY_BASE_S)
    limited = client_with(QUOTA_EXHAUSTED)

    assert retry_failed_baselines(db, limited, now=now) == 0
    assert len(limited.calls) == 1
    assert [f["attempts"] for f in failures(db)] == [1, 1]
    assert retry_failed_baselines(db, limited, now=now) == 0
    assert len(limited.calls) == 1                         # paused


@pytest.mark.parametrize("headers, body, expected", [
    ({"Retry-After": "120"}, QUOTA_EXHAUSTED[2], 120),
    ({}, QUOTA_EXHAUSTED[2], 1539),
    ({}, "", 7), ({}, "[]", 7), ({"Retry-After": "soon"}, "{}", 7),
])
def test_rate_limit_wait(headers, body, expected):
    assert rate_limit_wait_s(headers, body, default=7) == expected


def test_same_lane_failure_is_tracked_separately(db, one_era):
    now = ManualNow(NOW)
    client = FakeClient()
    client.add("same_lane_filter=true", GATEWAY_TIMEOUT)
    client.add("hero-counter-stats", ok(counter_rows()))
    client.add("item-stats", ok(item_rows()))
    client.add("hero-stats", ok([]))
    refresh_baselines(db, client, now=now)
    assert {(f["endpoint"], f["same_lane"]) for f in failures(db)} == {("hero-counter-stats", 1)}

    now.advance(BASELINE_RETRY_BASE_S)
    good = client_with(ok(item_rows()))
    retry_failed_baselines(db, good, now=now)
    assert all("same_lane_filter=true" in u for u in good.calls)
    lanes = {r["same_lane"] for r in db.execute(
        "SELECT DISTINCT same_lane FROM baseline_hero_matchups WHERE era_id = ?", (one_era,))}
    assert lanes == {0, 1}


def test_failures_for_deleted_eras_are_dropped(db, one_era):
    db.execute("INSERT INTO baseline_snapshots(fetched_at) VALUES ('t')")
    db.execute("INSERT INTO baseline_fetch_failures VALUES"
               " (999, 'item-stats', 50, 0, 1, '2026-01-01T00:00:00+00:00')")
    db.commit()
    client = FakeClient()                     # any request would raise
    assert retry_failed_baselines(db, client, now=ManualNow(NOW)) == 0
    assert failures(db) == []


def test_successful_retry_invalidates_the_api_baseline_cache(db, one_era):
    now = ManualNow(NOW)
    refresh_baselines(db, client_with(GATEWAY_TIMEOUT), now=now)
    before = queries.baseline_version(db)
    now.advance(BASELINE_RETRY_BASE_S)
    retry_failed_baselines(db, client_with(ok(item_rows())), now=now)
    assert queries.baseline_version(db) != before


def _mark_maintenance_done(db, now):
    db.execute("INSERT INTO worker_meta(key, value) VALUES ('last_maintenance_at', ?)",
               (now().isoformat(),))
    db.commit()


def test_run_once_retries_even_when_maintenance_is_not_due(db, one_era):
    now = ManualNow(NOW)
    refresh_baselines(db, client_with(GATEWAY_TIMEOUT), now=now)
    now.advance(BASELINE_RETRY_BASE_S)
    _mark_maintenance_done(db, now)

    runner.run_once(db, client_with(ok(item_rows())), now=now, sleep=FakeSleep(now))
    assert failures(db) == []


def test_idle_daemon_retries_instead_of_sleeping(db, one_era, monkeypatch):
    monkeypatch.setattr(runner, "_touch_heartbeat", lambda: None)
    now = ManualNow(NOW)
    refresh_baselines(db, client_with(GATEWAY_TIMEOUT), now=now)
    now.advance(BASELINE_RETRY_BASE_S)
    _mark_maintenance_done(db, now)
    sleep = FakeSleep()

    runner.run_daemon(db, client_with(ok(item_rows())), now=now, sleep=sleep, max_iterations=1)
    assert failures(db) == []
    assert sleep.calls == []


def test_v25_queues_brackets_missing_from_already_refreshed_eras(tmp_path):
    """Holes left by the old delete-then-fetch code become due retries. Badge 0-9
    (always empty upstream) and never-refreshed eras are not queued."""
    conn = connect(tmp_path / "v24.db")
    for sql_file in _STEPS[:24]:
        conn.executescript(sql_file.read_text(encoding="utf-8"))
    conn.execute("PRAGMA user_version = 24")
    era = conn.execute("SELECT MIN(era_id) AS e FROM patch_eras").fetchone()["e"]
    conn.execute("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, 't')")
    conn.execute("INSERT INTO baseline_refresh_state VALUES (?, 't')", (era,))
    for badge_min, badge_max in DECADE_BRACKETS[1:]:
        for lane in (0, 1):
            conn.execute(
                "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id,"
                " badge_min, badge_max, same_lane, wins, matches, fetched_at)"
                " VALUES (1, 1, 2, ?, ?, ?, ?, 5, 10, 't')", (era, badge_min, badge_max, lane))
        if badge_min not in (30, 110):
            conn.execute(
                "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id,"
                " badge_min, badge_max, wins, matches, fetched_at)"
                " VALUES (1, 1, 7, ?, ?, ?, 5, 10, 't')", (era, badge_min, badge_max))
    conn.commit()

    conn.executescript(_STEPS[24].read_text(encoding="utf-8"))   # just 24 -> 25

    assert [(f["era_id"], f["endpoint"], f["badge_min"], f["same_lane"])
            for f in conn.execute("SELECT * FROM baseline_fetch_failures ORDER BY badge_min")
            ] == [(era, "item-stats", 30, 0), (era, "item-stats", 110, 0)]
    client = client_with(ok(item_rows()))
    assert retry_failed_baselines(conn, client, now=ManualNow(NOW)) == 2
    assert len(client.calls) == 2
    conn.close()


def test_v27_requeues_overall_matchups_fetched_with_the_wrong_filter(tmp_path):
    """Before v27 the "overall" call left same_lane_filter out and got same-lane rows.
    Each stored overall bracket is refetched; same-lane and item rows are left alone."""
    conn = connect(tmp_path / "v26.db")
    for sql_file in _STEPS[:26]:
        conn.executescript(sql_file.read_text(encoding="utf-8"))
    conn.execute("PRAGMA user_version = 26")
    era = conn.execute("SELECT MIN(era_id) AS e FROM patch_eras").fetchone()["e"]
    conn.executemany("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (?, 't')",
                     [(1,), (2,)])
    conn.executemany(
        "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id,"
        " badge_min, badge_max, same_lane, wins, matches, fetched_at)"
        " VALUES (?, 1, 2, ?, ?, ?, ?, 1, 2, 't')",
        [(2, era, 50, 59, 0), (2, era, 50, 59, 1), (2, 0, 60, 69, 0),
         (1, era, 70, 79, 0)])                       # an old snapshot nobody reads
    # One of them had already failed and was backing off.
    conn.execute("INSERT INTO baseline_fetch_failures VALUES"
                 " (0, 'hero-counter-stats', 60, 0, 3, '2999-01-01T00:00:00+00:00')")
    conn.commit()

    migrate(conn)

    client = client_with(ok(item_rows()), counter_response=ok(counter_rows(wins=9)))
    assert retry_failed_baselines(conn, client, now=ManualNow(NOW)) == 2
    assert all("same_lane_filter=false" in url for url in client.calls)
    wins = {(r["era_id"], r["same_lane"]): r["wins"] for r in conn.execute(
        "SELECT * FROM baseline_hero_matchups WHERE snapshot_id = 2")}
    assert wins == {(era, 0): 9, (era, 1): 1, (0, 0): 9}
    assert failures(conn) == []
    conn.close()
