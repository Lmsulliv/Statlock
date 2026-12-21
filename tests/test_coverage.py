"""Slice 0.2: how complete an account's data is.

GET /api/players/{id}/coverage backs the permanent coverage line under the
printed scope, and /api/overview's last_matches[].analysis_state marks each
recent row that is known but not analyzed. Acceptance scenarios 11-16 in
docs/presentation-spec.md.

Key contracts:
- every known-but-unanalyzed match is classified by ITS OWN fetch_queue row
  (joined on match_id), never by which account discovered it;
- a known match with no queue row at all is `not_queued`, never queued or
  unavailable;
- the coverage endpoint and overview?nudge=false never write (the /player route
  is read-only); the owner's plain overview still nudges.
"""
from datetime import datetime, timedelta, timezone

from fastapi.testclient import TestClient

from api.app import app
from tests.conftest import ENEMY, HERO_ME, ME

UNTRACKED = 777_777                 # appears nowhere in the seeded world
LATER = "2026-07-01T12:00:00+00:00"  # newer than every seeded full match
ANALYZED_ME = 52                    # full match_players rows the conftest seeds for ME


def _client():
    return TestClient(app)


def _summary(conn, match_id, *, account_id=ME, start=LATER):
    conn.execute(
        "INSERT INTO account_match_summaries(account_id, match_id, hero_id,"
        " start_time, game_mode, won, kills, deaths, assists, net_worth, fetched_at)"
        " VALUES (?, ?, ?, ?, '1', 1, 5, 3, 7, 3000, ?)",
        (account_id, match_id, HERO_ME, start, start),
    )


def _queue(conn, match_id, status, *, owner=ME):
    conn.execute(
        "INSERT INTO fetch_queue(match_id, discovered_at, status, discovered_for_account)"
        " VALUES (?, ?, ?, ?)",
        (match_id, LATER, status, owner),
    )


def _seed_unanalyzed(conn):
    """One summary-only match per queue state, plus a summary that already has
    its full twin (must count once, as analyzed)."""
    _summary(conn, 1000)                         # full twin exists in conftest
    _summary(conn, 9001); _queue(conn, 9001, "unavailable", owner=ENEMY)  # another discoverer
    _summary(conn, 9002); _queue(conn, 9002, "unavailable", owner=None)   # pre-v18 owner
    _summary(conn, 9003); _queue(conn, 9003, "deferred", owner=None)
    _summary(conn, 9004); _queue(conn, 9004, "pending")
    _summary(conn, 9005); _queue(conn, 9005, "backfill")
    _summary(conn, 9006); _queue(conn, 9006, "failed")
    _summary(conn, 9007)                         # never queued
    conn.commit()


def _stale_sync(conn, account_id=ME):
    """A synced account whose last discovery is past the 30-min staleness floor,
    so any nudging read WOULD file a discovery request."""
    stale = (datetime.now(timezone.utc) - timedelta(hours=2)).isoformat()
    conn.execute(
        "INSERT OR REPLACE INTO sync_state(account_id, last_match_id, last_synced_at)"
        " VALUES (?, 1, ?)",
        (account_id, stale),
    )
    conn.commit()


def _requests(conn):
    conn.commit()   # end any read snapshot so we see the app's writes
    return conn.execute("SELECT COUNT(*) FROM discovery_requests").fetchone()[0]


# ── Scenario 11: unavailable counts whoever discovered the match ─────────────

def test_coverage_counts_every_state_by_its_own_queue_row(api_db):
    _seed_unanalyzed(api_db)
    body = _client().get(f"/api/players/{ME}/coverage").json()
    assert body == {
        "account_id": ME,
        "tracked": True,
        "known": ANALYZED_ME + 7,
        "analyzed": ANALYZED_ME,
        "queued": 3,              # pending + backfill + failed
        "waiting_upstream": 1,    # deferred, despite its NULL owner
        "unavailable": 2,         # one found via ENEMY, one with a NULL owner
        "not_queued": 1,
        "complete": False,
        # Slice 0.3 (additive): the conftest seeds no sync_state row for ME.
        "last_synced_at": None,
        "discovery_requested": False,
    }


# ── Scenario 12: a fully analyzed account reads as complete ──────────────────

def test_fully_analyzed_account_is_complete(api_db):
    _summary(api_db, 1000)       # a summary whose metadata already landed
    api_db.commit()
    body = _client().get(f"/api/players/{ME}/coverage").json()
    assert body["complete"] is True
    assert body["known"] == body["analyzed"] == ANALYZED_ME
    assert body["queued"] == body["waiting_upstream"] == 0
    assert body["unavailable"] == body["not_queued"] == 0


# ── Scenario 13: no queue row means not queued ───────────────────────────────

def test_known_match_without_queue_row_is_not_queued(api_db):
    _summary(api_db, 9007)
    api_db.commit()
    body = _client().get(f"/api/players/{ME}/coverage").json()
    assert body["not_queued"] == 1
    assert body["queued"] == 0
    assert body["unavailable"] == 0
    assert body["complete"] is False


# ── Scenario 16: an untracked co-player ──────────────────────────────────────

def test_untracked_co_player_is_flagged_not_tracked(api_db):
    body = _client().get(f"/api/players/{ENEMY}/coverage").json()
    assert body["tracked"] is False
    assert body["known"] == body["analyzed"] == ANALYZED_ME   # ENEMY faces ME in every match


def test_unknown_account_has_no_coverage(api_db):
    body = _client().get(f"/api/players/{UNTRACKED}/coverage").json()
    assert body["known"] == 0
    assert body["tracked"] is False
    assert body["complete"] is False


# ── Scenario 14: the /player route makes no write ────────────────────────────

def test_coverage_makes_no_discovery_request(api_db):
    _stale_sync(api_db)
    _client().get(f"/api/players/{ME}/coverage")
    assert _requests(api_db) == 0


def test_overview_with_nudge_false_makes_no_discovery_request(api_db):
    _stale_sync(api_db)
    resp = _client().get("/api/overview", params={"account_id": ME, "nudge": "false"})
    assert resp.status_code == 200
    assert _requests(api_db) == 0


def test_owner_overview_still_nudges(api_db):
    _stale_sync(api_db)
    _client().get("/api/overview", params={"account_id": ME})
    assert _requests(api_db) == 1


# ── Scenario 15: recent matches carry their real state ───────────────────────

def test_recent_matches_carry_analysis_state(api_db):
    _seed_unanalyzed(api_db)
    rows = _client().get("/api/overview", params={"account_id": ME}).json()["last_matches"]
    states = {r["match_id"]: r["analysis_state"] for r in rows}
    assert states[9001] == states[9002] == "unavailable"
    assert states[9003] == "waiting_upstream"
    assert states[9004] == states[9005] == states[9006] == "queued"
    assert states[9007] == "not_queued"
    # The remaining slots are seeded full matches, which read as analyzed. The
    # internal queue_status column never leaks into the contract.
    full = [r for r in rows if r["source"] == "full"]
    assert full and all(r["analysis_state"] == "analyzed" for r in full)
    assert all("queue_status" not in r for r in rows)
