"""How the three loops are actually run.

Because all state lives in SQLite, run-once and run-daemon are the *same
code* invoked differently — the graduation path from "a script you run when
you play" to "a persistent daemon" with no rearchitecting.
"""
import logging
import time
from datetime import timedelta

from ingest.discovery import discover_account, discover_all, discover_due
from ingest.drain import DrainWorker
from ingest.maintenance import (
    refresh_baselines,
    retry_failed_baselines,
    run_fast_maintenance,
)
from ingest.util import utcnow
from tracker.paths import worker_heartbeat_path

log = logging.getLogger(__name__)

MAINTENANCE_INTERVAL_S = 24 * 3600
IDLE_SLEEP_S = 60
BASELINE_RETRY_CHUNK = 12     # failed baseline calls retried per idle pass (~1 min)
# Last-resort backoff: how long the daemon pauses after an UNEXPECTED error in an
# iteration before trying again, rather than crashing the whole process.
UNEXPECTED_ERROR_SLEEP_S = 30


def _touch_heartbeat() -> None:
    """Stamp the liveness file the container healthcheck reads. A daemon that is
    running but wedged (stuck loop, not a crash) is caught by a stale heartbeat --
    restart-on-crash alone can't detect that. Best-effort: an unwritable state
    dir must never take down the daemon, so we log and carry on."""
    try:
        path = worker_heartbeat_path()
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(str(time.time()))
    except OSError:
        log.warning("could not write worker heartbeat", exc_info=True)


def _never_synced_accounts(conn) -> list[int]:
    """Tracked accounts that discovery has never run for (sync_state.last_synced_at
    IS NULL). These are freshly imported -- via POST /api/accounts or a first Steam
    login -- and get an immediate discovery so their summaries and rank series
    (written by discovery itself) appear within seconds instead of waiting up to 30 min for the timer. The
    LEFT JOIN also catches a tracked account somehow missing its sync_state row
    (add_account normally creates it). Cheap: a two-table join over a tiny registry."""
    rows = conn.execute(
        "SELECT ta.account_id FROM tracked_accounts ta"
        " LEFT JOIN sync_state ss ON ss.account_id = ta.account_id"
        " WHERE ss.last_synced_at IS NULL"
    ).fetchall()
    return [r["account_id"] for r in rows]


def maintenance_due(conn, *, now=utcnow) -> bool:
    row = conn.execute(
        "SELECT value FROM worker_meta WHERE key = 'last_maintenance_at'"
    ).fetchone()
    if row is None:
        return True
    last = row["value"]
    cutoff = (now() - timedelta(seconds=MAINTENANCE_INTERVAL_S)).isoformat()
    return last < cutoff


def run_once(conn, client, *, now=utcnow, sleep=None) -> dict:
    """Fast maintenance (if due) -> discovery -> drain until nothing is eligible
    -> baselines. The simplest shape: run it when you play, it catches up and exits.

    Baselines go last because they can exhaust the hourly API quota they share with
    match-history; run first, they left discovery nothing but 429s."""
    if maintenance_due(conn, now=now):
        log.info("run-once: maintenance is due")
        run_fast_maintenance(conn, client, now=now)

    # Discovery also writes each account's rank rows (ingest/ranks.py) from the
    # same match-history response -- no separate rank request.
    discovered = sum(discover_all(conn, client, now=now).values())
    worker = DrainWorker(conn, client, now=now, sleep=sleep)
    steps = worker.drain()
    # Every run, not just when maintenance is due: spans and failed calls track
    # their own due times, so a rebuild cut short by a 429 resumes on the next run.
    refresh_baselines(conn, client, now=now)
    retry_failed_baselines(conn, client, now=now)
    log.info("run-once: discovered %d, drained %d", discovered, steps)
    return {"discovered": discovered, "drained": steps}


def run_daemon(conn, client, *, now=utcnow, sleep=time.sleep, max_iterations=None) -> None:
    """Persistent shape: discovery every 30 min, drain continuously, nightly
    maintenance. Crash-safe — all progress is in the database, so killing and
    restarting resumes exactly where it left off."""
    worker = DrainWorker(conn, client, now=now, sleep=sleep)
    iterations = 0
    log.info("daemon started")
    try:
        while max_iterations is None or iterations < max_iterations:
            iterations += 1

            # Liveness signal for the container healthcheck: refreshed every pass,
            # including idle ones, so a healthy-but-idle daemon still looks alive.
            _touch_heartbeat()

            # Last-resort guard: a single unexpected exception in one iteration
            # (a bug, an exotic API response a handler missed) must NOT kill the
            # daemon, which would halt ingestion until someone notices. Log the
            # traceback, back off, and move on -- crash-safety (all progress is in
            # the DB) means the next iteration resumes cleanly. KeyboardInterrupt
            # is a BaseException, so it slips past `except Exception` and reaches
            # the outer handler for a clean shutdown.
            try:
                # Only the FAST maintenance runs on the nightly schedule; the
                # ~470-call baseline refresh is chunked into the idle branch
                # below so it can never block user-facing draining.
                if maintenance_due(conn, now=now):
                    run_fast_maintenance(conn, client, now=now)

                # Discovery is now per-iteration but self-throttled: discover_due
                # visits only accounts whose next_discovery_at has lapsed (or that
                # the web process flagged in discovery_requests), so an idle
                # account is checked every 6-24 h instead of every 30 min. The due
                # query is one cheap indexed SELECT, so running it each iteration
                # is what lets a web-side request be picked up on the very next
                # pass rather than waiting out a timer.
                discover_due(conn, client, now=now)

                # Immediate pickup of freshly imported accounts: don't make a brand-
                # new account wait up to 30 min for the discovery timer. Runs AFTER
                # the timed block so on the cycle discover_all just ran (which stamps
                # last_synced_at for everyone) this query finds nothing and no history
                # is fetched twice. discover_account stamps last_synced_at, so each
                # new account is picked up exactly once.
                for account_id in _never_synced_accounts(conn):
                    discover_account(conn, client, account_id, now=now)

                if worker.step() is None:
                    # Nothing eligible to drain. Use the idle gap for at most ONE
                    # due baseline span (~36 calls), then loop again immediately:
                    # new drain work gets noticed right away, and a fresh
                    # database's full baseline rebuild converges over its idle
                    # gaps one span at a time (baseline_refresh_state records
                    # per-era progress, so this is resumable by construction).
                    # With no span due, retry a chunk of failed calls instead.
                    if (refresh_baselines(conn, client, now=now, max_spans=1) == 0
                            and retry_failed_baselines(conn, client, now=now,
                                                       max_calls=BASELINE_RETRY_CHUNK) == 0):
                        # Queue empty and nothing due: idle a minute.
                        sleep(IDLE_SLEEP_S)
            except Exception:
                log.exception("daemon iteration failed; backing off %ds", UNEXPECTED_ERROR_SLEEP_S)
                # The failed iteration may have left a write transaction open;
                # sleeping on it would hold SQLite's write lock (blocking every API
                # write) for the whole backoff. Its unfinished work is redone later.
                conn.rollback()
                sleep(UNEXPECTED_ERROR_SLEEP_S)
    except KeyboardInterrupt:
        log.info("daemon stopped (keyboard interrupt)")
