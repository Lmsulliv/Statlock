"""Slice 0.3: last-synced time and the owner's manual Refresh.

POST /api/accounts/{id}/refresh files a discovery request through the existing
web -> daemon mailbox (discovery_requests). The web process still never calls the
external API; the cooldown keeps the button from spending the request budget.
GET /api/players/{id}/coverage carries last_synced_at + discovery_requested.
Acceptance scenarios 17-21 in docs/presentation-spec.md.
"""
from datetime import datetime, timedelta, timezone

import api.auth
import pytest
from fastapi.testclient import TestClient

from api import service
from api.app import app
from ingest.util import DEFAULT_USER_ID
from tests.conftest import ENEMY, ME

BASE = "http://stats.example.com"      # http:// so login cookies aren't Secure-only
STEAM_ACCOUNT_ID = 555                 # a logged-in user whose self account is 555
NEVER_SYNCED = 4_242                   # tracked + owned, discovery never ran


def _now() -> datetime:
    return datetime.now(timezone.utc)


def _synced(conn, account_id=ME, *, ago: timedelta):
    conn.execute(
        "INSERT OR REPLACE INTO sync_state(account_id, last_match_id, last_synced_at)"
        " VALUES (?, 1, ?)",
        (account_id, (_now() - ago).isoformat()),
    )
    conn.commit()


def _requests(conn, account_id=ME) -> int:
    conn.commit()   # end any read snapshot so we see the app's writes
    return conn.execute("SELECT COUNT(*) FROM discovery_requests WHERE account_id = ?",
                        (account_id,)).fetchone()[0]


def _stamp(conn, account_id=ME):
    conn.commit()
    row = conn.execute("SELECT refresh_requested_at FROM sync_state WHERE account_id = ?",
                       (account_id,)).fetchone()
    return row["refresh_requested_at"] if row else None


def _refresh(client, account_id=ME, **kw):
    return client.post(f"/api/accounts/{account_id}/refresh", **kw)


def _track_never_synced(conn, account_id=NEVER_SYNCED, user_id=DEFAULT_USER_ID):
    now = _now().isoformat()
    conn.execute("INSERT INTO tracked_accounts(account_id, is_self, added_at)"
                 " VALUES (?, 0, ?)", (account_id, now))
    conn.execute("INSERT INTO sync_state(account_id) VALUES (?)", (account_id,))
    conn.execute("INSERT INTO user_accounts(user_id, account_id, is_self, added_at)"
                 " VALUES (?, ?, 0, ?)", (user_id, account_id, now))
    conn.commit()


def _login(client, monkeypatch):
    monkeypatch.setattr(api.auth, "verify_callback", lambda params, **kw: STEAM_ACCOUNT_ID)
    resp = client.get("/api/auth/callback?openid.claimed_id=x", follow_redirects=False)
    assert resp.status_code == 303
    return {"X-CSRF-Token": client.cookies["csrf"]}


# ── Scenario 17: the last sync time rides the side-effect-free coverage call ──

def test_coverage_carries_last_synced_at_and_writes_nothing(api_db):
    _synced(api_db, ago=timedelta(hours=2))   # stale: a nudging read WOULD file
    body = TestClient(app).get(f"/api/players/{ME}/coverage").json()
    stored = api_db.execute("SELECT last_synced_at FROM sync_state WHERE account_id = ?",
                            (ME,)).fetchone()["last_synced_at"]
    assert body["last_synced_at"] == stored
    assert body["discovery_requested"] is False
    assert _requests(api_db) == 0


def test_coverage_reports_a_waiting_request(api_db):
    _synced(api_db, ago=timedelta(hours=2))
    TestClient(app).get("/api/overview", params={"account_id": ME})   # the auto nudge
    body = TestClient(app).get(f"/api/players/{ME}/coverage").json()
    assert body["discovery_requested"] is True


# ── Scenario 18: owner refresh files exactly one request ─────────────────────

def test_owner_refresh_files_one_request(api_db):
    _synced(api_db, ago=timedelta(hours=2))
    resp = _refresh(TestClient(app))
    assert resp.status_code == 202
    body = resp.json()
    assert body["account_id"] == ME
    assert body["status"] == "queued"
    assert body["requested_at"]
    assert _requests(api_db) == 1
    assert _stamp(api_db) == body["requested_at"]


def test_refresh_bypasses_the_30_minute_nudge_floor(api_db):
    """Synced 15 min ago: inside STALE_DISCOVERY_S (the auto nudge files nothing)
    but outside the 10-min refresh cooldown, so a deliberate press still files."""
    _synced(api_db, ago=timedelta(minutes=15))
    TestClient(app).get("/api/overview", params={"account_id": ME})
    assert _requests(api_db) == 0               # the auto nudge declined
    assert _refresh(TestClient(app)).status_code == 202
    assert _requests(api_db) == 1


# ── Scenario 19: the cooldown files nothing and says why ─────────────────────

def test_second_press_inside_cooldown_files_nothing(api_db):
    _synced(api_db, ago=timedelta(hours=2))
    client = TestClient(app)
    first = _refresh(client)
    assert first.status_code == 202
    stamp = _stamp(api_db)

    second = _refresh(client)
    assert second.status_code == 429
    assert int(second.headers["Retry-After"]) > 0
    detail = second.json()["detail"]
    assert "Refresh already requested" in detail
    assert "You can refresh again in" in detail
    assert _requests(api_db) == 1               # still the one row
    assert _stamp(api_db) == stamp              # the clock didn't restart


def test_press_soon_after_a_completed_sync_is_refused(api_db):
    """The daemon checked 2 minutes ago (scheduled, not a press): a refresh can't
    find anything that check didn't, so it is refused with that reason."""
    _synced(api_db, ago=timedelta(minutes=2))
    resp = _refresh(TestClient(app))
    assert resp.status_code == 429
    assert "was checked 2 minutes ago" in resp.json()["detail"]
    assert "refresh again in 8 minutes" in resp.json()["detail"]
    assert _requests(api_db) == 0
    assert _stamp(api_db) is None


def test_press_after_the_daemon_served_it_is_still_cooled_down(api_db):
    """The daemon deletes the mailbox row after its visit, and a FAILED visit
    doesn't stamp last_synced_at -- the stored press time is what still holds
    the cooldown, so an upstream error spell can't be turned into a call per click."""
    _synced(api_db, ago=timedelta(hours=2))
    client = TestClient(app)
    assert _refresh(client).status_code == 202
    api_db.execute("DELETE FROM discovery_requests")   # daemon visited, the call failed
    api_db.commit()
    assert _refresh(client).status_code == 429
    assert _requests(api_db) == 0


def test_cooldown_expires_after_ten_minutes(api_db):
    _synced(api_db, ago=timedelta(hours=2))
    t0 = _now()
    first = service.request_refresh(api_db, ME, user_id=DEFAULT_USER_ID, now=lambda: t0)
    assert first["status"] == "queued"
    api_db.execute("DELETE FROM discovery_requests")
    api_db.commit()

    almost = t0 + timedelta(seconds=service.REFRESH_COOLDOWN_S - 1)
    with pytest.raises(service.RefreshCooldownError) as exc:
        service.request_refresh(api_db, ME, user_id=DEFAULT_USER_ID, now=lambda: almost)
    assert exc.value.retry_after_s == 1

    later = t0 + timedelta(seconds=service.REFRESH_COOLDOWN_S + 1)
    again = service.request_refresh(api_db, ME, user_id=DEFAULT_USER_ID, now=lambda: later)
    assert again["status"] == "queued"
    assert _requests(api_db) == 1


def test_press_with_a_request_already_waiting_files_nothing_new(api_db):
    _synced(api_db, ago=timedelta(hours=2))
    TestClient(app).get("/api/overview", params={"account_id": ME})   # auto nudge filed
    assert _requests(api_db) == 1
    resp = _refresh(TestClient(app))
    assert resp.status_code == 202
    assert resp.json()["status"] == "already_queued"
    assert _requests(api_db) == 1
    assert _stamp(api_db) is None               # nothing filed, so no cooldown started


# ── Scenario 20: non-owner and anonymous are refused ─────────────────────────

def test_anonymous_refresh_is_401_in_auth_mode(api_db, monkeypatch):
    monkeypatch.setenv("DEADLOCK_BASE_URL", BASE)
    _synced(api_db, ago=timedelta(hours=2))
    assert _refresh(TestClient(app)).status_code == 401
    assert _requests(api_db) == 0
    assert _stamp(api_db) is None


def test_signed_in_non_owner_refresh_is_403(api_db, monkeypatch):
    monkeypatch.setenv("DEADLOCK_BASE_URL", BASE)
    _synced(api_db, ago=timedelta(hours=2))
    client = TestClient(app)
    hdr = _login(client, monkeypatch)           # owns 555, not ME
    resp = _refresh(client, ME, headers=hdr)
    assert resp.status_code == 403
    assert _requests(api_db) == 0
    assert _stamp(api_db) is None


def test_signed_in_owner_refresh_in_auth_mode(api_db, monkeypatch):
    monkeypatch.setenv("DEADLOCK_BASE_URL", BASE)
    client = TestClient(app)
    hdr = _login(client, monkeypatch)
    _synced(api_db, STEAM_ACCOUNT_ID, ago=timedelta(hours=2))
    resp = _refresh(client, STEAM_ACCOUNT_ID, headers=hdr)
    assert resp.status_code == 202
    assert _requests(api_db, STEAM_ACCOUNT_ID) == 1


def test_untracked_account_refresh_is_403(api_db):
    assert _refresh(TestClient(app), ENEMY).status_code == 403
    assert _requests(api_db, ENEMY) == 0


def test_refresh_with_writes_disabled_is_403(api_db, monkeypatch):
    monkeypatch.delenv("DEADLOCK_OPEN_WRITES", raising=False)
    _synced(api_db, ago=timedelta(hours=2))
    assert _refresh(TestClient(app)).status_code == 403
    assert _requests(api_db) == 0


# ── Scenario 21: a never-synced account shows no time and can't refresh ──────

def test_never_synced_account_has_null_time_and_refuses_refresh(api_db):
    _track_never_synced(api_db)
    body = TestClient(app).get(f"/api/players/{NEVER_SYNCED}/coverage").json()
    assert body["tracked"] is True
    assert body["last_synced_at"] is None
    assert body["discovery_requested"] is False

    resp = _refresh(TestClient(app), NEVER_SYNCED)
    assert resp.status_code == 409
    assert _requests(api_db, NEVER_SYNCED) == 0
    assert _stamp(api_db, NEVER_SYNCED) is None


def test_untracked_account_has_null_time(api_db):
    body = TestClient(app).get(f"/api/players/{ENEMY}/coverage").json()
    assert body["tracked"] is False
    assert body["last_synced_at"] is None
    assert body["discovery_requested"] is False
