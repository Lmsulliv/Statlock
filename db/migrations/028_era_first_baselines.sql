-- Schema v28: baseline keys that match how the baselines are read, and fewer indexes.
--
-- Every baseline query names a snapshot and its eras, but both keys began with
-- (snapshot, hero, ...), so reading one era walked every era's rows. The new keys put
-- the era second. SQLite can't ALTER a key, so both tables are rebuilt.
--
-- WITHOUT ROWID keeps the rows in the key's own order instead of in a second tree that
-- the key points into: a range of the key is then a single run of pages, and the key is
-- stored once instead of twice.
--
-- Every row is copied, older snapshots included. No query reads those (all of them take
-- the newest snapshot), but they cost nothing now that the snapshot leads the key.

CREATE TABLE baseline_hero_matchups_new (
    snapshot_id     INTEGER NOT NULL,
    era_id          INTEGER NOT NULL DEFAULT 0,   -- 0 = all-time
    same_lane       INTEGER NOT NULL DEFAULT 0,   -- 0 = overall, 1 = same-lane
    badge_min       INTEGER NOT NULL DEFAULT 0,
    badge_max       INTEGER NOT NULL DEFAULT 116,
    hero_id         INTEGER NOT NULL,
    enemy_hero_id   INTEGER NOT NULL,
    wins            INTEGER NOT NULL,
    matches         INTEGER NOT NULL,
    fetched_at      TEXT NOT NULL,
    PRIMARY KEY (snapshot_id, era_id, same_lane, badge_min, badge_max, hero_id, enemy_hero_id)
) WITHOUT ROWID;

INSERT INTO baseline_hero_matchups_new
    (snapshot_id, era_id, same_lane, badge_min, badge_max, hero_id, enemy_hero_id, wins, matches, fetched_at)
SELECT snapshot_id, era_id, same_lane, badge_min, badge_max, hero_id, enemy_hero_id, wins, matches, fetched_at
FROM baseline_hero_matchups
ORDER BY snapshot_id, era_id, same_lane, badge_min, badge_max, hero_id, enemy_hero_id;

DROP TABLE baseline_hero_matchups;
ALTER TABLE baseline_hero_matchups_new RENAME TO baseline_hero_matchups;

CREATE TABLE baseline_hero_item_stats_new (
    snapshot_id     INTEGER NOT NULL,
    era_id          INTEGER NOT NULL DEFAULT 0,   -- 0 = all-time
    hero_id         INTEGER NOT NULL,
    item_id         INTEGER NOT NULL,
    badge_min       INTEGER NOT NULL DEFAULT 0,
    badge_max       INTEGER NOT NULL DEFAULT 116,
    wins            INTEGER NOT NULL,
    matches         INTEGER NOT NULL,
    avg_purchase_s  REAL,
    fetched_at      TEXT NOT NULL,
    PRIMARY KEY (snapshot_id, era_id, hero_id, item_id, badge_min, badge_max)
) WITHOUT ROWID;

INSERT INTO baseline_hero_item_stats_new
    (snapshot_id, era_id, hero_id, item_id, badge_min, badge_max, wins, matches, avg_purchase_s, fetched_at)
SELECT snapshot_id, era_id, hero_id, item_id, badge_min, badge_max, wins, matches, avg_purchase_s, fetched_at
FROM baseline_hero_item_stats
ORDER BY snapshot_id, era_id, hero_id, item_id, badge_min, badge_max;

DROP TABLE baseline_hero_item_stats;
ALTER TABLE baseline_hero_item_stats_new RENAME TO baseline_hero_item_stats;

-- Indexes that repeat the start of another one on the same table, so any lookup they
-- serve is served by the other.
DROP INDEX idx_ls_match_slot;       -- the key of laning_stats
DROP INDEX idx_dts_match_victim;    -- the start of damage_taken_sources' key
DROP INDEX idx_mp_account;          -- the start of idx_mp_account_match
-- No query looks abilities up by account: they are always reached from a match.
DROP INDEX idx_ae_account_hero;
