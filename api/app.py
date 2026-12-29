"""FastAPI app: the web face of api.service.

Each endpoint is a thin wrapper -- parse the scope query params, open a
read-only connection, and hand off to api.service, which owns all SQL and all
statistics. The frontend renders what these return and computes nothing.
"""
import secrets
import sqlite3
from pathlib import Path

from fastapi import Depends, FastAPI, HTTPException, Request, Response
from fastapi.responses import FileResponse, HTMLResponse, RedirectResponse
from fastapi.staticfiles import StaticFiles
from pydantic import BaseModel

from api import auth, meta, privacy, queries, service
from api.config import auth_enabled, base_url, db_path, demo_account_id, open_writes
from ingest.util import DEFAULT_USER_ID
from stats.trends import TRENDS_WINDOW_DEFAULT
from api.scope import (
    DEFAULT_MIN_GAMES,
    FULL_BADGE_MAX,
    FULL_BADGE_MIN,
    GAME_MODE_NORMAL,
    CompareTo,
    DateWindow,
    Scope,
    make_scope,
)
from tracker.db import connect

app = FastAPI(title="Deadlock Stat Tracker API", version="1.0")


def get_conn():
    """A fresh read connection per request, closed when the request ends.

    check_same_thread=False because FastAPI may run the dependency and the path
    function in different threadpool workers; each connection still serves one
    request at a time (see tracker.db.connect)."""
    conn = connect(db_path(), check_same_thread=False)
    try:
        yield conn
    finally:
        conn.close()


SESSION_COOKIE = "session"
CSRF_COOKIE = "csrf"


def _resolve_user(request: Request, conn: sqlite3.Connection) -> int | None:
    """The current user id from the session cookie, or None if not logged in.
    In local/dev mode (auth off) there is no login, so it's always the default
    user -- the single-user workflow is unchanged."""
    if not auth_enabled():
        return DEFAULT_USER_ID
    return auth.user_for_session(conn, request.cookies.get(SESSION_COOKIE))


def get_optional_user_id(request: Request,
                         conn: sqlite3.Connection = Depends(get_conn)) -> int | None:
    """Read dependency: the current user, or None when auth is on and nobody is
    logged in. Reads tolerate None (they show an empty/anonymous state)."""
    return _resolve_user(request, conn)


def require_user(request: Request,
                 conn: sqlite3.Connection = Depends(get_conn)) -> int:
    """Write gate. Fails CLOSED: three cases, in order.

    - Auth on (DEADLOCK_BASE_URL): a real login (401 otherwise) plus a valid CSRF
      double-submit token (403 otherwise). Returns the session's user id, so a user
      can only ever write within their own identity.
    - Auth off but writes explicitly opened (DEADLOCK_OPEN_WRITES=1): the local/dev
      workflow -- runs as the single default user, no login.
    - Neither: 403. A bare deploy that forgot to set either variable must reject
      writes, not silently run them all as the shared default user.

    Double-submit CSRF: login sets a non-httpOnly `csrf` cookie; the SPA echoes it
    in the X-CSRF-Token header. A forged cross-site request can send the cookie but
    can't read it to set the header, so the equality check fails."""
    if auth_enabled():
        user_id = _resolve_user(request, conn)
        if user_id is None:
            raise HTTPException(status_code=401, detail="Login required.")
        cookie = request.cookies.get(CSRF_COOKIE)
        header = request.headers.get("X-CSRF-Token")
        if not cookie or not header or not secrets.compare_digest(cookie, header):
            raise HTTPException(
                status_code=403,
                detail="Your session looks stale (invalid or missing CSRF token). "
                       "Reload the page and log in again.",
            )
        return user_id
    if open_writes():
        return DEFAULT_USER_ID
    raise HTTPException(
        status_code=403,
        detail="Writes are disabled: set DEADLOCK_BASE_URL to enable Steam login, "
               "or DEADLOCK_OPEN_WRITES=1 for a private single-user deploy.",
    )


def _require_visible(conn: sqlite3.Connection, account_id: int | None,
                     viewer_user_id: int | None) -> None:
    """The privacy gate's one failure path: a hidden account answers every
    scoped read with the same 404 and body, whatever the endpoint."""
    if privacy.is_hidden(conn, account_id, viewer_user_id):
        raise HTTPException(status_code=404, detail=privacy.NOT_AVAILABLE)


def get_scope(
    account_id: int | None = None,
    era_ids: str | None = None,
    badge_min: int = FULL_BADGE_MIN,
    badge_max: int = FULL_BADGE_MAX,
    min_games: int = DEFAULT_MIN_GAMES,
    game_mode: str = GAME_MODE_NORMAL,
    in_lane: bool = False,
    date_window: DateWindow | None = None,
    compare_to: CompareTo | None = None,
    viewer_user_id: int | None = Depends(get_optional_user_id),
    conn: sqlite3.Connection = Depends(get_conn),
) -> Scope:
    """Build the shared Scope from the standard query-string params, refusing a
    private account (api.privacy) before any endpoint reads it.

    The gate checks the account the read will actually serve: with no
    account_id, service._resolved falls back to the default user's self account,
    so we resolve it the same way here. The returned Scope is unchanged.
    (FastAPI caches get_conn per request, so this is the handler's connection.)"""
    scope = make_scope(account_id, era_ids, badge_min, badge_max, min_games,
                       game_mode, in_lane, date_window, compare_to)
    effective = (scope.account_id if scope.account_id is not None
                 else queries.resolve_self_account_id(conn))
    _require_visible(conn, effective, viewer_user_id)
    return scope


def get_population_scope(
    account_id: int | None = None,
    era_ids: str | None = None,
    badge_min: int = FULL_BADGE_MIN,
    badge_max: int = FULL_BADGE_MAX,
    game_mode: str = GAME_MODE_NORMAL,
    date_window: DateWindow | None = None,
    compare_to: CompareTo | None = None,
    viewer_user_id: int | None = Depends(get_optional_user_id),
    conn: sqlite3.Connection = Depends(get_conn),
) -> Scope:
    """The Scope for reads that are not about an account (the public item page, ranks).

    Differs from get_scope in two ways. A missing account_id stays missing: there is no
    fallback to the default account. And a hidden account is dropped here, before
    anything reads it, instead of refused, so the response is the one a visitor with
    no account gets and says nothing about the account."""
    if privacy.is_hidden(conn, account_id, viewer_user_id):
        account_id = None
    return make_scope(account_id, era_ids, badge_min, badge_max, game_mode=game_mode,
                      date_window=date_window, compare_to=compare_to)


def get_visible_account_id(
    account_id: int,
    viewer_user_id: int | None = Depends(get_optional_user_id),
    conn: sqlite3.Connection = Depends(get_conn),
) -> int:
    """The account-path twin of get_scope's gate, for endpoints that take
    /{account_id} instead of the scope params: the id, or the same 404."""
    _require_visible(conn, account_id, viewer_user_id)
    return account_id


@app.get("/api/matchups")
def get_matchups(hero_id: int | None = None, scope: Scope = Depends(get_scope),
                 conn: sqlite3.Connection = Depends(get_conn)) -> list[dict]:
    return service.matchups(conn, scope, hero_id=hero_id)


@app.get("/api/matchups/{enemy_hero_id}/games")
def get_matchup_games(enemy_hero_id: int, hero_id: int, scope: Scope = Depends(get_scope),
                      conn: sqlite3.Connection = Depends(get_conn)) -> list[dict]:
    """The scoped account's games on one hero against one enemy hero, newest first."""
    return service.matchup_games(conn, scope, hero_id, enemy_hero_id)


@app.get("/api/items")
def get_items(hero_id: int, scope: Scope = Depends(get_scope),
              conn: sqlite3.Connection = Depends(get_conn)) -> list[dict]:
    return service.items(conn, scope, hero_id)


@app.get("/api/popular-items")
def get_popular_items(hero_id: int, scope: Scope = Depends(get_scope),
                      conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Items popular on a hero that the scoped account buys clearly less often."""
    return service.popular_items(conn, scope, hero_id)


@app.get("/api/item-list")
def get_item_list(conn: sqlite3.Connection = Depends(get_conn)) -> list[dict]:
    """Every named shop item, for the Items tab. Not about any account or scope."""
    return service.item_list(conn)


def _found_item(body: dict | None) -> dict:
    if body is None:
        raise HTTPException(status_code=404, detail="Item not found")
    return body


@app.get("/api/items/{item_id}")
def get_item(item_id: int, scope: Scope = Depends(get_population_scope),
             conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """What an item does, which heroes buy it and when. Public: it works with no
    account, and a private one never hides it (see get_population_scope)."""
    return _found_item(service.item_page(conn, scope, item_id))


@app.get("/api/items/{item_id}/use")
def get_item_use(item_id: int, scope: Scope = Depends(get_scope),
                 conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """The scoped account's own use of one item, per hero it plays."""
    return _found_item(service.item_use(conn, scope, item_id))


@app.get("/api/hero-skill-order")
def get_hero_skill_order(hero_id: int, scope: Scope = Depends(get_scope),
                         conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """The scoped account's own skill order on one hero: most common opening
    sequence + first-maxed ability, with a wins/losses split when each side clears
    the sample-size floor, and its ability paths beside other players'. A descriptive
    comparison (what you did, what they did), never a verdict."""
    return service.hero_skill_order(conn, scope, hero_id)


@app.get("/api/heroes")
def get_heroes(scope: Scope = Depends(get_scope),
               conn: sqlite3.Connection = Depends(get_conn)) -> list[dict]:
    return service.played_heroes(conn, scope)


@app.get("/api/hero-records")
def get_hero_records(scope: Scope = Depends(get_scope),
                     conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Per-hero win/loss record for the scoped account: games, wins, a Wilson
    interval, and a verdict against the account's own overall win rate. Returns
    {"provisional": bool, "heroes": [...]} -- provisional when any contributing
    match is still a discovery summary awaiting full metadata."""
    return service.hero_records(conn, scope)


@app.get("/api/performance")
def get_performance(scope: Scope = Depends(get_scope),
                    conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Continuous-metric performance (net worth/min, KDA, damage, ...) per hero
    and overall, each vs a live population baseline at this scope. Returns
    {"provisional": bool, "rows": [...]} -- provisional when any contributing match
    is still a discovery summary awaiting full metadata."""
    return service.performance(conn, scope)


@app.get("/api/laning")
def get_laning(scope: Scope = Depends(get_scope),
               conn: sqlite3.Connection = Depends(get_conn)) -> list[dict]:
    """Early-game (laning) report: net worth, last hits, and denies at the
    lane-end mark per hero and overall, each vs the live population at this scope."""
    return service.laning(conn, scope)


@app.get("/api/trends")
def get_trends(mode: str = "rolling", granularity: str = "week",
               window_games: int = TRENDS_WINDOW_DEFAULT, hero_id: int | None = None,
               scope: Scope = Depends(get_scope),
               conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Performance over time: win rate + continuous metrics as a chronological
    series, either a rolling moving average (`mode=rolling`, `window_games=N`) or
    calendar buckets (`mode=calendar`, `granularity=week|month`). `hero_id`
    re-bases the whole screen to matches on that hero, like matchups."""
    return service.trends(conn, scope, mode=mode, granularity=granularity,
                          window_games=window_games, hero_id=hero_id)


@app.get("/api/death-patterns")
def get_death_patterns(scope: Scope = Depends(get_scope),
                       conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Across the scoped match set: which enemy heroes kill you most (raw deaths +
    games faced, no verdict) and how your deaths distribute over the game timeline
    (game-minute bins vs a live population baseline, lower-is-better verdicts)."""
    return service.death_patterns(conn, scope)


@app.get("/api/scope-window")
def get_scope_window(scope: Scope = Depends(get_scope),
                     conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """The scope's date window resolved to dates, plus the eras its population
    baselines cover -- what the scope bar prints next to every screen's numbers."""
    return service.scope_window(conn, scope)


@app.get("/api/scope-comparison")
def get_scope_comparison(scope: Scope = Depends(get_scope),
                         conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Who the scope's population baselines describe when comparing with the
    bracket above, or why there is no such bracket -- printed by the scope bar."""
    return service.scope_comparison(conn, scope)


@app.get("/api/ranks")
def get_ranks(scope: Scope = Depends(get_population_scope),
              conn: sqlite3.Connection = Depends(get_conn)) -> list[dict]:
    """Rank tiers, named in the ladder(s) of the eras the scope covers."""
    return service.ranks(conn, scope)


@app.get("/api/accounts")
def get_accounts(user_id: int | None = Depends(get_optional_user_id),
                 conn: sqlite3.Connection = Depends(get_conn)) -> list[dict]:
    """The viewer's account switcher. Scoped to the logged-in user; empty when auth
    is on and nobody is logged in."""
    if user_id is None:
        return []
    return service.accounts(conn, user_id)


class AddAccountBody(BaseModel):
    # int | str: the identifier may be a raw account id, a 17-digit SteamID64, or
    # a profile URL -- service.add_account normalizes them all (ingest.to_account_id).
    account_id: int | str
    display_name: str | None = None


class SetNameBody(BaseModel):
    display_name: str


class SetPrivacyBody(BaseModel):
    private: bool


@app.post("/api/accounts", status_code=202)
def post_account(body: AddAccountBody,
                 user_id: int = Depends(require_user),
                 conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Claim/import a tracked account for the logged-in user. 202 Accepted, not
    200/201: this only records the account (the enqueue); the worker ingests its
    matches on a later cycle, so we never block on the rate-limited API. The account
    is linked to require_user's user_id, so a user only ever adds to their own."""
    try:
        return service.add_account(conn, body.account_id, body.display_name,
                                   user_id=user_id)
    except service.AccountLimitError as exc:
        raise HTTPException(status_code=409, detail=str(exc))
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc))


@app.put("/api/accounts/{account_id}/name")
def put_account_name(account_id: int, body: SetNameBody,
                     user_id: int = Depends(require_user),
                     conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Set a manual label for any account (the one rename path). Works for untracked
    accounts too -- co-players/opponents are the point. The label is private to
    require_user's user_id, so a user only names within their own identity. Empty
    names are 400; use DELETE to clear."""
    name = body.display_name.strip()
    if not name:
        raise HTTPException(status_code=400, detail="display_name must not be empty")
    return service.set_account_name(conn, account_id, name, user_id=user_id)


@app.delete("/api/accounts/{account_id}/name")
def delete_account_name(account_id: int,
                        user_id: int = Depends(require_user),
                        conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Clear the logged-in user's manual label for an account, reverting to its
    persona then bare id. Idempotent (no 404 when there was no label)."""
    return service.clear_account_name(conn, account_id, user_id=user_id)


@app.put("/api/accounts/{account_id}/privacy")
def put_account_privacy(account_id: int, body: SetPrivacyBody,
                        user_id: int = Depends(require_user),
                        conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Make a profile private (or public again). Only the account's verified
    owner -- the user whose Steam login is that account -- may: 403 for anyone
    else, including a user who has merely added it, and for the auth-off local
    user, which has no Steam login to verify."""
    try:
        return service.set_profile_privacy(conn, account_id, body.private,
                                           user_id=user_id)
    except service.NotVerifiedOwnerError as exc:
        raise HTTPException(status_code=403, detail=str(exc))


@app.get("/api/accounts/{account_id}/progress")
def get_account_progress(account_id: int = Depends(get_visible_account_id),
                         conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Onboarding progress for one account (polled while a fresh import ingests):
    matches known from discovery summaries, matches with full metadata analyzed,
    and the remaining queue depth by tier. Cheap indexed counts; no Scope."""
    return service.account_progress(conn, account_id)


@app.post("/api/accounts/{account_id}/refresh", status_code=202)
def post_account_refresh(user_id: int = Depends(require_user),
                         account_id: int = Depends(get_visible_account_id),
                         conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """The owner's Refresh: ask the worker to re-check this account for new
    matches soon. 202 Accepted -- like the importer, this only files a mailbox
    row (discovery_requests); the daemon makes the one API call on its next pass,
    so the web process never touches the rate-limited API. Owner-only (403),
    refused for a never-synced account (409) and inside the per-account cooldown
    (429 + Retry-After, with a plain-words detail the UI shows). A private
    account is a 404 for anyone but its verified owner, checked after login so
    a cooldown reply can't tell a linking non-owner when it last synced."""
    try:
        return service.request_refresh(conn, account_id, user_id=user_id)
    except service.NotOwnedError as exc:
        raise HTTPException(status_code=403, detail=str(exc))
    except service.NotSyncedError as exc:
        raise HTTPException(status_code=409, detail=str(exc))
    except service.RefreshCooldownError as exc:
        raise HTTPException(status_code=429, detail=exc.detail,
                            headers={"Retry-After": str(exc.retry_after_s)})


@app.get("/api/players/{account_id}/profile")
def get_player_profile(account_id: int = Depends(get_visible_account_id),
                       conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Public read-only profile header for /player/{id}: a label-free display
    name, current rank, and whether we hold any data. No auth (reads are open);
    no Scope; side-effect-free. An unknown account returns 200 with
    has_data=False so the frontend renders a friendly page, not empty screens."""
    return service.player_profile(conn, account_id)


@app.get("/api/players/{account_id}/coverage")
def get_player_coverage(account_id: int = Depends(get_visible_account_id),
                        conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """How complete an account's data is (the coverage line on every tab): known
    vs analyzed matches and the state of each unanalyzed one. Public, no Scope
    (account-wide), side-effect-free -- unlike /progress it never files a
    discovery request, so the read-only /player route can show it too."""
    return service.account_coverage(conn, account_id)


@app.get("/api/improvement")
def get_improvement(hero_id: int | None = None, scope: Scope = Depends(get_scope),
                    conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    return service.improvement_with_summary(conn, scope, hero_id=hero_id)


@app.get("/api/tilt")
def get_tilt(scope: Scope = Depends(get_scope),
             conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Session-index and loss-streak performance for the scoped account."""
    return service.tilt(conn, scope)


@app.get("/api/recurring-players")
def get_recurring_players(hero_id: int | None = None,
                          scope: Scope = Depends(get_scope),
                          user_id: int | None = Depends(get_optional_user_id),
                          conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Recurring teammates (win rate with) and opponents (win rate against) for
    the scoped account, judged against its own win rate. `hero_id` re-baselines
    the whole screen to matches on that hero, like the matchups perspective.
    Co-player names resolve for the requesting viewer, so labels stay private."""
    return service.recurring_players(conn, scope, hero_id=hero_id, user_id=user_id)


@app.get("/api/overview")
def get_overview(nudge: bool = True, scope: Scope = Depends(get_scope),
                 conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """`nudge=false` skips the discovery-request mailbox write; the public
    /player route always sends it so an anonymous read never writes."""
    return service.overview(conn, scope, nudge=nudge)


@app.get("/api/matches/{match_id}")
def get_match_detail(match_id: int, account_id: int | None = None,
                     user_id: int | None = Depends(get_optional_user_id),
                     conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """One match's detail. No Scope: this is single-match data, not an aggregate.
    `account_id` is the optional "you" perspective (defaults to the viewer's self
    account). Roster names resolve for the requesting viewer, so labels stay
    private."""
    result = service.match_detail(conn, match_id, account_id, user_id=user_id)
    if result is None:
        raise HTTPException(status_code=404, detail="Match not found")
    return result


@app.get("/api/sync-status")
def get_sync_status(conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    return service.sync_status(conn)


@app.get("/api/eras")
def get_eras(conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    return service.eras(conn)


# Era management edits global data (the patch_era timeline), so it requires a
# login, not per-user scoping. A dedicated admin role is future work; for now any
# authenticated user may curate eras (require_user), and in local/dev mode it's the
# single default user -- same reach as the rest of the writes.
@app.post("/api/eras/candidates/{candidate_id}/confirm")
def post_confirm_candidate(candidate_id: int,
                           user_id: int = Depends(require_user),
                           conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    result = service.confirm_candidate(conn, candidate_id)
    if not result["ok"]:
        raise HTTPException(status_code=404, detail=result["error"])
    return result


@app.post("/api/eras/candidates/{candidate_id}/dismiss")
def post_dismiss_candidate(candidate_id: int,
                           user_id: int = Depends(require_user),
                           conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    result = service.dismiss_candidate(conn, candidate_id)
    if not result["ok"]:
        raise HTTPException(status_code=404, detail=result["error"])
    return result


# ── Authentication (Steam OpenID) ────────────────────────────────────────────
# Active only when DEADLOCK_BASE_URL is set (config.auth_enabled). In local/dev
# these are 404s and the app stays single-user.

@app.get("/api/auth/login")
def auth_login() -> RedirectResponse:
    """Send the user to Steam to sign in. Steam returns to /api/auth/callback."""
    base = base_url()
    if base is None:
        raise HTTPException(status_code=404, detail="Authentication is not enabled.")
    return RedirectResponse(
        auth.login_redirect_url(f"{base}/api/auth/callback", f"{base}/")
    )


@app.get("/api/auth/callback")
def auth_callback(request: Request,
                  conn: sqlite3.Connection = Depends(get_conn)) -> RedirectResponse:
    """Verify Steam's reply, open a session, and set the cookies, then bounce back
    to the app. Sets two cookies: the httpOnly session token and a readable CSRF
    token the SPA echoes on writes."""
    base = base_url()
    if base is None:
        raise HTTPException(status_code=404, detail="Authentication is not enabled.")
    account_id = auth.verify_callback(dict(request.query_params),
                                      return_to=f"{base}/api/auth/callback")
    if account_id is None:
        raise HTTPException(status_code=400, detail="Steam login could not be verified.")
    user_id = auth.find_or_create_user(conn, account_id)
    token = auth.create_session(conn, user_id)

    resp = RedirectResponse(f"{base}/", status_code=303)
    secure = base.startswith("https")
    max_age = int(auth.SESSION_TTL.total_seconds())
    resp.set_cookie(SESSION_COOKIE, token, max_age=max_age, httponly=True,
                    secure=secure, samesite="lax")
    resp.set_cookie(CSRF_COOKIE, auth.new_csrf_token(), max_age=max_age,
                    httponly=False, secure=secure, samesite="lax")
    return resp


@app.post("/api/auth/logout")
def auth_logout(request: Request,
                user_id: int = Depends(require_user),
                conn: sqlite3.Connection = Depends(get_conn)) -> Response:
    """Revoke the session and clear the cookies. CSRF-protected like any write."""
    auth.delete_session(conn, request.cookies.get(SESSION_COOKIE))
    resp = Response(status_code=204)
    resp.delete_cookie(SESSION_COOKIE)
    resp.delete_cookie(CSRF_COOKIE)
    return resp


@app.get("/api/auth/me")
def auth_me(user_id: int | None = Depends(get_optional_user_id),
            conn: sqlite3.Connection = Depends(get_conn)) -> dict:
    """Who the viewer is: whether auth is even on (auth_enabled), whether they're
    logged in (authenticated), their user id, and their self account + resolved
    name. The frontend uses auth_enabled to decide whether to show login controls
    at all -- in local/dev mode it's the default user, authenticated=False."""
    enabled = auth_enabled()
    # demo_account_id is a route-level field (like auth_enabled): it comes from
    # deployment config, not the viewer's session, so it rides on every response.
    demo = demo_account_id()
    # A demo account whose owner made it private isn't advertised to anyone else:
    # the button self-hides rather than linking to an unavailable page.
    if privacy.is_hidden(conn, demo, user_id):
        demo = None
    if user_id is None:
        return {"auth_enabled": enabled, "authenticated": False,
                "user_id": None, "account_id": None, "display_name": None,
                "profile_private": None, "demo_account_id": demo}
    return {"auth_enabled": enabled, "authenticated": enabled,
            "demo_account_id": demo, **service.me(conn, user_id)}


# --- Single-origin static serving -----------------------------------------
# In production the API and the built React SPA are served from one origin (see
# frontend/vite.config.ts): every /api/* path above is a real handler, and any
# other path serves the SPA so React Router can take it client-side. Registered
# LAST (so the /api routes always win) and only when the build exists, so the app
# still imports (and the suite runs) without a built frontend -- e.g. in CI where
# frontend/dist is gitignored and absent. Extracted into a function so a test can
# register it on a throwaway app against a temp dist (the module-level call below
# keeps production behavior identical).
def _register_spa(target: FastAPI, dist: Path) -> None:
    # Hashed JS/CSS bundles. Mounted before the catch-all (so it wins over it)
    # and after every /api route (so it never shadows the API).
    assets = dist / "assets"
    if assets.is_dir():
        target.mount("/assets", StaticFiles(directory=assets), name="assets")

    # Read the shell once at registration; per request we only swap its SEO block.
    index_html = (dist / "index.html").read_text(encoding="utf-8")
    dist_root = dist.resolve()

    @target.get("/{full_path:path}")
    def spa_fallback(full_path: str, request: Request,
                     conn: sqlite3.Connection = Depends(get_conn)):
        """Serve a real file from the build if present, else the SPA shell with
        per-request link-preview tags injected (api.meta.render_index).

        The index.html fallback is what makes deep links work: hitting /trends
        directly returns the app shell, then React Router renders the route.
        """
        # Never answer for the API: an unknown /api/* path must 404 as JSON, not
        # silently return index.html. (Belt-and-suspenders -- the real /api
        # routes are registered earlier and already win.)
        if full_path.startswith("api/"):
            raise HTTPException(status_code=404, detail="Not found")
        # Serve a real top-level file (favicon, etc.) only if it resolves safely
        # inside the build dir; otherwise hand back the SPA shell.
        candidate = (dist / full_path).resolve()
        if full_path and candidate.is_file() and dist_root in candidate.parents:
            return FileResponse(candidate)
        # The viewer decides whether a private /player/{id} gets personalized
        # tags (its owner) or the generic ones (everyone else, crawlers included).
        return HTMLResponse(meta.render_index(index_html, full_path, conn,
                                              viewer_user_id=_resolve_user(request, conn)))


_DIST = Path(__file__).parent.parent / "frontend" / "dist"

if _DIST.is_dir():
    _register_spa(app, _DIST)
