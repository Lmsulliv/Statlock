"""Stats a game mode does not report (Street Brawl, game_mode 4).

Street Brawl sends `denies` as a placeholder 0 on the flat player field, on
every stats[] snapshot, and on match-history rows (docs/api-findings.md,
"Street Brawl"). A 0 is a claim and a NULL is an admission, so each layer that
receives that 0 must store or return NULL instead. Normal mode's genuine zeros
must stay 0.

The Brawl fixture is real match 136494270, trimmed from the local archive (no
API call). Hard rule 3 holds: every test is a pure parse, a local-SQLite read,
or a FakeClient discovery; the autouse _no_network fixture blocks urlopen.

Covers ingestion-spec scenarios 15-18 and presentation-spec scenario 10.
"""
import copy
import json

import pytest
from fastapi.testclient import TestClient

from api import match_detail, service
from api.app import app
from api.scope import make_scope
from ingest.accounts import add_account
from ingest.discovery import discover_account
from ingest.parse import derive_laning_stats, insert_match, parse_metadata
from ingest.reprocess import reprocess_archive
from tests.fakes import FakeClient, ManualNow, fixture_text, load_fixture, ok
from tracker.db import connect
from tracker.migrate import migrate

BRAWL_MATCH = 136494270
NORMAL_TWIN = 136494271        # the same body re-keyed as a Normal match
OWNER = 926300724              # the tracked account who played the Brawl fixture
HISTORY_ME = 891231519         # owner of the recorded match-history fixture
HISTORY_BRAWL = 86704689       # that fixture's game_mode 4 row (denies 0)
WHEN = "2026-11-13T00:00:00+00:00"


def brawl_meta() -> dict:
    return load_fixture(f"match_metadata_brawl_{BRAWL_MATCH}.json")


def normal_twin_meta() -> dict:
    """The Brawl body as if it were a Normal match: same zeros, different mode.
    Its denies 0 must survive, which proves the rule keys on mode alone."""
    meta = copy.deepcopy(brawl_meta())
    meta["match_info"]["match_id"] = NORMAL_TWIN
    meta["match_info"]["game_mode"] = 1
    return meta


def shop_ids(meta: dict) -> set[int]:
    # The fixture keeps only shop entries, so every item id is a purchase.
    return {e["item_id"] for p in meta["match_info"]["players"] for e in p["items"]}


def seed_reference(conn, meta: dict) -> None:
    for hid in {p["hero_id"] for p in meta["match_info"]["players"]}:
        conn.execute("INSERT OR IGNORE INTO heroes(hero_id, name, fetched_at)"
                     " VALUES (?, ?, 't')", (hid, f"Hero{hid}"))
    for iid in shop_ids(meta):
        conn.execute("INSERT OR IGNORE INTO items(item_id, name, fetched_at)"
                     " VALUES (?, ?, 't')", (iid, f"Item{iid}"))
    conn.commit()


def ingest(conn, meta: dict) -> None:
    seed_reference(conn, meta)
    parsed = parse_metadata(meta, json.dumps(meta), shop_ids(meta), None, WHEN)
    with conn:
        insert_match(conn, parsed)


def denies_by_slot(conn, match_id: int) -> dict:
    return {r["player_slot"]: r["denies"] for r in conn.execute(
        "SELECT player_slot, denies FROM match_players WHERE match_id = ?", (match_id,))}


# ── Scenario 15: ingest stores Brawl denies NULL, everything else as sent ─────

def test_parse_brawl_denies_is_null_other_stats_as_sent():
    meta = brawl_meta()
    parsed = parse_metadata(meta, json.dumps(meta), shop_ids(meta), None, WHEN)
    raw = {p["player_slot"]: p for p in meta["match_info"]["players"]}

    assert len(parsed.players) == 8
    for row in parsed.players:
        sent = raw[row["player_slot"]]
        last = sent["stats"][-1]
        assert sent["denies"] == 0          # the placeholder the API sends...
        assert row["denies"] is None        # ...is stored as "not tracked"
        assert (row["kills"], row["deaths"], row["assists"]) == (
            sent["kills"], sent["deaths"], sent["assists"])
        assert row["net_worth"] == sent["net_worth"]
        assert row["last_hits"] == sent["last_hits"]
        assert row["player_damage"] == last["player_damage"]
        assert row["obj_damage"] == last["boss_damage"]
        assert row["healing"] == last["player_healing"]
        assert row["player_damage_taken"] == last["player_damage_taken"]
    assert len(parsed.purchases) == sum(len(p["items"]) for p in raw.values()) > 0


def test_insert_brawl_match_stores_null_denies(db):
    ingest(db, brawl_meta())
    assert set(denies_by_slot(db, BRAWL_MATCH).values()) == {None}


def test_normal_match_keeps_its_genuine_zero_denies(db):
    ingest(db, normal_twin_meta())
    assert set(denies_by_slot(db, NORMAL_TWIN).values()) == {0}


# ── Scenario 16: laning_stats denies NULL under Brawl ────────────────────────

def test_brawl_laning_denies_is_null():
    rows = derive_laning_stats(brawl_meta())
    assert len(rows) == 8                       # every player has a lane-end mark
    assert {r[4] for r in rows} == {None}       # (match, slot, nw, lh, DENIES, at)
    assert all(r[2] is not None for r in rows)  # net worth at the mark still read


def test_normal_laning_denies_keeps_zero():
    rows = derive_laning_stats(normal_twin_meta())
    assert {r[4] for r in rows} == {0}


# ── Scenario 17: discovery stores Brawl summary denies NULL ──────────────────

def test_discovery_brawl_summary_denies_is_null_normal_zero_kept(db):
    history = json.loads(fixture_text(f"match_history_{HISTORY_ME}.json"))
    normal = next(r for r in history if r["game_mode"] == 1)
    zero_normal = {**normal, "match_id": normal["match_id"] + 1, "denies": 0}
    rows = history + [zero_normal]
    assert next(r for r in rows if r["match_id"] == HISTORY_BRAWL)["denies"] == 0

    now = ManualNow()
    add_account(db, HISTORY_ME, is_self=True, now=now)
    client = FakeClient()
    client.add(f"/v1/players/{HISTORY_ME}/match-history", ok(json.dumps(rows)))
    discover_account(db, client, HISTORY_ME, now=now)

    stored = {r["match_id"]: r["denies"] for r in db.execute(
        "SELECT match_id, denies FROM account_match_summaries WHERE account_id = ?",
        (HISTORY_ME,))}
    assert stored[HISTORY_BRAWL] is None
    assert stored[zero_normal["match_id"]] == 0
    assert stored[normal["match_id"]] == normal["denies"]


# ── Scenario 18: reprocess-archive corrects stored Brawl zeros ───────────────

def _store_as_old_code_did(conn) -> None:
    """Both matches plus a Brawl summary, holding the 0s the pre-fix code wrote."""
    ingest(conn, brawl_meta())
    ingest(conn, normal_twin_meta())
    conn.execute("UPDATE match_players SET denies = 0")
    conn.execute("UPDATE laning_stats SET denies = 0")
    conn.execute("INSERT INTO tracked_accounts(account_id, is_self, added_at)"
                 " VALUES (?, 1, ?)", (OWNER, WHEN))
    for mid, mode in ((555, "4"), (556, "1")):
        conn.execute(
            "INSERT INTO account_match_summaries(account_id, match_id, hero_id,"
            " start_time, game_mode, won, kills, deaths, assists, net_worth,"
            " last_hits, denies, duration_s, fetched_at)"
            " VALUES (?, ?, 1, ?, ?, 1, 1, 1, 1, 1000, 10, 0, 900, ?)",
            (OWNER, mid, WHEN, mode, WHEN))
    conn.commit()


def _snapshot(conn) -> dict:
    return {
        "players": sorted(tuple(r) for r in conn.execute(
            "SELECT match_id, player_slot, denies FROM match_players")),
        "laning": sorted(tuple(r) for r in conn.execute(
            "SELECT match_id, player_slot, denies FROM laning_stats")),
        "summaries": sorted(tuple(r) for r in conn.execute(
            "SELECT match_id, denies FROM account_match_summaries")),
    }


def test_reprocess_archive_nulls_stored_brawl_zeros_only(db):
    _store_as_old_code_did(db)

    reprocess_archive(db)
    first = _snapshot(db)

    assert set(denies_by_slot(db, BRAWL_MATCH).values()) == {None}
    assert set(denies_by_slot(db, NORMAL_TWIN).values()) == {0}
    laning = {(m, d) for m, _, d in first["laning"]}
    assert laning == {(BRAWL_MATCH, None), (NORMAL_TWIN, 0)}
    assert first["summaries"] == [(555, None), (556, 0)]

    reprocess_archive(db)
    assert _snapshot(db) == first            # a second run changes nothing


# ── Match detail API: roster carries no Brawl placeholder ────────────────────

def test_match_detail_roster_brawl_denies_is_null():
    players = match_detail.parse_players(brawl_meta())
    assert len(players) == 8
    assert {p["denies"] for p in players} == {None}
    assert all(p["net_worth"] is not None for p in players)


def test_match_detail_roster_normal_keeps_zero():
    assert {p["denies"] for p in match_detail.parse_players(normal_twin_meta())} == {0}


# ── Presentation scenario 10: trends marks the untracked metric ──────────────

@pytest.fixture
def brawl_trends_db(tmp_path, monkeypatch):
    path = tmp_path / "brawl.db"
    conn = connect(path)
    migrate(conn)
    conn.execute("DELETE FROM patch_eras")   # no curated era: keep scope simple
    ingest(conn, brawl_meta())
    ingest(conn, normal_twin_meta())
    conn.execute("INSERT INTO tracked_accounts(account_id, is_self, added_at)"
                 " VALUES (?, 1, ?)", (OWNER, WHEN))
    conn.execute("INSERT INTO user_accounts(user_id, account_id, is_self, added_at)"
                 " VALUES (1, ?, 1, ?)", (OWNER, WHEN))
    conn.commit()
    monkeypatch.setenv("DEADLOCK_DB", str(path))
    return conn


def _by_key(result: dict) -> dict:
    return {m["key"]: m for m in result["metrics"]}


def test_trends_brawl_denies_untracked_with_no_numbers(brawl_trends_db):
    body = TestClient(app).get("/api/trends?game_mode=4").json()
    metrics = _by_key(body)

    denies = metrics["denies"]
    assert denies["tracked"] is False
    assert denies["baseline"] is None
    assert denies["points"] and all(p["value"] is None for p in denies["points"])

    for key, m in metrics.items():
        if key == "denies":
            continue
        assert m["tracked"] is True, key
    assert metrics["player_damage"]["points"][-1]["value"] is not None
    assert metrics["kills"]["points"][-1]["value"] is not None


def test_trends_normal_every_metric_tracked_zero_kept(brawl_trends_db):
    result = service.trends(brawl_trends_db, make_scope(game_mode="1"))
    metrics = _by_key(result)
    assert all(m["tracked"] is True for m in metrics.values())
    assert metrics["denies"]["points"][-1]["value"] == 0
