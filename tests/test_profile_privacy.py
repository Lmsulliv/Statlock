"""Slice 0.4: a verified owner can make their profile private.

The verified owner of account A is the user whose Steam login IS A
(users.steam_account_id = A). A user_accounts link (anyone can add any account)
is not proof. While A is private, every account-scoped read answers everyone but
that owner with one fixed 404, and A's link-preview tags fall back to generic.
With auth off the flag is ignored and can't be set.

Acceptance scenarios 22-27 in docs/presentation-spec.md.
"""
from datetime import datetime, timedelta, timezone

import api.auth
import pytest
from fastapi import FastAPI
from fastapi.dependencies.utils import get_flat_dependant
from fastapi.routing import APIRoute
from fastapi.testclient import TestClient

from api import app as app_module
from api import auth, meta, privacy
from api.app import app
from tests.conftest import E_TWO, HERO_ME, IT_WEAK, ME
from tests.test_spa_meta import SHELL, _og_title, _seed_rank

BASE = "http://stats.example.com"      # http:// so login cookies aren't Secure-only
OTHER = 555                            # a different Steam account (a non-owner)
NOT_AVAILABLE = {"detail": "This profile isn't available."}

# Every read that takes the scope params. account_id is appended per test.
SCOPED = [
    "/api/matchups",
    f"/api/matchups/{E_TWO}/games?hero_id={HERO_ME}",
    f"/api/items?hero_id={HERO_ME}",
    f"/api/popular-items?hero_id={HERO_ME}",
    f"/api/items/{IT_WEAK}/use",
    f"/api/hero-skill-order?hero_id={HERO_ME}",
    "/api/heroes",
    "/api/hero-records",
    "/api/performance",
    "/api/laning",
    "/api/trends",
    "/api/death-patterns",
    "/api/improvement",
    "/api/tilt",
    "/api/recurring-players",
    "/api/overview",
    "/api/overview?nudge=false",
]
# The account-path reads (no Scope): profile, coverage, onboarding progress.
ACCOUNT_PATH = [
    f"/api/players/{ME}/profile",
    f"/api/players/{ME}/coverage",
    f"/api/accounts/{ME}/progress",
]


def _with_account(path: str, account_id: int = ME) -> str:
    sep = "&" if "?" in path else "?"
    return f"{path}{sep}account_id={account_id}"


ALL_READS = [_with_account(p) for p in SCOPED] + ACCOUNT_PATH


# ── helpers ──────────────────────────────────────────────────────────────────

@pytest.fixture
def auth_on(monkeypatch):
    monkeypatch.setenv("DEADLOCK_BASE_URL", BASE)


def _login(monkeypatch, steam_account_id: int) -> tuple[TestClient, dict]:
    """A fresh client signed in via the real callback as `steam_account_id`.
    Returns the client and the CSRF header its writes must carry."""
    client = TestClient(app)
    monkeypatch.setattr(api.auth, "verify_callback",
                        lambda params, **kw: steam_account_id)
    resp = client.get("/api/auth/callback?openid.claimed_id=x", follow_redirects=False)
    assert resp.status_code == 303
    return client, {"X-CSRF-Token": client.cookies["csrf"]}


def _make_private(conn, account_id: int = ME) -> int:
    """Give account_id a verified owner and flag it private, straight in the DB
    (scenario 22 covers doing it through the API). Returns the owner's user_id."""
    user_id = auth.find_or_create_user(conn, account_id)
    conn.execute("UPDATE users SET profile_private = 1 WHERE user_id = ?", (user_id,))
    conn.commit()
    return user_id


def _flag(conn, account_id: int = ME):
    conn.commit()   # end any read snapshot so we see the app's writes
    row = conn.execute("SELECT profile_private FROM users WHERE steam_account_id = ?",
                       (account_id,)).fetchone()
    return row["profile_private"] if row else None


def _stale_sync(conn, account_id: int = ME):
    """A sync old enough that a nudging read (overview, progress) WOULD file a
    discovery request -- so 'no row written' really proves the gate held."""
    stamp = (datetime.now(timezone.utc) - timedelta(hours=2)).isoformat()
    conn.execute("INSERT OR REPLACE INTO sync_state(account_id, last_match_id, last_synced_at)"
                 " VALUES (?, 1, ?)", (account_id, stamp))
    conn.commit()


def _requests(conn, account_id: int = ME) -> int:
    conn.commit()
    return conn.execute("SELECT COUNT(*) FROM discovery_requests WHERE account_id = ?",
                        (account_id,)).fetchone()[0]


def _refresh_stamp(conn, account_id: int = ME):
    conn.commit()
    row = conn.execute("SELECT refresh_requested_at FROM sync_state WHERE account_id = ?",
                       (account_id,)).fetchone()
    return row["refresh_requested_at"] if row else None


def _linking_non_owner(monkeypatch) -> tuple[TestClient, dict]:
    """Signed in as OTHER, who has added ME to their own accounts -- a
    user_accounts link, which is not proof of ownership."""
    client, hdr = _login(monkeypatch, OTHER)
    resp = client.post("/api/accounts", json={"account_id": ME}, headers=hdr)
    assert resp.status_code == 202
    return client, hdr


# ── Scenario 22: the verified owner sets the flag ────────────────────────────

def test_owner_sets_profile_private(api_db, auth_on, monkeypatch):
    client, hdr = _login(monkeypatch, ME)
    assert client.get("/api/auth/me").json()["profile_private"] is False

    resp = client.put(f"/api/accounts/{ME}/privacy", json={"private": True}, headers=hdr)

    assert resp.status_code == 200
    assert resp.json() == {"account_id": ME, "private": True}
    assert client.get("/api/auth/me").json()["profile_private"] is True
    assert _flag(api_db) == 1


def test_owner_can_make_profile_public_again(api_db, auth_on, monkeypatch):
    client, hdr = _login(monkeypatch, ME)
    client.put(f"/api/accounts/{ME}/privacy", json={"private": True}, headers=hdr)
    assert TestClient(app).get(f"/api/players/{ME}/profile").status_code == 404

    resp = client.put(f"/api/accounts/{ME}/privacy", json={"private": False}, headers=hdr)

    assert resp.json() == {"account_id": ME, "private": False}
    assert TestClient(app).get(f"/api/players/{ME}/profile").status_code == 200


def test_me_profile_private_is_null_without_a_verified_account(api_db, auth_on):
    # Anonymous: no Steam account to own anything, so no control to show.
    assert TestClient(app).get("/api/auth/me").json()["profile_private"] is None


def test_set_privacy_requires_login(api_db, auth_on):
    resp = TestClient(app).put(f"/api/accounts/{ME}/privacy", json={"private": True})
    assert resp.status_code == 401
    assert _flag(api_db) is None


# ── Scenario 23: anonymous and non-owners get the one not-available result ───

@pytest.mark.parametrize("path", ALL_READS)
def test_anonymous_gets_not_available(api_db, auth_on, path):
    _make_private(api_db)
    _stale_sync(api_db)

    resp = TestClient(app).get(path)

    assert resp.status_code == 404
    assert resp.json() == NOT_AVAILABLE
    assert _requests(api_db) == 0


@pytest.mark.parametrize("path", SCOPED)
def test_omitted_account_id_resolving_to_private_account_is_hidden(api_db, auth_on, path):
    # No account_id -> the read resolves to user 1's self account (ME). The gate
    # must check the account the read WOULD serve, not just the query param.
    _make_private(api_db)
    _stale_sync(api_db)

    resp = TestClient(app).get(path)

    assert resp.status_code == 404
    assert resp.json() == NOT_AVAILABLE
    assert _requests(api_db) == 0


@pytest.mark.parametrize("path", ALL_READS)
def test_linking_non_owner_gets_not_available(api_db, auth_on, monkeypatch, path):
    _make_private(api_db)
    _stale_sync(api_db)
    client, _ = _linking_non_owner(monkeypatch)

    resp = client.get(path)

    assert resp.status_code == 404
    assert resp.json() == NOT_AVAILABLE
    assert _requests(api_db) == 0


def test_linking_non_owner_refresh_gets_not_available(api_db, auth_on, monkeypatch):
    # Without the gate this would be a 202 or a 429 whose detail tells the
    # non-owner when the private account last synced.
    _make_private(api_db)
    _stale_sync(api_db)
    client, hdr = _linking_non_owner(monkeypatch)

    resp = client.post(f"/api/accounts/{ME}/refresh", headers=hdr)

    assert resp.status_code == 404
    assert resp.json() == NOT_AVAILABLE
    assert _requests(api_db) == 0
    assert _refresh_stamp(api_db) is None


def test_public_account_reads_are_unchanged_for_anonymous(api_db, auth_on):
    # The gate only bites on a private account: a verified owner who left the
    # flag off is as public as ever.
    auth.find_or_create_user(api_db, ME)
    client = TestClient(app)
    for path in ALL_READS:
        assert client.get(path).status_code == 200, path


# ── Scenario 76: the public half of the item page never depends on the account ─

@pytest.mark.parametrize("query", [
    "", "&date_window=since-return", "&date_window=last-30-days",
    "&compare_to=bracket-above", "&compare_to=bracket-above&date_window=since-return",
])
def test_item_page_treats_a_private_account_as_no_account(api_db, auth_on, monkeypatch, query):
    _seed_rank(api_db)                          # a rank the answer must not reveal
    _make_private(api_db)
    _stale_sync(api_db)
    path = f"/api/items/{IT_WEAK}?badge_min=0{query}"
    linked, _ = _linking_non_owner(monkeypatch)
    without_account = TestClient(app).get(path)

    assert without_account.status_code == 200
    for client in (TestClient(app), linked):
        resp = client.get(f"{path}&account_id={ME}")
        assert (resp.status_code, resp.json()) == (200, without_account.json())
    assert _requests(api_db) == 0


def test_item_page_applies_account_settings_for_the_owner(api_db, auth_on, monkeypatch):
    _make_private(api_db)
    owner, _ = _login(monkeypatch, ME)
    body = owner.get(f"/api/items/{IT_WEAK}?account_id={ME}&date_window=since-return").json()
    assert body["population"]["not_applied"] == []


# ── Scenario 24: the owner still sees everything ─────────────────────────────

def test_owner_sees_identical_responses_after_going_private(api_db, auth_on, monkeypatch):
    client, hdr = _login(monkeypatch, ME)
    before = {path: client.get(path) for path in ALL_READS}
    assert all(r.status_code == 200 for r in before.values())

    client.put(f"/api/accounts/{ME}/privacy", json={"private": True}, headers=hdr)

    for path in ALL_READS:
        after = client.get(path)
        assert after.status_code == 200, path
        assert after.json() == before[path].json(), path


# ── Scenario 25: link previews ───────────────────────────────────────────────

@pytest.fixture
def spa_client(tmp_path, api_db):
    """The real SPA fallback on a throwaway app over a temp dist (as in
    tests/test_spa_meta.py)."""
    dist = tmp_path / "dist"
    (dist / "assets").mkdir(parents=True)
    (dist / "index.html").write_text(SHELL, encoding="utf-8")
    test_app = FastAPI()
    app_module._register_spa(test_app, dist)
    return TestClient(test_app)


def _signed_in(client: TestClient, conn, steam_account_id: int) -> TestClient:
    """Attach a real session for steam_account_id to client (the throwaway SPA
    app has no login route, so open the session directly)."""
    user_id = auth.find_or_create_user(conn, steam_account_id)
    client.cookies.set("session", auth.create_session(conn, user_id))
    return client


def test_private_player_preview_is_generic_for_anonymous(api_db, auth_on, spa_client):
    _seed_rank(api_db)
    _make_private(api_db)

    body = spa_client.get(f"/player/{ME}").text

    assert _og_title(body) == "Deadlock Stat Tracker"
    assert "og:image" not in body


def test_private_player_preview_is_generic_for_non_owner(api_db, auth_on, spa_client):
    _make_private(api_db)
    client = _signed_in(spa_client, api_db, OTHER)
    assert _og_title(client.get(f"/player/{ME}").text) == "Deadlock Stat Tracker"


def test_private_player_preview_is_personal_for_owner(api_db, auth_on, spa_client):
    _make_private(api_db)
    client = _signed_in(spa_client, api_db, ME)
    assert _og_title(client.get(f"/player/{ME}").text) == f"{ME} — Deadlock Stat Tracker"


def test_render_index_hides_private_player(api_db, auth_on):
    owner = _make_private(api_db)
    assert _og_title(meta.render_index(SHELL, f"player/{ME}", api_db)) == "Deadlock Stat Tracker"
    assert (_og_title(meta.render_index(SHELL, f"player/{ME}", api_db, viewer_user_id=owner))
            == f"{ME} — Deadlock Stat Tracker")


# ── Scenario 26: only the verified owner can set it; auth off ignores it ─────

def test_linking_non_owner_cannot_set_the_flag(api_db, auth_on, monkeypatch):
    auth.find_or_create_user(api_db, ME)        # ME has a verified owner, flag off
    client, hdr = _linking_non_owner(monkeypatch)

    resp = client.put(f"/api/accounts/{ME}/privacy", json={"private": True}, headers=hdr)

    assert resp.status_code == 403
    assert _flag(api_db) == 0
    assert TestClient(app).get(f"/api/players/{ME}/profile").status_code == 200


def test_non_owner_cannot_clear_the_flag(api_db, auth_on, monkeypatch):
    _make_private(api_db)
    client, hdr = _linking_non_owner(monkeypatch)
    resp = client.put(f"/api/accounts/{ME}/privacy", json={"private": False}, headers=hdr)
    assert resp.status_code == 403
    assert _flag(api_db) == 1


def test_auth_off_cannot_set_the_flag(api_db):
    # Writes are open (conftest), running as user 1 -- which has no Steam id, so
    # it can verify ownership of nothing.
    resp = TestClient(app).put(f"/api/accounts/{ME}/privacy", json={"private": True})
    assert resp.status_code == 403
    assert _flag(api_db) is None


@pytest.mark.parametrize("path", ALL_READS)
def test_auth_off_ignores_the_flag(api_db, path):
    # A DB flagged under auth mode, later served single-user: no owner to verify,
    # so nothing is hidden from the single operator.
    _make_private(api_db)
    assert TestClient(app).get(path).status_code == 200


def test_auth_off_me_has_no_privacy_control(api_db):
    assert TestClient(app).get("/api/auth/me").json()["profile_private"] is None


def test_is_hidden_is_false_with_auth_off(api_db):
    _make_private(api_db)
    assert privacy.is_hidden(api_db, ME, None) is False


# ── Scenario 27: the demo profile still works ────────────────────────────────

def test_demo_profile_still_works_for_anonymous(api_db, auth_on, monkeypatch, spa_client):
    monkeypatch.setenv("DEMO_ACCOUNT_ID", str(ME))
    auth.find_or_create_user(api_db, ME)        # a verified owner who left it public
    client = TestClient(app)

    assert client.get("/api/auth/me").json()["demo_account_id"] == ME
    assert client.get(f"/api/players/{ME}/profile").json()["has_data"] is True
    assert client.get(f"/api/players/{ME}/coverage").status_code == 200
    assert client.get(f"/api/overview?account_id={ME}&nudge=false").status_code == 200
    assert _og_title(spa_client.get(f"/player/{ME}").text) == f"{ME} — Deadlock Stat Tracker"


def test_private_demo_is_not_advertised(api_db, auth_on, monkeypatch):
    monkeypatch.setenv("DEMO_ACCOUNT_ID", str(ME))
    _make_private(api_db)

    assert TestClient(app).get("/api/auth/me").json()["demo_account_id"] is None
    other, _ = _login(monkeypatch, OTHER)
    assert other.get("/api/auth/me").json()["demo_account_id"] is None
    owner, _ = _login(monkeypatch, ME)
    assert owner.get("/api/auth/me").json()["demo_account_id"] == ME


# ── The one place: every account-taking GET passes through the gate ─────────

# Single-match roster data: a private player still appears there by decision
# (out of scope for this slice; listed in the spec).
GATE_EXEMPT = {"/api/matches/{match_id}"}


def _dependency_calls(dependant) -> set:
    calls = set()
    for dep in dependant.dependencies:
        calls.add(dep.call)
        calls |= _dependency_calls(dep)
    return calls


def test_every_account_scoped_get_passes_through_the_gate():
    gates = {app_module.get_scope, app_module.get_visible_account_id,
             app_module.get_population_scope}
    checked = []
    for route in app.routes:
        if not isinstance(route, APIRoute) or "GET" not in route.methods:
            continue
        if route.path in GATE_EXEMPT:
            continue
        flat = get_flat_dependant(route.dependant)
        params = {p.name for p in flat.query_params + flat.path_params}
        if "account_id" not in params:
            continue
        checked.append(route.path)
        assert _dependency_calls(route.dependant) & gates, (
            f"{route.path} takes account_id but bypasses the privacy gate")
    # Sanity: the walk actually found the endpoints it guards.
    assert "/api/overview" in checked and "/api/players/{account_id}/profile" in checked
