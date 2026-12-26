-- Schema v26: what the item page needs. Purely additive.

-- Descriptive item fields, all from the /v1/assets/items response already fetched
-- nightly. NULL until the next assets refresh fills them in.
ALTER TABLE items ADD COLUMN cost INTEGER;          -- souls
ALTER TABLE items ADD COLUMN is_active INTEGER;     -- 0/1
ALTER TABLE items ADD COLUMN is_disabled INTEGER;   -- 0/1; 1 = no longer in the shop
ALTER TABLE items ADD COLUMN details_json TEXT;     -- plain-text tooltip sections (data-model.md)

CREATE TABLE item_components (
    item_id           INTEGER NOT NULL REFERENCES items(item_id),
    component_item_id INTEGER NOT NULL REFERENCES items(item_id),
    PRIMARY KEY (item_id, component_item_id)
);

-- Games each hero played, at the grain of baseline_hero_item_stats: the denominator
-- that turns its purchase counts into a buy rate.
CREATE TABLE baseline_hero_totals (
    snapshot_id INTEGER NOT NULL,
    hero_id     INTEGER NOT NULL,
    era_id      INTEGER NOT NULL,   -- patch_eras.era_id, or 0 = all-time (so no FK)
    badge_min   INTEGER NOT NULL,
    badge_max   INTEGER NOT NULL,
    wins        INTEGER NOT NULL,
    matches     INTEGER NOT NULL,
    fetched_at  TEXT NOT NULL,
    PRIMARY KEY (snapshot_id, era_id, badge_min, badge_max, hero_id)
);

-- Eras already marked refreshed would not come due again for up to a month, so queue
-- just their new call as a due retry (one per era; badge_min 0 = covers every bracket).
INSERT INTO baseline_fetch_failures
    (era_id, endpoint, badge_min, same_lane, attempts, next_retry_at)
SELECT era_id, 'hero-stats', 0, 0, 0, '1970-01-01T00:00:00+00:00'
FROM baseline_refresh_state;
