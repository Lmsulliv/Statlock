# Deadlock Stat Tracker: MVP Data Model

Scope of this document: the storage layer for the MVP slice — match ingestion, personal matchup win rates with proper confidence intervals, and personal-vs-global deltas. SQLite dialect, but nothing here is SQLite-specific enough to block a later move to Postgres.

## Design principles

1. **Store raw, derive everything else.** Every API response gets archived as raw JSON alongside the normalized columns. When you add a feature later (death timing, soul curves) you re-derive from local data instead of re-fetching, which matters given the rate limits you're already fighting on match report uploads.
2. **Matches are immutable, baselines are snapshots.** A finished match never changes, so the match tables are append-only. Global analytics *do* change as the API accumulates data, so baselines are versioned snapshots with a fetched_at timestamp.
3. **Store at the finest granularity, scope at query time.** Every match records its exact game build, and every player row records their badge at match time. Patch era and rank bracket are then just `WHERE` clauses, so the UI can open on all time and all ranks while "current era at my rank," or any custom era or rank range, remains one filter change away. Nothing is pre-bucketed.
4. **Aggregates are computed at query time, not stored.** Your personal dataset is small (hundreds of matches, not millions). Views and application code can compute matchup tables on the fly, which means no cache invalidation bugs.

---

## Reference tables (from the Assets API)

```sql
CREATE TABLE heroes (
    hero_id      INTEGER PRIMARY KEY,
    name         TEXT NOT NULL,
    image_url    TEXT,
    fetched_at   TEXT NOT NULL          -- ISO 8601
);

CREATE TABLE items (
    item_id      INTEGER PRIMARY KEY,
    name         TEXT NOT NULL,
    tier         INTEGER,               -- soul cost tier
    slot_type    TEXT,                  -- weapon / vitality / spirit
    image_url    TEXT,
    fetched_at   TEXT NOT NULL,
    -- schema v26; all NULL until the next assets refresh after the migration
    cost         INTEGER,               -- souls
    is_active    INTEGER,               -- 1 = has an active ability to press
    is_disabled  INTEGER,               -- 1 = no longer in the shop (kept for old matches)
    details_json TEXT                   -- what the item does; see "Item details"
);

CREATE TABLE item_components (          -- schema v26; what an item is built from
    item_id           INTEGER NOT NULL REFERENCES items(item_id),
    component_item_id INTEGER NOT NULL REFERENCES items(item_id),
    PRIMARY KEY (item_id, component_item_id)
);

CREATE TABLE patch_eras (
    era_id       INTEGER PRIMARY KEY AUTOINCREMENT,
    label        TEXT NOT NULL,         -- e.g. "Urn rework era"
    started_at   TEXT NOT NULL,         -- era covers [started_at, next era's)
    UNIQUE (started_at)
);

CREATE TABLE abilities (               -- schema v21; hero abilities from /v1/assets/items
    ability_id   INTEGER PRIMARY KEY,   -- assets id where type=="ability"
    name         TEXT NOT NULL,
    ability_type TEXT,                  -- slot: signature / ultimate / innate / …
    image_url    TEXT,
    fetched_at   TEXT NOT NULL
);

CREATE TABLE ranks (                    -- schema v22: one ladder per rank system
    rank_system  TEXT NOT NULL CHECK (rank_system IN ('legacy', 'seasonal')),
    tier         INTEGER NOT NULL,      -- 0 Obscurus .. 11 Eternus
    name         TEXT NOT NULL,
    color        TEXT,                  -- hex accent; badge art is derived, not stored
    fetched_at   TEXT NOT NULL,
    PRIMARY KEY (rank_system, tier)
);

CREATE TABLE ranked_seasons (           -- schema v22; seeded by migration
    slug         TEXT PRIMARY KEY,      -- 'legacy', 'beta-season-1', ...
    label        TEXT NOT NULL,
    rank_system  TEXT NOT NULL CHECK (rank_system IN ('legacy', 'seasonal')),
    started_at   TEXT NOT NULL UNIQUE   -- covers [started_at, next started_at)
);

```

The worker's nightly maintenance refreshes heroes, items and abilities; `statlock refresh-assets` does it by hand.

**Eras, not builds, are the analytical unit.** Deadlock ships minor builds constantly in early access, and treating each one as a fresh meta would shred your sample sizes for no benefit. An *era* is a manually curated span of time judged to share the same meta: when a significant gameplay patch lands, add one `patch_eras` row. Match metadata carries no game version (api-findings), so a match gets its era from its `start_time`. Matches keep that time exactly, so if a patch turns out to have mattered more than you thought, you redraw the era boundaries and every stat recomputes. Analytics queries filter and group by `era_id` by default.

**Rank systems and ranked seasons.** A badge (`tier*10 + subtier`) means different
things before and after the Jul 30 2026 Matchmaking Update. For example, badge 55
is Ritualist 5 in the `legacy` ladder and Mystic 5 in the `seasonal` ladder
(api-findings "Ranked seasons and rank systems"). So `ranks` holds one row per
`(rank_system, tier)`:

- **Writers:** `refresh_assets` only ever writes `seasonal`. Migration 022 seeded
  `legacy` from the last archived pre-cutover `/v1/assets/ranks` response, and
  nothing overwrites it.
- **Seasons:** each `ranked_seasons` row says which ladder it uses:
  - `legacy` from 2024-10-10
  - Beta Season 1 from 2026-07-30T17:00Z
  - Beta Season 2 from 2026-11-05T20:00Z

  The Beta dates are the API's own `/v1/assets/ranked-seasons` values.
- **The one season lookup:** `api::service::ranks::season_for(seasons, at)` is the
  only code that interprets season dates. It compares parsed instants, not
  strings.
- **Naming a badge:** a rank point is always named in the ladder of the season
  its own timestamp falls in.
- **Naming a badge range:** a range covers many games, so it is named in every ladder
  in use while they were played, the newest first and the older one with the date it
  changed. Stored baselines only know their era, so the era's dates decide. The live
  "Bought against" population knows its matches, so the dates of its ranked matches
  decide. Dates no ladder covers fall back to the current one.
- **Points before the first season** belong to no season and are left out of the
  rank series.
- **Never compared across systems:** badges from different rank systems aren't
  one scale, so nothing joins them. The rank chart draws each system as its own
  line (presentation-spec, Overview), and a season's peak is taken within that
  season only.
- **Adding a season:** one `INSERT` in a new migration.

### Item details (schema v26)

`items.details_json` is an ordered list of tooltip sections, or NULL when the item
has neither text nor stats:

```json
[{"type": "active", "text": ["Become immune to ..."],
  "stats": [{"label": "Duration", "value": "4.5s"}]}]
```

- `type` is `innate`, `passive`, `active` or null, as the API labels it.
- **Text** comes from `tooltip_sections` and from `description`, because neither is
  complete. Description text no section already carries becomes its own section, first.
- **Stats** are the properties the tooltip names, in its order, already formatted for
  display. A property that is missing, unlabelled, not a number, zero, or at its
  `disable_value` is left out. So are the tooltip's status-effect icons (Stun, Silenced),
  which have no value.
- **Markup is removed once, on load**, by `crates/tracker/src/markup.rs`. Everything downstream
  handles plain text, so the frontend renders it as text and never as HTML. `<br>`
  becomes a newline. Inline SVG is dropped. An image becomes its `alt` text, unless the
  words right after it already say the same thing.
- An item with no text has its stats and nothing else. Nothing is written by hand.

Components arrive as `class_name`s and are resolved to ids within the same response. A
name that doesn't resolve is logged and left out.

## Core match tables

```sql
CREATE TABLE matches (
    match_id        INTEGER PRIMARY KEY,
    start_time      TEXT NOT NULL,
    duration_s      INTEGER NOT NULL,
    game_mode       TEXT,
    winning_team    INTEGER NOT NULL,   -- 0 = Amber, 1 = Sapphire
    era_id          INTEGER REFERENCES patch_eras(era_id),   -- from start_time
    average_badge_team0   INTEGER,      -- team 0 average rank if provided
    average_badge_team1   INTEGER,      -- team 1 average rank if provided
    raw_json        TEXT NOT NULL,      -- full metadata response, archived (see note)
    ingested_at     TEXT NOT NULL
);
```

> **`raw_json` storage.** This column IS the raw archive for a successful metadata
> response (hard rule 2, as amended — the body is no longer duplicated into
> `raw_api_responses`, whose bodies are compressed the same way). It is stored **zlib-compressed** (a metadata body is
> 1.2–1.6 MB): the value is written as a BLOB even though the column type is
> `TEXT`, which SQLite's dynamic typing allows with no migration. Legacy rows
> predating compression remain plain TEXT; the `compress-raw-json` maintenance
> task converts them one by one. Always read this column through
> `tracker::rawstore::load`, which transparently handles both forms —
> **SQL-level `json_each(raw_json)` / `json_extract` no longer work on compressed
> rows.** Migration 005 (which walks `raw_json` in SQL) is unaffected: it only
> runs when upgrading a schema <5 database, which predates compression.

```sql
CREATE TABLE match_players (
    match_id        INTEGER NOT NULL REFERENCES matches(match_id),
    player_slot     INTEGER NOT NULL,   -- 1..12, always present, unique per match
    account_id      INTEGER NOT NULL,   -- 0 for private profiles (anonymized);
                                        -- NOT unique within a match
    hero_id         INTEGER NOT NULL REFERENCES heroes(hero_id),
    team            INTEGER NOT NULL,
    lane            INTEGER,               -- if metadata provides assigned lane
    kills           INTEGER,
    deaths          INTEGER,
    assists         INTEGER,
    net_worth       INTEGER,            -- final souls
    last_hits       INTEGER,
    denies          INTEGER,            -- NULL when the mode doesn't report it (Street Brawl; crates/tracker/src/modes.rs)
    player_damage   INTEGER,
    obj_damage      INTEGER,
    healing         INTEGER,
    player_damage_taken INTEGER,        -- net damage taken, last stats[] entry (schema v15)
    won             INTEGER NOT NULL,   -- denormalized: team == winning_team
    PRIMARY KEY (match_id, player_slot)
);

CREATE TABLE account_rank_history ( -- Tracked accounts only; per-player ranks for
-- other lobby members don't exist (see api-findings.md). Since Nov 2026 discovery
-- writes it from match-history's ranked_display_badge (Ranked games, badge > 0).
-- Older rows came from the removed mmr-history endpoint; the legacy-ladder rows
-- exist ONLY here (the API no longer serves them) and are never overwritten.
    account_id   INTEGER NOT NULL,
    match_id     INTEGER NOT NULL,
    badge        INTEGER,
    recorded_at  TEXT,                  -- schema v14: the match's start_time (ISO)
    PRIMARY KEY (account_id, match_id)
);

CREATE INDEX idx_mp_account_match ON match_players(account_id, match_id);  -- replaced idx_mp_account in v28
CREATE INDEX idx_mp_hero    ON match_players(hero_id);

CREATE TABLE match_item_purchases (
    match_id        INTEGER NOT NULL,
    player_slot     INTEGER NOT NULL,
    account_id      INTEGER NOT NULL,   -- kept for convenience; not part of the key
    item_id         INTEGER NOT NULL REFERENCES items(item_id),
    purchase_time_s INTEGER,            -- seconds into match, NULL if unknown
    sold_time_s     INTEGER DEFAULT 0,  -- seconds into match; 0 = never sold
    PRIMARY KEY (match_id, player_slot, item_id),
    FOREIGN KEY (match_id, player_slot)
        REFERENCES match_players(match_id, player_slot)
);
```

Notes:

- **`player_slot`, not `account_id`, is the per-match player key.** Players with
  private profiles return `account_id = 0`, and a single match can hold up to six
  of them, so `account_id` is not unique within a match and cannot identify a
  player. `player_slot` (1–12) is the only field the API guarantees present and
  unique per match — it is the honest match-local identity, and `death_details`
  reference killers by `killer_player_slot`, so kill attribution needs it too.
  Anonymized players (`account_id = 0`) are *excluded* from recurring co-player
  counts (not real people, and all of a lobby's zeros would collapse into one
  inflated group) but *kept* in hero matchups (an anonymized opponent still
  piloted a known hero). `account_id` stays on both tables for convenience.
- `won` is technically redundant but it appears in nearly every analytical query, so denormalizing it is worth it.
- `match_players` holds all 12 players, not just you. That single decision is what makes matchup analysis, lane opponent analysis, and party detection possible without re-fetching anything.
- Column availability depends on what the match metadata endpoint actually returns for each field. Treat the nullable columns as best-effort and lean on `raw_json` for anything missed at first pass.
- The live schema is `db/schema.sql` plus `db/migrations/`. Where this document
  and those files disagree, the files are right and the document needs fixing.

## Global baselines (from the Analytics API)

```sql
-- Schema v28. The keys start with what every read names, the snapshot and its eras.
-- WITHOUT ROWID stores the rows in key order (see "Baseline keys" below).
CREATE TABLE baseline_hero_matchups (
    snapshot_id     INTEGER NOT NULL,
    era_id          INTEGER NOT NULL DEFAULT 0,   -- 0 = all-time baseline
    same_lane       INTEGER NOT NULL DEFAULT 0,   -- 0 = overall, 1 = same-lane
    badge_min       INTEGER NOT NULL DEFAULT 0,   -- one decade bracket of badges
    badge_max       INTEGER NOT NULL DEFAULT 116,
    hero_id         INTEGER NOT NULL,
    enemy_hero_id   INTEGER NOT NULL,
    wins            INTEGER NOT NULL,
    matches         INTEGER NOT NULL,   -- sample size: keep it, never store only the %
    fetched_at      TEXT NOT NULL,
    PRIMARY KEY (snapshot_id, era_id, same_lane, badge_min, badge_max, hero_id, enemy_hero_id)
) WITHOUT ROWID;

CREATE TABLE baseline_hero_item_stats (
    snapshot_id     INTEGER NOT NULL,
    era_id          INTEGER NOT NULL DEFAULT 0,
    hero_id         INTEGER NOT NULL,
    item_id         INTEGER NOT NULL,
    badge_min       INTEGER NOT NULL DEFAULT 0,
    badge_max       INTEGER NOT NULL DEFAULT 116,
    wins            INTEGER NOT NULL,
    matches         INTEGER NOT NULL,
    avg_purchase_s  REAL,               -- purchase timing baseline
    fetched_at      TEXT NOT NULL,
    PRIMARY KEY (snapshot_id, era_id, hero_id, item_id, badge_min, badge_max)
) WITHOUT ROWID;

-- v26: how many games each hero played. The denominator of an item's buy rate.
CREATE TABLE baseline_hero_totals (
    snapshot_id     INTEGER NOT NULL,
    hero_id         INTEGER NOT NULL,
    era_id          INTEGER NOT NULL,   -- 0 = all-time
    badge_min       INTEGER NOT NULL,   -- same decade brackets as the item baselines
    badge_max       INTEGER NOT NULL,
    wins            INTEGER NOT NULL,
    matches         INTEGER NOT NULL,
    fetched_at      TEXT NOT NULL,
    PRIMARY KEY (snapshot_id, era_id, badge_min, badge_max, hero_id)
);

CREATE TABLE baseline_snapshots (
    snapshot_id     INTEGER PRIMARY KEY AUTOINCREMENT,
    fetched_at      TEXT NOT NULL,
    notes           TEXT
);

-- v25: individual analytics calls that failed and are waiting to be retried.
-- A success deletes the row. No FK: era_id 0 is the all-time sentinel.
CREATE TABLE baseline_fetch_failures (
    era_id          INTEGER NOT NULL,
    endpoint        TEXT NOT NULL,      -- 'hero-counter-stats' | 'item-stats' | 'hero-stats'
    badge_min       INTEGER NOT NULL,   -- lower edge of the decade bracket; 0 for hero-stats,
                                        -- whose one call covers every bracket
    same_lane       INTEGER NOT NULL,   -- 0/1; always 0 for item-stats
    attempts        INTEGER NOT NULL,
    next_retry_at   TEXT NOT NULL,      -- 1 h after the first failure, doubling to 24 h
    PRIMARY KEY (era_id, endpoint, badge_min, same_lane)
);
```

Two rules here. First: **store wins and matches, never just a win rate.** You need the raw counts to compute confidence intervals and to do Bayesian shrinkage of your personal stats toward the global prior. A percentage alone throws that information away.

Second, and it's the same idea wearing different clothes: **fetch baselines at the finest rank bracket the API offers, and build coarser scopes by summing counts.** An "all ranks" baseline is `SUM(wins) / SUM(matches)` across brackets; an "Archon through Oracle" baseline is the same sum over a subset. This only works because rule one preserved the counts, and it means the baseline tables support the exact same flexible scoping (single bracket, custom range, everything) as your personal data without any extra fetching.

### Baseline keys (schema v28)

Both keys used to begin `(snapshot, hero, ...)`, so reading one era of the matchups walked all of them. An index can only skip to the rows that match its *leading* columns, and every query names a snapshot and its eras, so those now lead. Matchups are read for all heroes at one lane setting, items for one hero, which decides the third column.

A normal SQLite table stores its rows by a hidden `rowid`, and its key as a second tree pointing at them. `WITHOUT ROWID` makes the key itself the storage order: the key is stored once, and a range of it is one run of pages. On a copy of the real data it was as fast as a normal table with the same key and 50 MB smaller.

Rows of older snapshots were kept. Nothing reads them (every query takes the newest snapshot), and with the snapshot first in the key they no longer slow a read.

The same migration dropped four indexes: `idx_ls_match_slot`, `idx_dts_match_victim` and `idx_mp_account` each repeated the start of a longer index on the same table, and no query looked anything up by `idx_ae_account_hero`.

The worker's nightly maintenance runs `PRAGMA optimize`, which keeps the counts SQLite's query planner uses to choose between indexes (ingestion-spec, Loop 3).

### Buy rate: the denominator (schema v26)

The share of a hero's games in which an item was bought is

    buy rate = SUM(baseline_hero_item_stats.matches) / SUM(baseline_hero_totals.matches)

summed over the same (era, bracket) pairs on both sides.

- **Source.** `hero-stats?bucket=avg_badge`, one call per era span, its per-badge rows
  summed into the decade brackets. Spike 16 found those sums identical to the bracketed
  calls for every hero (api-findings, "Hero totals"). The ~15% loss of single-badge
  *filters* does not apply: bucketing groups every match, it doesn't filter.
- **Same brackets on both sides.** A pair counts only if it has item rows *and* hero
  totals. If its item call failed, its games are left out of the denominator too;
  otherwise a failed call would look like nobody buying the item. The read function
  returns the pairs it used, and the pairs it skipped because one side was missing. A pair
  with neither side is in neither list, so compare `used` with the scope to find it.
- **No item row does not mean zero.** The API omits a (hero, item) pair with under 20
  matches in a bracket. A hero with no row in any used bracket has unknown buyers (null),
  never 0. When only some brackets are missing, the count is low by under 20 for each.
- **Badges 0-9 are always left out.** `hero-stats` counts games with no recorded rank as
  badge 0, and `item-stats` returns nothing for them (api-findings, "Hero totals"). That
  bracket has hero totals and never item rows, so it is reported as skipped for good.
- **Ranking heroes** (`stats::items::rank_status`). A hero with fewer than `BASELINE_FLOOR`
  games is `too_few_games` and gets no rate. A hero whose buyers are unknown is
  `few_purchases`, never 0%. The rest are `ranked`, by buy rate, then games, then name.
- **Purchase time** is `avg_purchase_s` weighted by buyers over the same `used` pairs. It
  is a mean; the API gives no median.
- **A player's own buy rate** is the games in which they bought the item over all their
  *analyzed* games on that hero at the scope. A discovery summary records no purchases, so
  counting it would read as "didn't buy". Buying an item twice in one game counts once.
  It is a yes/no per game, so it gets the Wilson interval. It gets no verdict: buying an
  item more or less often than others is neither a strength nor a weakness.
- **Matchups are not a source.** `baseline_hero_matchups` omits small pairs too.
- **The two sides can differ in age.** A failed call keeps its old rows, so for the open
  era one side may be some days older than the other. The rate is capped at 1.

### Popular items bought less often (slice 3.4)

Which popular items a player buys clearly less often on a hero than the scope's baseline
population does (`crates/stats/src/items.rs`). It describes a difference. It is not advice to buy
the item, and gets no verdict, for the reason given under "A player's own buy rate".

- **Popular** (`is_popular`): bought in at least `POPULAR_SHARE` (40%) of the hero's
  baseline games, using the buy rate above and so its `used` brackets. On the dev DB
  (2026-12) that is 8 to 19 items for the heroes checked. The hero needs `BASELINE_FLOOR`
  baseline games.
- **Clearly less** (`bought_clearly_less`): the player's whole 95% Wilson interval lies
  below the population rate, **and** their own rate is at most half of it
  (`CLEARLY_LESS_RATIO`). The interval rules out chance; the ratio rules out a gap that is
  real but small, which many games would otherwise surface.
- **Minimum** (`games_to_compare`): `MIN_GAMES_TO_COMPARE` (10) analyzed games on the
  hero. Below 6 games even a never-bought item at 40% has an interval reaching past 40%,
  so an empty list would mean nothing.
- **Left out:** disabled items, and items with only an internal name.
- **Many comparisons.** There is no correction. For a player who truly buys like the
  population, the chance of listing one given popular item averages 1.5% at 10 games
  (4.8% at worst) and 0.5% at 20. Without the ratio it is about 3% at every size.

Its limits:

- **Era and rank mix.** The population rate is the scope's plain one, the same number the
  item page shows. Over several eras, the player's games may fall in different ones from
  the population's. On the dev DB (2026-12), at all time and with only badges 110-116
  fetched, 13 of 40 listed items no longer qualified once the population was weighted by
  the player's own era mix. The screen says so whenever the baseline covers several eras.
- **An item missing from the reference data is not listed**, because it has no name or page.

Redrawing era boundaries triggers a re-bin: a single UPDATE recomputing era_id from start_time, no re-ingestion

## Ingestion state

```sql
CREATE TABLE tracked_accounts (
    account_id      INTEGER PRIMARY KEY,
    display_name    TEXT,
    is_self         INTEGER DEFAULT 0,
    added_at        TEXT NOT NULL
);

CREATE TABLE sync_state (
    account_id          INTEGER PRIMARY KEY REFERENCES tracked_accounts(account_id),
    last_match_id       INTEGER,        -- high-water mark for incremental pulls
    last_synced_at      TEXT,
    last_drained_at     TEXT,           -- v18: round-robin fairness cursor; the
                                        -- drain loop serves the owning account
                                        -- least recently stamped here
    next_discovery_at   TEXT            -- v20: activity-aware discovery cadence.
                                        -- When this account is next due for a
                                        -- discovery pass (NULL = due now). Set
                                        -- after each visit by how recently it was
                                        -- played: active 30 min / idle 6 h /
                                        -- dormant 24 h (see ingestion-spec).
    refresh_requested_at TEXT           -- v23: when an owner last pressed Refresh
                                        -- (written by the WEB process). The
                                        -- manual-refresh cooldown clock: the
                                        -- mailbox row is deleted after each visit,
                                        -- and a failed visit never stamps
                                        -- last_synced_at, so neither can hold it.
);

-- v20: web -> daemon mailbox. The web process must NEVER call the external API,
-- so a stale-account view hit inserts a row here (INSERT OR IGNORE) and the
-- daemon's next discovery pass treats the account as due, then deletes the row.
CREATE TABLE discovery_requests (
    account_id    INTEGER PRIMARY KEY REFERENCES tracked_accounts(account_id),
    requested_at  TEXT NOT NULL
);

CREATE TABLE fetch_queue (
    match_id        INTEGER PRIMARY KEY,
    discovered_at   TEXT NOT NULL,
    status          TEXT NOT NULL DEFAULT 'pending',
                    -- pending | fetched | failed | unavailable | deferred (v7)
                    -- | backfill (v18: older remainder of a first import,
                    --   drained only when nothing fresh is eligible)
    attempts        INTEGER DEFAULT 0,
    last_attempt_at TEXT,
    next_retry_at   TEXT,                        -- backoff / deferral due time
    last_error      TEXT,
    deferred_since  TEXT,                        -- v7: deferral give-up clock
    priority        INTEGER NOT NULL DEFAULT 0,  -- v18: 1 = fresh user-facing work
    discovered_for_account INTEGER               -- v18: owner for fairness; the
                                                 -- FIRST discoverer wins (INSERT
                                                 -- OR IGNORE); NULL pre-v18
);
```

This is what makes the automated, steady-pace pulling you described work. The loop is:

1. **Discover.** Hit match history for each tracked account, insert any unseen match IDs into `fetch_queue`, advance `last_match_id`. A first import queues its newest 50 as priority-1 `pending` and the rest as `backfill` (see the ingestion spec's Loop 1).
2. **Drain.** A worker pulls `pending` rows at a polite fixed rate (e.g. one metadata fetch every few seconds with jitter), writes to the match tables, and marks the row `fetched`. Selection is tiered (priority-1 fair across accounts and newest-first, then priority-0, then `deferred`, then `backfill`); see the ingestion spec's Loop 2.
3. **Retry with backoff.** Failed rows increment `attempts`; give up after N tries and mark `unavailable`. This handles the exact situation you're in now where old matches aren't fetchable yet because of Valve's match report unlock throttle. A nightly job can flip stale `unavailable` rows back to `pending`, so when you unlock more old reports, the tracker picks them up automatically with zero manual work.

### Worker bookkeeping and other tables

```sql
CREATE TABLE raw_api_responses (        -- the archive (hard rule 2)
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    url         TEXT NOT NULL,
    status_code INTEGER NOT NULL,
    body        TEXT NOT NULL,          -- zlib-compressed; read with tracker::rawstore
    fetched_at  TEXT NOT NULL
);

-- v2: progress that is neither per account nor per match, as key/value text.
CREATE TABLE worker_meta (
    key    TEXT PRIMARY KEY,
    value  TEXT
);

-- v2: patch notes that look like they start a new era, awaiting a decision.
CREATE TABLE era_candidates (
    candidate_id  INTEGER PRIMARY KEY AUTOINCREMENT,
    post_url      TEXT NOT NULL UNIQUE, -- a feed scanned twice adds a post once
    post_title    TEXT,
    posted_at     TEXT NOT NULL,
    change_lines  INTEGER,
    score         REAL,
    status        TEXT NOT NULL DEFAULT 'pending'  -- pending | confirmed | dismissed
);

-- v4: when each era's baselines were last fetched; decides which span is due.
CREATE TABLE baseline_refresh_state (
    era_id            INTEGER PRIMARY KEY,   -- patch_eras.era_id, or 0 = all-time
    last_refreshed_at TEXT NOT NULL
);

-- v8: Steam display names and avatars, fetched only when STEAM_API_KEY is set.
CREATE TABLE steam_personas (
    account_id   INTEGER PRIMARY KEY,
    persona_name TEXT,                  -- NULL for private / unresolved profiles
    avatar_url   TEXT,
    fetched_at   TEXT NOT NULL
);

-- v9, re-keyed by user in v11: the names a user typed for accounts.
CREATE TABLE account_labels (
    user_id      INTEGER NOT NULL DEFAULT 1 REFERENCES users(user_id),
    account_id   INTEGER NOT NULL,
    display_name TEXT NOT NULL,
    updated_at   TEXT,
    PRIMARY KEY (user_id, account_id)
);

-- v6: one row per death, from death_details. Heroes and teams are joined from
-- match_players by slot.
CREATE TABLE kill_events (
    event_id    INTEGER PRIMARY KEY AUTOINCREMENT,
    match_id    INTEGER NOT NULL REFERENCES matches(match_id),
    game_time_s INTEGER,
    victim_slot INTEGER NOT NULL,
    killer_slot INTEGER                 -- NULL when killed by a non-player
);
```

The keys in `worker_meta` are `last_maintenance_at`, `last_gave_up_revive_at`,
`metadata_paused_until`, `steam_quota_paused_until`, `baselines_paused_until`,
`baseline_pass_<era_id>`, `last_baseline_retry_at` and `last_reprocess_at` (see the ingestion spec and
"Caching the live baselines").

The other per-match tables have their own sections below: `laning_stats`,
`damage_taken_sources` and `ability_events`.

### account_match_summaries (schema v17)

```sql
CREATE TABLE account_match_summaries (
    account_id  INTEGER NOT NULL,
    match_id    INTEGER NOT NULL,
    hero_id     INTEGER,            -- NO foreign key (see below)
    start_time  TEXT NOT NULL,      -- ISO 8601, from unix_to_iso
    game_mode   TEXT,               -- mode int as text (matches.game_mode convention)
    won         INTEGER,            -- 1/0 = player_team == match_result; NULL if unknown
    kills INTEGER, deaths INTEGER, assists INTEGER,
    net_worth INTEGER, last_hits INTEGER, denies INTEGER,  -- denies NULL under Street Brawl (crates/tracker/src/modes.rs)
    duration_s  INTEGER,
    fetched_at  TEXT NOT NULL,
    PRIMARY KEY (account_id, match_id)
);
CREATE INDEX idx_ams_account_start ON account_match_summaries(account_id, start_time);
```

Written by the **discovery** loop, not the drain loop. The match-history call
discovery already makes for each tracked account carries a compact per-match summary
(hero, K/D/A, net worth, last hits, denies, result, duration, start time, game mode —
see `docs/api-findings.md`, "Match history response shape"). We upsert that payload
here so a **freshly imported account has useful data within seconds**, instead of
waiting hours for the rate-limited drain loop (one metadata fetch every 5 s) to work
through hundreds of matches. It is a hand-built denormalized copy of data the API
gives us for free — cheap writes at discovery time buy instant reads. The full match
tables still arrive later via metadata ingestion and remain the authoritative source.

Conventions:

- **No foreign key on `hero_id`** (deliberately, unlike `match_players`). Discovery
  runs before any asset refresh could learn a brand-new hero, and a summary row must
  never be blocked by an unknown hero — showing data fast is the whole point. The
  `hero_id` is a display hint only; the FK-enforced per-player hero arrives with
  metadata.
- **`won` is derived** as `player_team == match_result`, per api-findings
  (`match_result` is the winning team's number, not a won-flag), and is NULL when
  either field is missing.
- **NULL, never 0, for a missing stat.** A NULL admits "unknown"; a 0 claims
  "measured as zero". Every field is read with `.get()`, so a sparse history row keeps
  its gaps as NULL and can't pollute future averages.
- **Idempotent upsert** on `(account_id, match_id)`: discovery re-materializes the
  full history every cycle (a few hundred rows), rewriting each row in place rather
  than duplicating it. The daemon also runs discovery + rank sync immediately for any
  never-synced (`sync_state.last_synced_at IS NULL`) account, so an account added via
  the API doesn't wait up to 30 min for the discovery timer.

## Per-user identity (schema v11)

```sql
CREATE TABLE users (
    user_id    INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at TEXT                     -- NULL for the seeded user; stamped on real signup
);

-- A join table (many-to-many): which accounts a user owns, with their primary one
-- flagged is_self. This replaces the single global tracked_accounts.is_self flag.
CREATE TABLE user_accounts (
    user_id    INTEGER NOT NULL REFERENCES users(user_id),
    account_id INTEGER NOT NULL,
    is_self    INTEGER NOT NULL DEFAULT 0,
    added_at   TEXT,
    PRIMARY KEY (user_id, account_id)
);
```

`tracked_accounts` stays the **global ingestion registry** (the worker fetches each
tracked account once, regardless of how many users own it). Ownership and the
"self" flag are per-user, so they live on `user_accounts`. `tracked_accounts.is_self`
is retained as a now-vestigial column (nothing reads it after v11).

Manual name labels are likewise per-user: `account_labels` is keyed by `user_id`
(renamed from the old `owner_id` / `GLOBAL_OWNER = 0` sentinel in v11). A user's
labels are private to that user.

**Why a join table (many-to-many) instead of a single `self_account_id` on `users`:**
a user can own several accounts (mains, smurfs) and we want the account switcher to
list exactly their accounts, with one flagged self — that is naturally a
user↔account link table, and it is what the Phase 3 per-user switcher reads with no
further migration.

**Who is asking:** every request carries a user id in `api::Ctx::user_id`. With login on
it comes from the session, and is None for a visitor. With login off, and on the command
line, it is `DEFAULT_USER_ID = 1` (the first user, seeded by the migration). A read
without an account is about that user's own one.

`tracked_accounts.display_name` is only the operator's note from `ingest add-account`.
The registry is shared, so the API neither writes nor returns it: the names users type
are `account_labels`.

## Authentication (schema v12)

```sql
ALTER TABLE users ADD COLUMN steam_account_id INTEGER;  -- 32-bit; NULL for the local/dev user
CREATE UNIQUE INDEX idx_users_steam ON users(steam_account_id);

CREATE TABLE sessions (
    token      TEXT PRIMARY KEY,                          -- opaque random; the cookie value
    user_id    INTEGER NOT NULL REFERENCES users(user_id),
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);
```

Login is **Steam OpenID 2.0** (`crates/api/src/auth.rs`): a user signs in at Steam, we verify
the signed reply, and the returned SteamID64 is normalized to the same 32-bit
`steam_account_id` the importer uses — so a logged-in user is automatically linked
to their own Deadlock account (their self account in `user_accounts`).

Sessions are **server-side** (the `sessions` table) rather than a stateless signed
cookie, so logout truly revokes (delete the row) and sessions expire. The httpOnly
`session` cookie carries only the opaque token. Writes are CSRF-protected by a
**double-submit token**: a readable `csrf` cookie set at login, echoed by the SPA in
the `X-CSRF-Token` header and compared for equality server-side.

The login is tied to the browser that starts it: `/api/auth/login` puts a random `state`
in a 10-minute `login_state` cookie and in the address Steam returns to, and the callback
needs both to match. Expired sessions are ignored on read and deleted by maintenance.

**Auth is opt-in** (`DEADLOCK_BASE_URL`). When unset (local/dev) the app runs as the
single default user with writes open — the original single-user workflow. When set,
`require_user` enforces a valid session (+ CSRF) on every write, and a user can only
write within their own identity because the write's `user_id` comes from the session,
never from client input.

## Profile privacy (schema v24)

```sql
ALTER TABLE users ADD COLUMN profile_private INTEGER NOT NULL DEFAULT 0;  -- 1 = hidden from everyone but this user
```

A verified owner can hide their own account's profile (presentation-spec "Public
profiles & sharing"). The flag lives on `users`, not on `tracked_accounts` or
`user_accounts`, because `users.steam_account_id` is the **only** proof of
ownership (Steam OpenID). A `user_accounts` link proves nothing: any user can add
any account. `steam_account_id` is UNIQUE, so one users row stands for exactly one
account, and the flag is per-account in effect. It also means a private flag can
only exist where a verified owner exists. The seeded local user (id 1) has
`steam_account_id` NULL, so it can never match an account. Reads look it up with
`SELECT user_id FROM users WHERE steam_account_id = ? AND profile_private = 1`, which
`idx_users_steam` serves. With auth off the flag is ignored. Purely additive: every
existing user comes out 0 (public).

## Derived views

```sql
-- Personal record against each enemy hero
CREATE VIEW v_my_matchups AS
SELECT
    me.account_id,
    me.hero_id        AS my_hero,
    opp.hero_id       AS enemy_hero,
    m.era_id,
    COUNT(*)          AS games,
    SUM(me.won)       AS wins
FROM match_players me
JOIN match_players opp
    ON  opp.match_id = me.match_id
    AND opp.team    != me.team
JOIN matches m ON m.match_id = me.match_id
WHERE me.account_id IN (SELECT account_id FROM user_accounts WHERE is_self = 1)
GROUP BY me.account_id, me.hero_id, opp.hero_id, m.era_id;

-- Personal item record per hero
CREATE VIEW v_my_item_stats AS
SELECT
    mp.account_id,
    mp.hero_id,
    ip.item_id,
    m.era_id,
    COUNT(*)                AS games,
    SUM(mp.won)             AS wins,
    AVG(ip.purchase_time_s) AS avg_purchase_s
FROM match_players mp
JOIN match_item_purchases ip
    ON ip.match_id = mp.match_id AND ip.player_slot = mp.player_slot
JOIN matches m ON m.match_id = mp.match_id
WHERE mp.account_id IN (SELECT account_id FROM user_accounts WHERE is_self = 1)
GROUP BY mp.account_id, mp.hero_id, ip.item_id, m.era_id;
```

A third view, `v_account_matches` (schema v19), is what most personal reads use:
one row per account and match, from `match_players` where the match has been
analyzed (`source = 'full'`), and otherwise from `account_match_summaries`
(`source = 'summary'`, with era, badges, team, damage and healing NULL).

The first two views group at era granularity; "all time" is a further `SUM` over eras in application code, and rank-range filtering happens by adding a badge predicate before grouping. The point stands either way: scope is something callers choose per query, never something baked into stored data.

## Statistics layer (application code, not SQL)

Two functions, both straight out of IEE 380 territory:

**Wilson score interval** for any personal win rate. With wins `w` out of `n` games at 95% confidence (z = 1.96):

```
p̂ = w / n
center = (p̂ + z²/2n) / (1 + z²/n)
halfwidth = (z / (1 + z²/n)) · sqrt(p̂(1−p̂)/n + z²/4n²)
```

Display the interval, not just the point estimate. Six games against a hero gives an interval so wide it spans most of [0, 1], and showing that honestly is the feature.

**Shrinkage toward the global prior** for the personal-vs-global delta. Treat the global baseline as a Beta prior and your games as evidence:

```
prior strength k (try k = 10 to start)
α = k · p_global,  β = k · (1 − p_global)
p_adjusted = (w + α) / (n + α + β)
delta = p_adjusted − p_global
```

With 3 games your adjusted rate barely moves off the global average; with 40 games your own data dominates.

**Where `p_global` comes from** differs per table, and none of them is a plain average over the field. Matchups and continuous metrics are matched to the player's own mix; items are compared with the rate expected of that player. Both are described below. The digest screen then corrects for how many comparisons it was picked from ("Many verdicts at once").

**Continuous-metric mean and interval** for the metrics that aren't win/loss. Net worth, last hits, denies, player damage, obj damage, healing, and the kills/deaths/assists behind KDA are *continuous*, so Wilson and the Beta prior above — both binomial, with variance fixed by the rate — do not apply to them. A mean instead gets a **Student-t interval** (`stats::mean_interval`). With a sample of `n` values, mean `x̄`, and sample standard deviation `s` (the `n−1` denominator) at confidence `c`:

```
SE = s / √n
halfwidth = t(df = n−1, c) · SE
interval = x̄ ± halfwidth
```

A t-interval is the small-sample form of `x̄ ± z·SE`; the wider `t` multiplier pays for estimating `s` from the same data. It assumes the sampling distribution of the *mean* is approximately normal — the Central Limit Theorem delivers this for these metrics at screen sample sizes — and finite variance. It is deterministic and fast, which is why it is preferred over a bootstrap CI. The critical value `t(df, c)` comes from a small hard-coded two-sided table for `df` 1–30. From `df = 31` it is computed from the normal `z` (the same `Z_CLEAR` / `Z_LEAN` as above) with the first two terms of the standard series, `t ≈ z + (z³ + z)/(4·df) + (5z⁵ + 16z³ + 3z)/(96·df²)`, good to 0.001 there. Plain `z` would be too narrow just past the table: at `df = 31` the true value is 2.040, not 1.96. With one value the spread is unknown and the interval is all of `(−∞, +∞)`, the continuous mirror of the Wilson `(0, 1)` at `n = 0`.

**No spread, no certainty.** A sample whose values are all equal (five games with 0 deaths each) has `s = 0`, and the formula would give an interval of zero width: total certainty from the sample that says least about how much games vary. So `mean_interval` treats `s = 0` like a single value: the interval is unbounded (`ci_low` and `ci_high` are `null` in the API), and `mean_verdict` therefore gives *not enough data*, whatever the gap and however many games. The mean and the gap are still shown.

**The one exception: a minute without a single death** (`stats::deaths::no_deaths_verdict`). On the death timeline, 50 clean games are real evidence, and a count needs no measured spread. If deaths in a given minute came at a steady rate of `r` per game, `n` games would all stay clean with chance `e^(−r·n)` (a *Poisson* model: rare events at a steady rate). The largest `r` that still leaves a 2.5% chance is `3.69 / n`, so the interval is `0` to `3.69 / n`, and `1.90 / n` for the 70% band. 50 clean games give at most 0.074 deaths a game: clear against a field at 0.10, not against one at 0.06. This covers single minutes only. The trailing `30m+` bin is not one steady rate, because games that end earlier can't have a death there, so it keeps the silent rule.

**Continuous verdict** (`stats::mean_verdict`) mirrors the proportion verdict tier-for-tier against a baseline mean (the global or, like tilt, the account's own average): below `VERDICT_FLOOR` games → *not enough data*; the 95% t-interval excluding the baseline → *clear*; only the looser 70% band excluding it → *leaning*; otherwise *not enough data*. "strength" just means the personal mean sits above the baseline and "weakness" below — a value-neutral direction, since higher is good for net worth but bad for deaths. That polarity is a presentation choice, not a statistics one, so it lives in the assembly layer (`api::service`, which flips the tier for a "lower is better" metric like deaths), not here — keeping one tested verdict function that never learns which way a metric points, and the frontend rendering only. Against a population baseline it is also subject to the baseline sample floor below.

**Baseline sample floor** (`stats.BASELINE_FLOOR = 30`). Both verdicts compare a personal interval to a baseline *point*, as if the baseline were exact. That is only honest when the baseline's own uncertainty is small. For any mean of `N` observations (a win rate is a mean of 0/1 outcomes) that uncertainty is `σ/√N`. At `N = 30` the baseline's 95% band is `±1.96σ/√30 ≈ ±0.36σ`; for a win rate (`σ ≤ 0.5`) that is at most ±18 points. The rule is unit-free, so one constant serves both baseline kinds: snapshot matchup/item baselines count matches (`global_matches`), live continuous baselines count player-games (`baseline_games`). 30 is also the textbook point where a sample mean's sampling distribution is treated as roughly normal.

- **Rule.** `stats::baseline_is_thin(n)` is true when `0 < n < BASELINE_FLOOR`, where `n` is the size of the baseline *as weighted* ("How big a weighted baseline is", below), not the plain count. `verdict` and `mean_verdict`, given that `n` as `baseline_n`, then return *not enough data*. Exactly `BASELINE_FLOOR` keeps its verdict. The service marks such a row `verdict_reason = "thin_baseline"`, distinct from the player needing more games; when both apply, the thin-baseline reason wins, because a wider scope usually grows both samples. (When comparing one bracket above, only eras and dates can; see below.)
- **Scope.** Population baselines only: Matchups and Items (snapshot), Performance, Laning and the Deaths timeline (live). Self-baselines (Tilt, Recurring players, hero records) are exempt: their "baseline" is the account's own record, which contains the bucket being judged, and their thinness is not a sparse-bracket problem.
- **And at least 10 players** (`stats::mix::PLAYER_FLOOR`). One player's games resemble each other, so 200 games by two people are two opinions, not 200. On the dev DB between a sixth and a third of the spread in these metrics lies between players (*intraclass correlation*: the share of all variation that is between groups). At a third, 10 equal players leave a baseline about as uncertain as 30 unrelated games. "Equal players" is `1 / Σ share²` over each player's share of the baseline's weight, so no single player can hold more than 32% of a baseline that passes. A baseline under it gives no verdict and `verdict_reason = "few_players"`. Players who hide their account (id 0) count as one player per game. The stored matchup and item baselines don't say who played, so the rule can't apply there.
- **`n = 0` stays "no baseline"**, with no reason. A hero only you play has no population at any range, so "widen the rank range" would be false advice.
- **The baseline stays visible.** Below the floor the baseline rate/mean, its game count and the delta are still returned; only the verdict is withheld.
- **Why 30, not a stricter 100, from real numbers** (dev DB, 2026-09 snapshot). A stricter floor of 100 (±0.2σ, ±9.8 points) was considered and rejected: the live continuous baselines hold about 64 player-games per hero at all ranks (minimum 32), so 100 removed the per-hero verdict for 37 of 38 heroes and erased most of Performance and Laning for a typical user. At 30, every hero's all-ranks baseline clears the floor, while the genuinely sparse cases are still caught: inside a single bracket most heroes have 1–20 population games, and the 70–79 bracket has one game per hero. The snapshot baselines are barely touched: 12 of 650 matchup rows (1.8%) and 214 of 2,182 item rows (9.8%) fall below 30 in the 10–19 bracket, and under 1% of item rows in every other bracket. The trade-off is accepted knowingly: a baseline just above 30 still carries up to ±18 points of its own noise that the verdict ignores, which is the argument for the two-sample fix below.
- **A guard, not a fix.** A floor is a cliff: 29 games withholds the verdict, 30 treats the baseline as exact. The principled replacement is a two-sample comparison (two-proportion test, Welch's t for means) that adds the baseline's own variance to the verdict's uncertainty.

**Continuous-metric baselines** are computed live, not stored. The `baseline_*` snapshot tables carry only win/loss counts and item purchase timing (the Analytics API exposes no per-hero mean net worth, damage, etc.), so the "global" mean for a continuous metric is taken straight from `match_players`: every ingested player's per-match value, summed per hero and era over the *same* era/badge/game-mode predicates as the personal side, with each population row badge-scoped by its own team average. The scoped account is excluded (`account_id != self`), so the comparison is "you vs the field" — the live analogue of the snapshot baselines being external to you. The average over those cells is weighted by the player's own mix (next paragraphs). A metric that is NULL across the whole population (e.g. a hero only you have played, or a column the API never filled) has no baseline and is shown personal-only — `mean_verdict` is never invoked against nothing. Unlike the snapshot baselines, this one needs no extra ingestion; it is a read over data already stored. The **death-timeline baseline** (the Deaths screen's "when you die" view) works the same way: the field's deaths-per-game in each game-minute is `kill_events` deaths over `match_players` games per hero and era, weighted by the player's mix, the scoped account again excluded, so a minute below the field reads as a strength through the same flipped-`deaths` verdict — no stored death baseline, no extra fetch.

**Matching the player's mix** (`stats::mix`). A plain average over the field weighs heroes by how often the *field* plays them. Restricting it to the heroes the player played does not fix that: someone with 90 games on one hero and 10 on another would still be compared with a field that plays them half and half. So each of the player's games is compared with the field's games of the same kind:

```
baseline = Σ (your games in the cell / your games) · (field's mean in the cell)
```

A *cell* is one hero in one era, or for matchups one of your heroes against the enemy hero in one era. This is called *direct standardization*. Example: you play 90 games on a hero where the field averages 4 deaths and 10 on one where it averages 8. The baseline is `0.9·4 + 0.1·8 = 4.4`, whatever the field prefers to play.

- **Used by** the overall and per-hero rows of Performance and Laning, every point of Over time (weighted by that window's own games), the Deaths timeline, the early-death share, and Matchups.
- **Thin cells.** A cell with fewer than `BASELINE_FLOOR` games or, when the players are known, fewer than `PLAYER_FLOOR` equal players is replaced by the same hero's (or pair's) games over all eras loaded. The hero still matches; the era then doesn't.
- **Nothing to compare with.** Games on a hero or pair the field never played are left out of *both* sides: the player's mean, count and interval, and the baseline. The count is returned as `left_out_games` and shown. When no hero has a baseline, nothing is left out and the row is personal-only.
- **The interval** is still the plain one over the player's games. It includes the spread *between* the player's heroes, which the matched baseline already explains, so pooled rows are slightly conservative: with no real difference, 2.65% come out clear in the seeded simulation, not 5% (`crates/stats/tests/suite/simulation.rs`). Against a plain average, 99.8% of the same players came out clear.

**How big a weighted baseline is.** `baseline_games` and `global_matches` are the number of equally weighted games that would be as uncertain as the weighted average (*Kish's effective sample size*):

```
n = 1 / Σ (weight² / field's games in the cell)
```

It equals the plain count when the player's mix is the field's, and falls when much weight rests on few games: half the weight on 1,000 games and half on 10 gives 40, not 1,010. This is what the sample floor is checked against.

**All-time matchup and item baselines** are stored as era 0, fetched apart from the per-era rows. Era 0 is used only when it is as complete as the eras: every rank bracket that some era has must be there too (for items, both the item rows and the hero totals, decided once for all heroes). Otherwise all-time is the sum of the current eras. The two are never added together, because era 0 contains the eras, and rows of eras that no longer exist are not read. An era that is only partly fetched adds what it has. `/api/baseline-coverage` says which source was used and which ranks are missing in how many eras. With era 0 no matching by era is possible, so only the pair is matched.

**What an item is compared with** (`stats::items::compare`). Good players win more with every item, so comparing with the field's win rate for an item mostly repeats how good the player is at the hero: in the simulation a strong player with no item effect at all got false strengths on 53% to 92% of items. The baseline is therefore the win rate the player would have with the item *if it helped them exactly as much as it helps the field*:

1. How much it helps the field is an *odds ratio*, where odds are `p / (1 − p)`: the odds of winning with the item over the odds without it, both from the stored item rows and hero totals.
2. The expected rates with and without the item keep that ratio and add up to the player's own number of wins on the hero.

Example: the field wins 55% with the item and 50% without, a ratio of 1.22. A player with 50 games with it, 50 without and 60 wins is expected to win 62.4% with it and 57.6% without.

The player's record on the hero is an estimate too, and it contains the item's own games: a lucky run with the item also lifts what is expected. The gap between the two therefore varies less than the rate itself, by the share of the information that lies in the games *without* the item (`p(1 − p)` per game). The comparison counts the rate as worth that many more games, so `ci_low` and `ci_high` on an item row are narrower than the plain Wilson interval of its games. They are the interval of the comparison. With no real effect, 3.5% to 6.5% of items come out clear.

- An item bought in nearly every game can't be told apart from the hero. With fewer than `VERDICT_FLOOR` games on either side the row has no verdict and `verdict_reason = "always_bought"`, unless the games *with* it are the few ones, which is an ordinary thin sample.
- Without hero totals the field's rate without the item is unknown: `verdict_reason = "no_hero_baseline"`.
- It does not say the item *causes* the difference. Items bought while ahead win more, for the field and the player alike.

**Many verdicts at once** (`stats::family`). A 95% interval misses one time in 20, so a digest picked from 400 comparisons holds about 20 "clear" rows when nothing is real. The digest applies the Bonferroni correction that "Bought against" uses: the 5% error is split evenly over its three kinds (habits, matchups, items), and within a kind over every comparison that could have earned a verdict. With 38 matchups each must clear a level of `0.05 / 3 / 38`, a `z` of about 3.5. Splitting by kind first keeps a thousand item rows from using up the chances of 38 matchups.

- A clear row that doesn't reach its level becomes *leaning* and moves to the watch list. Habits also need `BASELINE_FLOOR` games: per-game counts are skewed, and that far out in the tail a small sample's mean is not normal enough to trust.
- A digest with nothing real behind it confirms anything at all in 4.5% of simulated players; the uncorrected rows clear 5.07% each.
- The digest reports how many comparisons it made and how many would reach the watch list by chance (30%, the part outside the 70% band).
- The tables themselves (Matchups, Items, Performance) keep the uncorrected verdict of each row. They answer "how do I do against Haze", a question the reader picked; the digest answers "what stands out", which picks for them.
- The correction is strict: a real but modest weakness often stays on the watch list. It errs toward that on purpose.

**Win conditions** compare two win rates of the same player: the games where a lane-end condition held and those where it didn't. Two overlapping intervals can still differ clearly, so the gap gets its own interval (*Newcombe's method*, which combines the two Wilson intervals), corrected for the three conditions tried. Only a gap whose interval leaves out 0 is listed, and each side needs `VERDICT_FLOOR` games. With no real effect a player sees any of them in 1.4% to 1.9% of simulations. The dividing line of a condition is the field's mean on the hero at lane end, and it is used only when that mean passes the baseline floors; other games are in neither side.

**With a date window** (presentation-spec, "Date window"), the personal side filters on `start_time`, while every population baseline, live or snapshot, covers the whole eras the window overlaps (`Scope.baseline_era_ids`). The live baselines could match the exact dates, but they deliberately don't: one rule covers both kinds, and a 30-day population is often below `BASELINE_FLOOR` for every hero.

**With a comparison group** (presentation-spec, "Comparison group"), only the baseline side's badge range changes: `Scope.baseline_badges` is the decade bracket above the account's current rank instead of the scope's own range, and every population baseline, live or snapshot, reads that property while personal queries keep reading `badge_min`/`badge_max`. `None` means there is no bracket to compare with, and matches no rows. The live side is the sparse one: on the dev DB (2026-12) the 50–59 bracket holds 770 player-games, 28 of 32 played heroes have fewer than 30, and none is newer than Jul 10 2026, because later matches have team badge 0.

There is deliberately **no shrinkage for means**. A principled normal-normal pull toward the baseline needs a prior-variance knob that is arbitrary and different per metric — complexity without clear benefit. And the one simple pull that would mirror the Beta shrinkage, `(n·x̄ + k·μ) / (n + k)`, is just a weighted average of `x̄` and the baseline `μ`, so it always lands on `x̄`'s side of `μ`; the "shrinkage agrees on direction" guard that earns the proportion verdict its *leaning* tier would be vacuous here and change no verdict. Shrinkage stays with win rate.

**Early-death share** is the share of a player's games with at least one death at or before `LANE_END_S` (600 s, the same `<=` that lane deaths use). It is a rate, one yes or no per game, so it takes the Wilson interval and the proportion verdict above, not the t-interval. Fewer is better, so the assembly layer flips the tier, as it does for deaths. Each game is one of three things:

- **Yes:** `kill_events` has a timed death of that player at or before the mark. How many there were makes no difference.
- **No:** none is that early, and every death in `match_players.deaths` has a timed `kill_events` row.
- **Unknown, left out:** none is known to be early, but some death records are missing or untimed. A game that ended before the mark is left out too, like Laning's "no mark, no row".

It reads full metadata only: a provisional summary has no death times, so it is never counted as a "no". The baseline is the same share over the field's games on the heroes the player played, computed live with the predicates of the overall Performance baseline, weighted by the player's own mix and subject to the same floors. Early deaths vary by hero (38% to 79% of games on the dev DB, 2026-12), which is why that matters.

**Games needed** (`stats::games_to_floor`) is how many more games a sample needs to reach `VERDICT_FLOOR`, and 0 once it has. Reaching the floor makes a verdict possible, never certain. The service reports it as `null` when more of the player's games could not lead to a verdict, because the baseline is missing or thin, or rests on too few players.

**Digest priority** (`stats::mean_priority`, `stats::rate_priority`) orders digest entries whose units differ: a win rate is in points, deaths are per game, net worth is per minute. It is the distance from the baseline to the *nearest edge* of the 95% interval, divided by the spread of a single game, so it has no unit:

```
mean:      (|x̄ − μ| − t(n−1, 95%) · s/√n) / s            s = your own standard deviation
win rate:  (low − p₀) or (p₀ − high), over √(p₀(1−p₀))    low, high = Wilson 95% bounds
```

Above 0 means the row's own 95% interval clears the baseline (a clear verdict, given the floors, though the digest may still not confirm it); at or below 0 means it doesn't, and closer to 0 is closer to confirmation. Using the near edge instead of the mean is what stops a wild five-game sample from outranking a steady fifty-game one. It is `null`, sorted last, when there is no spread to divide by. It orders entries that already have a verdict and never creates one.

Its limits:

- **It measures how unusual a gap is for you, not how much it matters.** Nothing here says a death costs more than a missed deny.
- **Consistency inflates it.** `s` is your own spread, because the live baselines hold only means, so a very steady player scores higher for the same gap.
- **It does not mix kinds fairly.** A single win or loss is far noisier than a per-game count, so habits swamp win rates: on the dev DB (2026-12) all of the top 20 merged confirmed weaknesses were habits. Ranking by plain effect size or by the t value put habits in the whole top 10 too. The digest therefore uses it only *within* habits; matchups and items keep their `delta` order. A summary across kinds should take the best of each kind instead of merging by this number.
- **Related metrics each count.** Last hits and net worth move together, so one underlying habit can hold several places.

### Bought against (slice 3.3)

How much more often an item is bought when a given hero is on the enemy team (`crates/stats/src/bought_against.rs`). It describes what players do. It is not evidence that the item works: players often buy an item because they are already losing to that hero, which is also why win rate with the item is not shown.

- **Population.** Every player of the matches analyzed on this site, not all of Deadlock, at the scope's baseline eras and ranks (the buyer's own team average). Computed live from `match_players` and `match_item_purchases`. The scoped player's own rows are **included**, unlike the other live baselines: nothing here is compared with that player, and every viewer gets the same answer. A player-game with no recorded purchase at all is left out, because its purchases are unknown.
- **Unit.** One player in one match, who either faced the enemy hero or did not.
- **Estimate.** The buy-rate difference between the two sides, inside groups of the same buyer hero *and the same era*, pooled with *Mantel-Haenszel weights* (a weighted average that favours groups with many players on both sides): `w = n₁·n₀ / (n₁ + n₀)`. A group with only one side says nothing and drops out. The era is needed because heroes and items are added over time: with the buyer's hero alone, new items look "bought against" new heroes. On the dev DB (2026-12) that version listed 169 pairs, and 123 to 158 on placebo data with no real relationships. Matches before the first era form one group.
- **Interval.** *Cluster-robust* by match: the players of one match count as one related group, not as independent samples, because six of them face the same team. The standard error comes from per-match sums, with a Student-t critical value on (matches on the smaller side − 1) degrees of freedom.
- **Many comparisons.** A *Bonferroni correction* divides the 5% error across every (item, enemy hero) pair that clears the floor at the scope, not only this item's, because readers browse many item pages. Correcting per item listed 9 pairs, but 0 to 7 (average 3.4) on 12 placebo runs; correcting across all pairs listed 3, and none on the same placebo runs. A placebo run gives each match the enemy teams of another match played close to it in time.
- **Floor.** `BASELINE_FLOOR` (30) matches with a player facing the hero, 30 with a player not facing it, and 30 purchases of the item. The match counts cover only groups that have both sides.
- **Listed** only when the corrected interval lies above zero. "Bought less often" is not reported.

Its limits: drift inside a long era, rank, match length and heroes that are picked together are not controlled for. Regular co-players appear in many matches and are not modelled as related across them. The correction is strict, so on a small population only large differences show, and an empty list is not proof of no difference.

### Item notes (slice 3.3)

`db/seeds/item_notes.json` holds the author's opinions on items. It is a JSON list, shipped empty. The API reads it directly; there is no table and no loader. JSON has no comments, so the format is documented here:

```json
[{"item_id": 123, "enemy_hero_id": 45, "text": "Placeholder.",
  "written_on": "2026-01-31", "era_started_at": "2026-01-21T00:00:00Z"}]
```

- `enemy_hero_id` is optional; without it the note is about the item in general. All other fields are required.
- `text` is plain text. `written_on` is a day.
- `era_started_at` is the start of the patch era the note was written for, copied from `patch_eras.started_at`. Era ids differ between databases, start dates don't.
- A note is **stale** when its era is not the newest confirmed one. Pending era candidates don't count.
- An entry with a missing, unknown or malformed field is logged and skipped, never guessed at.

### Session / tilt analysis

A separate, time-aware slice (the Tilt screen). The API exposes no session id, so a **session** is inferred from the gaps between an account's consecutive matches: a gap of `SESSION_GAP_S` seconds or more starts a new session. `SESSION_GAP_S = 3 hours` is the one knob, defined in `crates/stats/src/sessions.rs` (a pure module, like the rest of `stats/`).

The same grouping with a second, much longer gap finds a **break from the game**: `RETURN_GAP_S = 30 days`. `stats::sessions::current_run_start` returns the first match after the most recent break, which is where the "Since I came back" date window begins (presentation-spec, "Date window"). An account with no such break has a single run and no return date.

**Sittings come from everything the account played, then the scope picks what is counted.** Matches of every game mode, era, rank and date are grouped first (`queries::results::account_history`), and each keeps its position and the streak before it; only the ones the scope selects land in a bucket. A Normal game played right after three Street Brawl losses is therefore the 4th game of that sitting, on a 3-loss streak, under any filter. Grouping an already filtered list would restart the sitting at every hidden game. The session count is the number of sittings with at least one scoped match.

From the time-ordered matches we compute two bucketings, both pure counting:

- **By game-number-within-session.** Position 1 is the first game of a sitting, 2 the second, …; positions at or past a cap (6) fold into a `6+` tail bucket.
- **By preceding-loss-streak.** For each game, how many consecutive losses came immediately before it *within the same session* (0 = fresh or right after a win). The counter resets on any win **and at every session boundary** — tilt is modelled as something that builds during a sitting and clears after a break. Streaks at or past a cap (3) fold into a `3+` tail bucket.

Each bucket's `(wins, games)` is then run through the *same* Wilson/shrinkage/verdict machinery above, with one difference in the reference rate: the baseline is the account's **own overall in-scope win rate**, not the global population. The question is "do you play worse than your usual self when deep in a session / on a losing streak?", so you are your own baseline. Because each bucket is a subset of that overall rate, the comparison is mildly conservative — it will not overstate tilt. Thin buckets fall under the verdict floor (5 games) and read as *not enough data*, exactly like every other screen.

### Recurring players

Because `match_players` stores all 12 players of every match, the other real players you keep meeting are already in the database — no party id, no re-fetching. The Recurring players screen surfaces them. The query is the **self-join twin of the hero matchup**: join `match_players` to itself on the same `match_id`, but key on the *other* player's `account_id` (not their hero) and split by `other.team = me.team` — same team means a **teammate**, opposite means an **opponent**. Per shared player we count `games = COUNT(*)` and `wins = SUM(me.won)` (`me.won` is identical across a match, so this is the shared games *you* won — with that teammate, or against that opponent).

Two thresholds, deliberately different numbers:

- **Co-occurrence gate.** A player must share at least `MIN_CO_OCCURRENCE = 3` of your matches to be listed at all. It lives in `crates/stats/src/recurring.rs` (a pure module like `crates/stats/src/sessions.rs`), which also splits the rows into teammates/opponents and sorts each most-shared first.
- **Verdict floor.** The usual 5-game floor still governs whether a listed player earns a verdict. Since the gate (3) is below the floor (5), a player you've shared 3–4 games with *appears* but reads *not enough data* — the honesty contract working, not a row hidden.

Each survivor's `(wins, games)` runs through the same Wilson/shrinkage/verdict machinery, baselined — like tilt — against the account's **own win rate over the same match set**: its overall in-scope rate, or, when the "my hero" filter is active, its rate *on that hero* (the co-occurrence counts are hero-filtered to match, so baseline and subject stay comparable). Names exist only for tracked accounts; every other player is surfaced by `account_id`, with display names left to a later source.

### Laning stats (early-game snapshot)

Backs the Laning screen. The per-player `stats[]` time series in `raw_json` carries the cumulative state every ~180 s (docs/api-findings.md, "Per-player `stats[]` time series"). For the early game we only need one point — the end of laning — so `laning_stats(match_id, player_slot, net_worth, last_hits, denies, sampled_at_s)` materializes the snapshot **`stats::laning::laning_mark`** picks: the latest snapshot at or before **`LANE_END_S = 600`** (so ~540 s in a normal match). `sampled_at_s` records which snapshot, so reads are honest about the mark. `denies` is NULL for a Street Brawl match, which reports it only as a placeholder 0 (`crates/tracker/src/modes.rs`; docs/api-findings.md, "Street Brawl").

Three deliberate choices, all mirroring `kill_events`:

- **Derived, not denormalized.** A row carries only the three snapshot metrics; hero / account / team / lane come from joining `match_players` on `(match_id, player_slot)` at read time, so `match_players` stays the single source of truth and can't drift.
- **`last_hits` is the snapshot's `creep_kills`.** The per-snapshot `last_hits` field is null in the payload; `creep_kills` is the cumulative last-hit proxy.
- **No mark, no value.** A match without a snapshot that early yields no row (NULL, never a fabricated 0). A match that *ended* before the mark (`duration_s < LANE_END_S`) can still have a row, holding its last snapshot, but that is not the end of laning, so both the personal and the baseline reads leave it out. Early deaths apply the same limit, so the two cover the same games and a short game can't poison the population baseline. The baseline itself is the **live population mean** at the mark, computed like the Performance baseline (there is no stored continuous baseline).

Like `kill_events`, it derives during ingest and backfills historical matches from the archive via `reprocess-archive` with zero API calls.

### Damage taken (schema v15)

Two views, both from `raw_json` (docs/api-findings.md, "Damage taken"), both backfilled by `reprocess-archive` with zero API calls.

- **`match_players.player_damage_taken`** — the **net**, post-mitigation total you took, read from the last `stats[]` entry exactly like `player_damage` / `healing`. It is a continuous Performance metric (lower-is-better) compared to a **live population baseline** derived from the column itself, no stored baseline — the same machinery as `deaths`. Historical rows stay NULL until `reprocess-archive` UPDATEs them (a new column can't be back-filled by the `replace_*` helpers, which only touch the derived tables).
- **`damage_taken_sources(match_id, victim_slot, source_slot, damage_taken)`** — which enemy dealt how much damage **to** you per match, from `match_info.damage_matrix`. Each `(dealer → victim)` chain carries a cumulative `damage[]` series; we keep the final value, summed per `(victim, source)` pair. `source_slot` is NULL for environment / non-roster dealers (creeps, towers, boss), exactly like `kill_events.killer_slot`; hero / team are resolved by joining `match_players` on `(match_id, source_slot)` at read time. This is **gross, pre-mitigation** damage — it does **not** reconcile with the net `player_damage_taken` total — so it backs only a **relative** per-enemy-hero ranking on the Deaths screen (average gross damage per game, no verdict, no baseline), never an absolute total.

### Ability events (schema v21)

Backs the Match Detail "Ability order" strip and the Heroes-tab "Skill order" section. Each `players[].items[]` entry is either a shop purchase or an ability point (docs/api-findings.md, "Ability level-up entries" + "Ability level-up extraction rule"); ingest keeps the shop ids and drops the ability points, which then survive only in `raw_json`. `ability_events(match_id, player_slot, account_id, hero_id, ability_id, point_number, game_time_s)` materializes one row per ability point, for **all** players (mirroring `match_item_purchases`).

Choices mirror `kill_events`:

- **Derived, backfillable.** An autoincrement surrogate + delete-then-insert (`replace_ability_events`) so `reprocess-archive` rebuilds it idempotently from the archive with zero API calls, exactly like `kill_events` / `laning_stats`.
- **`point_number` is a derived ordinal.** The payload guarantees only `game_time_s`; we sort a player's kept `type=="ability"` entries by it and number them 1..N. Same-second "banked" points tie — order arbitrary within a tie, exact between ties. Level reached on an ability = its entry count (1–4).
- **`hero_id` is the played hero**, stored from the roster row (never inferred from the ability's `heroes` list); `account`/`team`/`won` resolve by joining `match_players` on `(match_id, player_slot)` at read time.
- **Ability name / slot / icon** come from the `abilities` reference table (loaded from the same `/v1/assets/items` response as `items`), since `items` holds only shop upgrades.

**Descriptive comparison, no verdict.** `crates/stats/src/ability_order.rs` is pure aggregation with no significance math. Match Detail shows one match's order and compares it with nothing. The Heroes section shows the player's own habits beside what other players of the hero do (slice 3.5, below). Neither calls a skill order a strength or a weakness, and the wins-vs-losses split stays behind the usual `VERDICT_FLOOR`.

### Ability paths (slice 3.5)

A whole upgrade order almost never repeats point for point, so two games count as the **same path when the same two abilities are maxed first, in the same order** (`PATH_LENGTH = 2`). Maxed means the ability's 4th point. Measured on the dev DB (2026-12, 5,915 Normal player-games):

| Abilities compared | Games that qualify | Median share of a hero's top path |
|---|---|---|
| First two | 90% | 33% |
| First three | 66% | 26% |
| All four | 27% | 29%, but 17 of 44 heroes drop under 30 games |

Two keeps nearly every game. Longer paths would describe only the long matches. Each path also carries its most common third max, counted over the path's games that maxed a third.

- **Ties.** `point_number` is arbitrary within a second, so this reads `game_time_s` instead. When a shared second (or a missing time) leaves the first two maxed abilities or their order unclear, the game counts toward no path and is reported as `order_unknown`. Points sharing a second elsewhere change nothing, since the second an ability reached its 4th point is still exact. No game in the dev DB is affected.
- **Too short.** A game with fewer than two maxed abilities has no path and is reported as `too_short`.
- **Common.** The top path is called common when at least `COMMON_SHARE = 0.25` of the games with a path share it. Below that the most frequent paths are still listed, under a statement that none is common.
- **Timing.** For each ability, the median `game_time_s` of its 1st point (unlocked) and 4th (maxed). A maxed time covers only the games that got that far, so it leans toward longer matches. A time needs `VERDICT_FLOOR` games on the player's side and `BASELINE_FLOOR` on the population's.

**The population** is every other player of the hero in the ingested matches, at the scope's mode and `Scope.baseline_era_ids` / `Scope.baseline_badges`, the scoped account excluded: the predicates of the other live baselines. It is whoever shared a match with a tracked player, not a sample of Deadlock, and nearly all of it is unranked (no match after Jul 10 2026 has a team rank).

- **Floor: `BASELINE_FLOOR` different players**, not games. The floor's reasoning assumes independent observations, and one player's games are not: on the dev DB one player has 27 of the 43 games on Deadman Danny's top path. For the same reason each path reports its players beside its games. All-time, 42 of 44 heroes clear it. Inside the 50-59 bracket, one does.
- **Anonymized players** (`account_id` 0) can't be told apart, so their games count but they add nobody to the player count. It is then a minimum.
- **Below the floor** no path or time is returned, only how many players there are, and how many of the hero's games the rank range leaves out for having no rank.

### Caching the live baselines

Because the Performance and Laning baselines `AVG` over *every* `match_players` / `laning_stats` row, they slow down linearly as matches accumulate, so `crates/api/src/cache.rs` memoizes them (`cached_baseline_performance` / `cached_baseline_laning`) in a version-gated LRU separate from the snapshot-baseline cache. Its invalidation token is **`queries::reference::ingest_version`**, four cheap values read together: the number of matches (moves on every ingest; `MAX(match_id)` would not, because the queue is drained newest first and an import mostly adds older matches), `MAX(event_id)` of `kill_events` (`reprocess-archive` replaces each match's kills, and AUTOINCREMENT never reuses an id), the `last_reprocess_at` stamp that `reprocess-archive` leaves in `worker_meta` when it ends (covers matches without a kill), and `MAX(era_id)` (confirming an era moves matches between eras). It is paired with a **5-minute TTL floor** so a burst of ingestion doesn't churn the cache — a population mean over thousands of matches doesn't meaningfully move with one more game. Unlike the snapshot cache, the key includes `account_id` (the live baseline *excludes* the scoped account — "you vs the field"). Both caches key on the eras the baseline actually covers, not the raw era selection, so a date window never reuses another scope's baseline, while two windows over the same eras share one entry.

**What an entry holds.** The Performance, Laning, early-death and death-timeline baselines are stored as sums *per hero* over every hero the population played (`MetricBaseline.by_hero`: a total and a count per metric), and the reader pools the heroes it needs. So the heroes are not in the key, and picking one hero on Improvement loads nothing new. The count is the number of games where that metric is *known*, and it is the metric's `baseline_games`: a mean over the 1,166 games that report denies is a sample of 1,166, even when 2,046 games are in scope.

**One load per key.** Requests that miss the same key at the same moment share one load: the first runs it and the others wait for the result (often called *single flight*). Without this, four pages opened on a cold cache each ran the same scan.

"Bought against" (`cached_bought_against`) shares this cache, one entry per item. Its key has no `account_id`, because it excludes nobody.

Ability paths (`cached_ability_paths`) share it too, one entry per hero, with `account_id` in the key. Like "Bought against", the entry holds the aggregated result, not the population's rows.

## What's deliberately not here yet

Death positions, and full soul curves over time (we store only the lane-end point today; see "Laning stats" for that slice). Both slot in as new tables keyed on `(match_id, player_slot)` without touching anything above, and `raw_json` means some can be backfilled without re-fetching. That's the test the schema needed to pass.
