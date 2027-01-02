# API Findings (verified 2026-06-11)

Verified facts about the live APIs, gathered with the throwaway scripts in
`spikes/`. Every claim cites the raw archived response in `spikes/out/` it
came from. Per CLAUDE.md, this document trumps assumptions in the other
spec docs.

Base URL: `https://api.deadlock-api.com`. All calls below succeeded
unauthenticated at 1 request / 5 s; no 429 was seen at the time (they are now:
see "Rate-limit quotas").

## Rate-limit quotas (observed 2026-12-23)

From 429 bodies archived in `raw_api_responses`. Shape:

```json
{"status":429,"error":{"type":"IP","quota":{"limit":65000,"period":3600},
 "requests":66071,"remaining":0,"next_request_in":1539}}
```

| Seen on | Quota (per IP) |
| --- | --- |
| `/v1/analytics/*` and `/v1/players/{id}/match-history` | 65,000 per 3600 s, one **shared** counter |
| `/v1/matches/{id}/metadata`, type `IP` | 3 per 3600 s; 2 on 2026-12-30. Steam fallback only |
| `/v1/matches/{id}/metadata`, type `Global` | 1500 per 3600 s in July, 300 on 2026-12-30. Shared by everyone |

- On the 65,000 quota, `next_request_in` counts down, and rejected calls don't move it.
  **It is a sliding window**, not the fixed one first noted here: on 2026-12-31 the counter
  fell step by step (73,629 to 65,088 in 15 minutes) and the wait named was often only
  2 to 6 s, room for a handful of calls.
- **All-time analytics calls are the expensive ones.** That day 435 calls for single eras
  passed in 45 minutes, then only about 20 all-time calls an hour. All-time `item-stats`
  for badge 10 and up ended in a 504 every time (92 of 92).
- **On the metadata IP quota, rejected calls count, and the window slides** (3,216
  archived 429s, 2026-06-28 to 12-05). Retrying about every 5 minutes held it at
  `"requests":11` with `"next_request_in"` near 284 for over ten hours at a time. Only a
  full quiet hour clears it.
- **Cached matches don't use the metadata quota.** 25 matches were answered with a 200
  while it was used up, and 267 were fetched in under half an hour on 2026-12-30.
- The OpenAPI spec (spike 15) documents this split: "From S3: 100req/10s, From Steam:
  3req/h" per IP, and 300 an hour from Steam with an API key.
- **`disable_steam=true` asks for stored matches only** (spike 16, 2026-12-30, two calls):

  | Match | Answer |
  | --- | --- |
  | 163108273, fetched before | 200, the usual body |
  | 7368442, deferred since June | 404 `{"status":404,"error":"Match salts not found in Clickhouse and Steam fallback is disabled"}` |

  The first worker run (2026-12-31 UTC) settled the rest. It still answers while the Steam
  quota is used up: over 380 lookups returned 200 in the hour after a per-IP 429. And its
  404s leave the quota alone: after two of them and two downloads through Steam, the next
  Steam call's 429 counted `requests: 2`.
- Metadata calls succeeded while the 65,000 quota was exhausted, and didn't move its counter.
- **Inferred, not documented:** successful analytics calls cost far more than one
  unit. The window opened as our baseline refresh began, and under 200 of our calls
  took the counter to 65,971. Each rejected call added exactly 1, so nothing else on
  the IP was adding to it at that point.

## Other metadata failures (archived 2026-06-29 to 2026-12-30)

| Status | Body | Seen |
| --- | --- | --- |
| 404 | `{"status":404,"error":"Failed to fetch match salts for match <id>"}` | 29 |
| 503 | `{"status":503,"error":"Steam is busy. Retry after the delay in the Retry-After header."}` | 46 |

The 404 means the same as the older 400 "Match salts for match <id> cannot be fetched",
which was last seen on 2026-06-23. Every archived 404 has this body.

## Authentication header (choice, not yet verified — 2026-07-06)

No auth convention has been *observed* on the live API — every request above
worked with no key. To make a granted key deployable without a code change
(`DEADLOCK_API_KEY`, sent by `crates/tracker/src/http.rs`), we chose the **`X-API-Key`**
request header. This is a convention pick, not a verified fact: no key has been
issued to test with. **Verify against deadlock-api's own docs when a key is
actually granted** — if their scheme differs (e.g. `Authorization: Bearer` or a
query param), update `Client.get` and this note. Until then the header only
matters when `DEADLOCK_API_KEY` is set; unset, traffic stays unauthenticated
exactly as verified here.

---

## Contradictions with the spec docs

Found while verifying; spec docs are unchanged, amendments proposed here.

1. **No per-player badge in match metadata.** `data-model.md` defines
   `match_players.badge` ("player rank at match time"), but the metadata
   response contains no per-player rank anywhere — the only badge fields in
   the entire 1.5 MB response are match-level `average_badge_team0` and
   `average_badge_team1` (verified in two matches:
   `out/02_match_metadata_86714494.json`, `out/05_match_metadata_86707774.json`).
   *Proposed amendment:* drop `match_players.badge`; add
   `average_badge_team0/1` to `matches` (replacing the single
   `average_badge`). For **tracked** accounts only, per-match rank is
   available from `GET /v1/players/{account_id}/mmr-history`, whose rows
   carry `match_id` and `rank` (tier·10+subtier) — a small optional table
   if per-player rank graphs are wanted.

2. **No party information in match metadata.** `data-model.md` defines
   `match_players.party_id`; no party-related key exists in the response
   (same two files). The only related field is the match-level boolean
   `is_high_skill_range_parties`.
   *Proposed amendment:* drop `party_id` (or keep it always-NULL as a
   placeholder until another source appears).

3. **No game build/version in match metadata.** `data-model.md` says "the
   match metadata includes a game version you can map to" `patches`. It
   does not: the only `*version*` keys are `game_mode_version` and the
   path-encoding `match_paths.version`. No `build`/`patch` key exists.
   *Proposed amendment:* bind matches to eras by `start_time` date ranges
   (or equivalently `match_id` ranges — IDs are monotonic and every
   analytics endpoint filters on `min/max_match_id` too). `matches.patch_id`
   cannot be populated from metadata; either drop it or derive it by
   bucketing `start_time` against patch-notes dates.

4. **Lane is an integer, not text.** `match_players.lane TEXT` in the data
   model vs. `assigned_lane` integer in the response (values like 1, 4).
   *Proposed amendment:* `assigned_lane INTEGER`.

5. **Damage/healing totals are not flat per-player fields.**
   `player_damage`, `obj_damage`, `healing` in `match_players` have no
   direct counterparts. They live in the per-player `stats` time series
   (one snapshot per ~180 s); the **last** snapshot holds final totals:
   `player_damage`, `player_healing` (also `self_healing`,
   `player_damage_taken`), and `boss_damage` (closest to objective damage).
   *Proposed amendment:* populate these columns from the final `stats`
   entry and note the source.

6. **Rank brackets are numeric badge values, and the matchup baseline
   endpoint cannot bucket by them.** `baseline_*.rank_bracket TEXT`
   suggests named brackets; actually all rank filtering is numeric
   `min/max_average_badge` (0–116). `hero-counter-stats` (the matchup
   baseline source) has **no** badge bucketing — one snapshot per bracket
   costs one request per bracket. `hero-stats` does offer
   `bucket=avg_badge` in a single call.
   *Proposed amendment:* make `rank_bracket` an integer pair
   (`badge_min`, `badge_max`) or store the single badge level as INTEGER;
   pick a bracket scheme (e.g. 11 tiers) that keeps a baseline snapshot to
   ~11 requests per endpoint.
   *Verified 2026-06-13 (gate spike 08, `out/08_*`):* 12 gapless decade
   brackets `[0,9],[10,19],…,[100,109],[110,116]` re-sum to ~96.0% of the
   single `[0,116]` call on BOTH `hero-counter-stats` and
   `item-stats?bucket=hero` (counter 31.26M/32.55M, item 263.1M/273.9M). The
   `[0,9]` bracket is empty and the decades leave no gaps, so the missing ~4%
   is matches with an unknown (NULL) average badge. Bracketed baselines are
   therefore RATED-only by design; the unrated tail is excluded (no all-ranks
   dual row). `item-stats?bucket=hero` honors `min/max_average_badge` (the
   bracketed sum does not overshoot the full-range sum).
   *Verified 2026-06-15 (gate spike 09, `out/09_*`): the badge filter does NOT
   partition cleanly at single-badge resolution.* Summing 117 per-INTEGER atoms
   (`min_average_badge == max_average_badge == v`, v=0..116) on hero-counter-stats
   reproduces only **85.2%** of the 12-decade total (26.63M vs 31.26M; all 130
   calls returned 200, no errors). i.e. width-1 badge windows DROP ~15% of rated
   matches that the width-10 decades catch — most plausibly because a match's
   *team-average* badge is effectively fractional and rarely lands exactly on an
   integer, so integer-edged brackets leave uncovered gaps between them (avg 9.5
   is in neither [0,9] nor [10,19]). `min_matches=0` does NOT change this (re-run
   confirmed 0.852), so it is not a pair-count threshold effect. Width sweep
   (spike 11, counter, min_matches=0): the leak is monotonic in bracket width --
   more boundaries, more gap loss:

   | width | brackets | sum / decade | sum / full |
   |------:|---------:|-------------:|-----------:|
   |     1 |      117 |        0.852 |      0.818 |
   |     2 |       59 |        0.899 |      0.863 |
   |     3 |       39 |        0.941 |      0.903 |
   |     5 |       24 |        0.959 |      0.921 |
   |    10 |       12 |        1.000 |      0.960 |

   **Consequence:** no sub-decade width reconciles to within 2% of the decade
   total; decade brackets remain the finest CLEAN baseline partition the API
   supports. Per-badge / subrank-granular baseline SCOPES are not feasible via
   this filter without a few-to-15% systematic undercount. (Subrank RANK display
   metadata is unaffected; it doesn't depend on the badge filter.)

7. **Analytics default time window is the last 30 days, not all-time.**
   `min_unix_timestamp` defaults to "30 days ago" per the OpenAPI spec
   (`out/03_openapi.json`). Omitting filters does NOT give an all-time
   baseline; pass an explicit `min_unix_timestamp` (e.g. 0) for that.

8. **Analytics filter `game_mode` is a STRING variant, not the numeric
   match-metadata value.** The `/v1/analytics/*` endpoints expect
   `game_mode=normal` (also `street_brawl`, …); passing the numeric
   `game_mode=1` that match metadata uses returns HTTP 400
   ("unknown variant `1`"). Verified 2026-06-13 (gate spike 08). The
   match-metadata `game_mode` is still the integer axis (1 = Normal,
   4 = Street Brawl — see below). `crates/ingest/src/maintenance.rs` baseline URLs now
   send `game_mode=normal`.

---

## Account ID format and `to_account_id()`

`GET /v1/players/{account_id}/match-history` was called with both formats
(`out/01_match_history_account_id32.json`, `out/01_match_history_steamid64.json`):

| Input | Result |
| --- | --- |
| `891231519` (32-bit account ID) | 200, 322 matches |
| `76561198851497247` (SteamID64) | 200, byte-identical response |

The server normalizes SteamID64 to the 32-bit account ID, but the OpenAPI
spec documents the parameter as "The players `SteamID3`" with
`format: int32` — so SteamID64 acceptance is undocumented behavior.
**Normalize client-side and always send the 32-bit account ID.**

**`to_account_id()` helper (Phase 1 utility):** friends will paste any of:

- 32-bit account ID / friend ID: use as-is (`891231519`)
- SteamID64: `account_id = steamid64 - 76561197960265728`
  (76561198851497247 → 891231519, verified)
- Profile URL `steamcommunity.com/profiles/<steamid64>`: extract the
  number, subtract as above
- Vanity URL `steamcommunity.com/id/<name>`: not resolvable offline —
  needs Steam's `ResolveVanityURL` (requires an API key) or
  `GET /v1/players/steam-search?search_query=...` on deadlock-api;
  acceptable to reject with a helpful message at first.

Heuristic: values ≥ 76561197960265728 are SteamID64; smaller positive
integers are account IDs.

---

## Steam Personas (`GetPlayerSummaries`, Phase 1 of 3)

Source of the display names the read layer shows instead of bare account IDs.
This is the **Steam Web API**, not deadlock-api, so it has its own key and its own
rate budget (we give it a separate token bucket; it never spends the deadlock
1-req/5s budget).

> Provenance note: field shapes below are from Steam's **official Web API docs**
> (stable, public) — not yet confirmed against a live archived response because
> the spike machine has no `STEAM_API_KEY`. The first real maintenance run archives
> a sample into `raw_api_responses` (URL with the key **redacted**); paste that
> sample path here once captured. **TODO: live-verified sample path.**

```text
GET https://api.steampowered.com/ISteamUser/GetPlayerSummaries/v0002/
        ?key=<STEAM_API_KEY>&steamids=<id1>,<id2>,...
```

- **Auth:** requires a key (unlike Steam News). No key → the whole feature no-ops
  and the app falls back to account IDs.
- **Input:** comma-separated **SteamID64**s, **up to 100 per call**. Forward
  conversion `to_steamid64(account_id) = account_id + 76561197960265728` (inverse
  of `to_account_id`). Skip `account_id <= 0` — anonymized players have no Steam ID.
- **Response:** `{"response": {"players": [ {...} ]}}`. Fields we use per player:

  | Field | Use |
  | --- | --- |
  | `steamid` | SteamID64 string; convert back to map to `account_id` |
  | `personaname` | display name → `steam_personas.persona_name` |
  | `avatarfull` | 184px avatar URL → `steam_personas.avatar_url` |

- **Private / missing profiles** are simply **omitted from `players[]`** — never an
  error. We write a NULL-name placeholder row for them so they age out of the
  refresh query instead of being re-requested every cycle.
- **Secret handling:** the key rides in the query string, so the archived URL is
  stored with the key replaced by `***` (the response body carries no key).

---

## Endpoints verified

| Endpoint | Purpose | Raw sample |
| --- | --- | --- |
| `GET /v1/players/{account_id}/match-history` | discovery loop | `out/01_match_history_account_id32.json` |
| `GET /v1/matches/{match_id}/metadata` | full match ingestion | `out/02_match_metadata_86714494.json` |
| `GET /v1/analytics/hero-counter-stats` | matchup baselines | `out/03c_counter_default.json` |
| `GET /v1/analytics/item-stats` | item baselines | `out/03d_item_stats_hero7.json` |
| `GET /v1/analytics/hero-stats` | per-badge hero baselines | `out/03d_hero_stats_badge_bucket.json` |
| `GET /v1/assets/ranks` | badge → name mapping | `out/03c_ranks.json` |
| `GET /v1/players/{account_id}/mmr-history` | per-match rank series | `out/12_mmr_history.json` |
| `GET /v1/players/mmr?account_ids=...` | current rank (batch) | `out/12_batch_mmr.json` |
| `GET /v1/patches/big-days` | big-patch dates | `out/03c_big_days.json` |
| `GET https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/?appid=1422450` | era candidates | `out/04_steam_news.json` |

Also present in the OpenAPI spec (103 paths, `out/03_openapi.json`) and
relevant later: `/v1/players/{account_id}/mmr-history` (rank per match —
the Overview screen's MMR graph), `/v1/players/{account_id}/enemy-stats`
and `/mate-stats`, `/v1/assets/heroes`, `/v1/assets/items`, `/v1/patches`
(Valve forum RSS as JSON), `/v2/patches`, `/v1/matches/{match_id}/metadata/raw`.

---

## Player rank / MMR history (verified 2026-06-27, spike 12)

Confirms and supersedes the assumptions in contradiction 1 about how per-player
rank is fetched. Probed for the tracked self account 891231519
(`spikes/12_rank_history.py`).

**`GET /v1/players/{account_id}/mmr-history` (`out/12_mmr_history.json`)** —
returns a JSON array, one row per **ranked** match, ascending by `start_time`.
184 rows for the self account spanning 2024-10-10 → 2026-06-26. Each row:

```json
{"account_id": 891231519, "match_id": 90758660, "start_time": 1782447104,
 "player_score": 29.33, "rank": 55, "division": 5, "division_tier": 5}
```

- **Each row carries its OWN timestamp.** `start_time` is a unix-seconds int,
  present on 100% of rows (184/184), as is `match_id` (184/184, all distinct).
  So the series does NOT need to be joined to `matches` to be ordered or dated —
  store `start_time` and order by it directly.
- **Rank encoding.** `rank == division*10 + division_tier` for **every** row
  (verified all 184). `division` is the tier (0..11; 0..7 observed),
  `division_tier` is the subtier (0..6). So `rank` IS the badge in our existing
  `tier*10 + subtier` convention — `tier = rank // 10`, `subtier = rank % 10` —
  and maps straight onto the `ranks` table (badge 55 = tier 5 subtier 5). Store
  `rank` as `account_rank_history.badge`.
- **Completeness vs. ingestion.** The series is independent of which matches we
  ingested: 2 of the 184 match_ids are absent from our `matches` table today and
  would be silently dropped by `mmr_series`'s current INNER JOIN to `matches`
  (the gap is larger for non-self tracked accounts, whose full ranked history we
  never ingest). Decouple the query from `matches`.

**Current rank — two candidates probed:**

- `GET /v1/players/{account_id}/card` → **HTTP 403, Patreon-only**
  (`out/12_card.json`: `"This endpoint is only available to Patreon
  subscribers."`). `ranked_badge_level`/`ranked_rank`/`ranked_subrank` exist in
  the schema but are NOT accessible. Do not use.
- `GET /v1/players/mmr?account_ids=<id>` (Batch MMR, `out/12_batch_mmr.json`) →
  **HTTP 200**, returns exactly the single latest `MMRHistory` row per account
  (here match 90758660, rank 55 — identical to the last `mmr-history` row).
  Accepts a comma-separated `account_ids` list (+ optional `max_match_id`), so
  one call covers all tracked accounts. This is the clean current-rank source;
  note it equals the most-recent `mmr-history` row, so current rank can also be
  derived as `MAX(start_time)` from the stored series without an extra call.

> **Superseded 2026-11-10 (spike 15).** Both endpoints above are gone (HTTP 404
> for every account). `mmr-history` stopped returning legacy rows after the Jul 30
> cutover and later disappeared entirely; the "full history" it once returned now
> survives only in our `account_rank_history`. See "Ranked seasons and rank
> systems" below.

---

## Ranked seasons and rank systems (verified 2026-11-10, spike 15)

Spike `spikes/15_ranked_seasons.py`; raw bodies in `spikes/out/15_*`. Part A is
read-only over `data/tracker.db` and the archive, and Part B made 8 live
requests through the shared `TokenBucket` stamp.

**Two rank systems share one badge encoding.** The badge is still
`tier*10 + subtier`, but the names behind each tier changed at the Jul 30 2026
Matchmaking Update:

| tier | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| legacy | Obscurus | Initiate | Seeker | Alchemist | Arcanist | Ritualist | Emissary | Archon | Oracle | Phantom | Ascendant | Eternus |
| seasonal | Obscurus | Initiate | Seeker | Acolyte | Sentinel | Mystic | Ritualist | Emissary | Oracle | Phantom | Ascendant | Eternus |

So badge 55 is Ritualist 5 (legacy) and Mystic 5 (seasonal).
- **Colors are unchanged per tier position.** Tier 5 is `#DDA326` in both
  systems. The API kept each color on its tier, not on its name.
- **Legacy metadata is archived:** `raw_api_responses` id 3551, fetched
  2026-07-29T01:56:01Z. This was the last legacy body; 4042, fetched 2026-08-02,
  is the first seasonal one.
- **The `ranks` table has already been overwritten** with the seasonal names,
  because `refresh_assets` upserts by tier.
- **Beta Season 2 did not change names, colors or art.** The `/v1/assets/ranks`
  body is identical from 2026-09-07 through 2026-11-09 (ids 4406 to 5782), so
  S1 and S2 are one rank system.

**Season windows: `GET /v1/assets/ranked-seasons`** (`out/15_ranked_seasons.json`).
This endpoint is new since the June spec. It takes `language` and `client_version`
params and returns one object per season, with `intervals[]` carrying
`start_timestamp` and `end_timestamp` (unix seconds):

| season (`name` / `class_name`) | start (UTC) | end (UTC) | calibration_matches | calibration_max_rank |
| --- | --- | --- | --- | --- |
| Beta Season 1 / `season_1` | 2026-07-30T17:00:00 | 2026-11-05T20:00:00 | 8 | 86 |
| Beta Season 2 / `season_2` | 2026-11-05T20:00:00 | 2027-03-11T22:00:00 | 8 | 101 |

Notes on the season windows:
- **Contiguous intervals:** each season ends exactly where the next begins.
- **Legacy is not listed.** Nothing before S1 appears in this endpoint.
- **Other fields** (recorded, not used): `ranked_type`, `min_wins`,
  `min_hero_wins` / `min_hero_unlock_points`, `min_hero_unlocks`,
  `base_win_loss_point_grant`, `valid_party_sizes`, `leaderboard_id`, and
  `rank_info[]` (`sub_rank_xp`, `rank_end`, `badge_shields`, `sub_rank_shields`).

The archive agrees with these boundaries:
- **S1 start:** the last legacy rank row (any account) is 2026-07-28 22:31:30.
  The first Ranked game in any archived match-history is 2026-07-30 20:08:50.
  The "Matchmaking Update" Steam news post (archive 4043, GetNewsForApp
  `gid 1839676055886206`) went up 2026-07-30 19:14:37, about 2 h after the
  17:00 start.
- **S2 start:**
  - The "Ranked - Beta Season 2" post went up 2026-11-05 19:58:14 ("begins now").
  - The self account's first S2 game, 131908805 at 21:40:11, already has
    `ranked_display_badge = 45`.
  - Its last S1 game, Nov 4 22:09, had 36.
- **The Steam news text disagrees with the API.** It said "2pm PDT", which would
  be 21:00 UTC (and DST had already ended, so 2pm Pacific was 22:00 UTC).
  The API's 20:00 is the value the game client ships, so it is the one to trust.

**Badge art for the two systems is at two different paths, and both resolve** (B4):

| path | status | content | image |
| --- | --- | --- | --- |
| `.../images/ranks/rank{tier}/badge_lg.png` | 200, 241 849 B | legacy art | tier 5 is the Ritualist dagger |
| `.../images/ranks/rank{tier:02d}_lg.png` | 200, 101 791 B | seasonal art | tier 5 is the Mystic creature |

- **Different images:** the two files have different sha256 hashes.
- **What the API now returns:** `/v1/assets/ranks` `images.large` gives the
  seasonal path. It also adds `chalk`, `chalk_webp` and `subrank{1..6}` keys.
- **Subrank art moved:** `large_subrank{n}` now points at
  `api.deadlock-api.com/v1/assets/ranks/{tier}/{subrank}/image`.
- **The app is out of date:** it still builds the legacy path for every badge.
- **`client_version` param:** it still exists on `/v1/assets/ranks`. It was not
  needed, because the legacy art is still served at the old path.

**Per-match rank source after the cutover:**
- `GET /v1/players/{id}/mmr-history`, `/v1/players/mmr` and
  `/v1/players/mmr/distribution` all return **HTTP 404** as of 2026-11-10. The
  worker's ranks loop has been getting 404 for every account (archive ids
  6439–6445). The last 200 was 2026-11-02.
- Their replacements, `/v1/players/{account_id}/rank`, `/v1/players/rank?account_ids=`
  and `/v1/players/rank/distribution`, return only the **latest** rank
  (`{badge, rank, subrank, last_match}`).
  - These replacements were read from the spec only. No live call was made.
  - Their description says the badge includes the progress from the last match.
  - Within Eternus, the subrank is a percentile cut that Valve recomputes daily.
- Before it disappeared, mmr-history had already **dropped legacy history**.
  The self account's body went from 193 rows (Jul 29) to `[]` (Aug 2), then to
  3, 6 and 17 rows, all of them post-cutover. **Our legacy rows exist only in
  `account_rank_history`**, and an account added from now on cannot get legacy
  history.
- **mmr-history rows were Ranked-only after the cutover.** All 16 seasonal rows
  for the self account are on `match_mode == 4` games, and none of the 139
  `match_mode == 1` games has a row. Before the cutover, every row was
  `match_mode == 1`, because there was one queue.

**Match-history now carries per-match rank: four new fields.** These are on
every row of `GET /v1/players/{id}/match-history` (`out/15_match_history.json`,
597 rows):

```text
ranked_calibration_match (int), ranked_display_badge (int | null),
ranked_delta (int, rank points), ranked_used_demotion_protection
```

`ranked_display_badge` is an int only on Ranked rows (30 of 30). It is `null`
on the other 567 rows, including every pre-cutover row, so legacy ranks cannot
be re-derived from match-history.

- **On Ranked games (`match_mode == 4`):**
  - Calibration games count `ranked_calibration_match` 1→8 with
    `ranked_display_badge = 0`. On the self account, games 3–7 had no
    mmr-history row.
  - The 8th game (placement) carries the first real badge (34), and so did its
    mmr-history row.
  - After that, `ranked_calibration_match = 0`.
- **`ranked_display_badge` equals the stored mmr-history `rank` on 16 of 16
  shared matches** (S1, Aug 5 → Oct 31). It covers the S2 games too (45). So
  match-history is a drop-in per-match source for the seasonal system.
  `match_mode == 4` means Ranked; `1` is the standard unranked queue.
- **`start_time` equals the stored `recorded_at`** on all 209 matches that
  appear in both. **Ingestion now uses this source:** discovery writes
  `account_rank_history` from every `match_mode == 4` row with a badge above 0
  (`crates/ingest/src/ranks.rs`), and the mmr-history fetch has been removed.
- **Returning players do not recalibrate in S2.** The self account's first S2
  game has `ranked_calibration_match = 0`.

**Other observations:**
- **Encoding:** `rank == division*10 + division_tier` held for 63 of 63 seasonal
  mmr-history rows.
- **Duplicate row:** the API sent match 98476826 twice. The
  `(account_id, match_id)` upsert absorbs it.
- **Eternus:** not observed in either system. The highest badges seen are
  legacy 105 and seasonal 86. Assume tier 11 is `11x` in both, as `tier*10`
  implies, but this is unverified.
- **Ground truth on 2026-11-10:** the self account is Sentinel V (badge 45) in
  game. The latest stored `account_rank_history` row is 36 (Acolyte VI,
  2026-10-31), which is **stale**, because no S2 row was ever ingested.
  Match-history `ranked_display_badge` on the S2 games is **45, which agrees**.
- **Pre-ranked rows:** 11 `account_rank_history` rows predate 2024-10-10, all on
  account 1271661760 and all with badge 0. The first non-zero badge in our data
  is from 2024-11-23.
- **`average_badge_team0/1`** in match metadata is 0 on all 487 post-cutover
  matches we hold (pre-cutover: 26 of 384 were 0).

---

## Match history response shape

A plain JSON array (322 entries for account 891231519 — apparently the
full history, no pagination parameters exist; only a `force_refetch` flag
that triggers stricter rate limits). Fields per row, all observed non-null
unless noted:

```text
account_id, match_id, hero_id, hero_level, start_time (unix s),
game_mode (int, 1=normal), match_mode (int), player_team (0/1),
player_kills, player_deaths, player_assists, denies, net_worth,
last_hits, team_abandoned (bool), abandoned_time_s (null),
match_duration_s, match_result, objectives_mask_team0/1,
brawl_score_team0/1 (null), brawl_avg_round_time_s (null)
```

**`match_result` is the winning team's number, not a won-flag.** Verified
by spike 05: match 86707774 had `player_team=0, match_result=1` and its
metadata says `winning_team=1` (`out/05_match_metadata_86707774.json`).
So: `won = (player_team == match_result)`. Note history rows already carry
enough (hero, K/D/A, result) for the Overview's "last 10 matches" without
metadata.

**`game_mode` values: `1` = Normal, `4` = Street Brawl** (verified 2026-06-13
from account 891231519's history). The `brawl_score_team0/1` and
`brawl_avg_round_time_s` fields are populated *only* on `game_mode=4` rows and
null on `game_mode=1` rows, which is what identifies Brawl: match 86704689 has
`game_mode=4` with `brawl_score_team0=3, brawl_score_team1=1,
brawl_avg_round_time_s=185`, while matches 86707774 and 86714494 have
`game_mode=1` and null brawl fields. `match_mode` (separate axis, e.g. ranked
vs unranked) was `1` on every observed row, so its value mapping is not yet
verified. **Implication for analytics:** matchup/lane analysis is meaningful
only for the standard mode, so personal queries default to `game_mode=1` and
must never lump Brawl in with Normal. Other `game_mode` values (sandbox, bots,
etc.) are not yet observed — treat anything other than 1/4 as unverified.

---

## Match metadata: field population

`GET /v1/matches/{match_id}/metadata` returns `{match_info, hero_build_ids,
banned_hero_ids}`, ~1.2–1.6 MB per match. Verified against two matches.

Match-level (`match_info`), mapping to the `matches` table:

| Spec column | Found? | Actual source |
| --- | --- | --- |
| `match_id`, `start_time`, `duration_s` | yes | same names (`start_time` unix int) |
| `game_mode` | yes | `game_mode` + `match_mode` (ints) |
| `winning_team` | yes | `winning_team` (0/1; also `match_outcome`) |
| `patch_id` (game version) | **no** | absent — see contradiction 3 |
| `average_badge` | partly | `average_badge_team0`, `average_badge_team1` (e.g. 53 = tier 5 subtier 3) |

Per-player (`match_info.players[]`, 12 entries), mapping to `match_players`:

| Spec column | Found? | Actual source |
| --- | --- | --- |
| `account_id`, `hero_id`, `team` | yes | same names (+ `player_slot`) |
| `lane` | yes | `assigned_lane` (integer) |
| `party_id` | **no** | absent — see contradiction 2 |
| `badge` | **no** | absent — see contradiction 1 |
| `kills`, `deaths`, `assists` | yes | same names |
| `net_worth`, `last_hits`, `denies` | yes | same names |
| `player_damage`, `obj_damage`, `healing` | derived | last entry of `stats[]`: `player_damage`, `boss_damage`, `player_healing` |
| `won` | derived | `team == winning_team` |

Item purchases (`players[].items[]`, ~40 entries/player):

- `game_time_s` (purchase time, present), `item_id`, `sold_time_s` (0 =
  never sold, >0 = seconds into match when sold), `flags`,
  `imbued_ability_id`, `upgrade_id`, `upgrade_info`.
- **Caution:** the array mixes shop purchases with ability/level-up entries
  (same `item_id` recurring with changing `upgrade_id`). Filter entries by
  membership in `/v1/assets/items` shop items before inserting into
  `match_item_purchases`.

> **Expansion (spike 13, 2026-07-07):** the mixed-array semantics are now
> fully characterised — see "Ability level-up entries" below. Two corrections
> to the caution above: (1) the clean discriminator is the assets
> `type == "ability"` field, not "recurring item_id"; (2) `imbued_ability_id`
> is a property of *shop* entries (it names the ability an imbue item is bonded
> to), **not** of ability level-up entries — those always carry
> `imbued_ability_id == 0`. So `imbued_ability_id` does not help identify or
> order ability level-ups.

Also present and worth knowing about (lives in `raw_json` for later):
`death_details[]` (per death: `game_time_s`, `death_duration_s`,
`killer_player_slot`, `death_pos`, `killer_pos`, `time_to_kill_s`; checked
against stored matches 2026-12-30), `stats[]` time series
(net worth, damage, healing, accuracy every ~3 min), `damage_matrix`,
`match_paths` (positions), `objectives[]`, `mid_boss[]`, `accolades[]`.

---

## Per-player `stats[]` time series — early-game net worth (verified 2026-06-21)

Spike for the laning report: does per-match TIME-SERIES net worth exist (net
worth at, say, the 10-minute mark), or only end-of-match totals? **It exists, and
is already archived** — no new fetch is needed. Confirmed by re-inspecting two
already-archived matches (`out/02_match_metadata_86714494.json`,
`out/05_match_metadata_86707774.json`); no live call was made, so this finding
spent zero rate-limit budget.

Each `match_info.players[].stats[]` snapshot carries the cumulative state at a
`time_stamp_s`. Verified facts about the series:

- **Cadence:** a snapshot every **180 s** through 900 s, then every **300 s**
  (180, 360, 540, 720, 900, 1200, 1500, …). The cadence is the same in both
  matches; the count of snapshots is just `floor` of the match duration.
- **Coverage:** all **12/12** players carry a non-empty `stats[]` in both
  matches (including the anonymized `account_id == 0` players).
- **Fields per snapshot used for laning:** `net_worth` (present), `denies`
  (present), and **`creep_kills`** (present) — the cumulative last-hit count.
  Note the per-snapshot **`last_hits` field is `null`**; `creep_kills` is the
  in-series last-hit proxy. (The flat per-player `last_hits` total still exists;
  it just isn't broken down inside `stats[]`.) Each snapshot also has the full
  gold breakdown (`gold_lane_creep`, `gold_player`, `gold_neutral_creep`, plus a
  structured `gold_sources[]` array — enumerated in full below under
  "`stats[]` gold breakdown fields"), `level`, `kills`/`deaths`/`assists`, and
  the damage/healing totals finding 5 reads from the last entry.
- **No exact 600 s sample.** Because samples land on the cadence above, there is
  no snapshot at exactly 10:00 — the nearest are 540 s and 720 s. A consumer
  wanting "net worth at the 10-minute mark" must pick a snapshot rather than read
  one off: the laning report takes the **latest snapshot with
  `time_stamp_s <= 600`** (so 540 s in a normal match), and treats a match that
  never reached that mark as having no laning sample (NULL, never a fabricated 0).

**Consequence:** the laning report derives its lane-end net worth / last hits /
denies straight from `stats[]` in `raw_json`, backfilling historical matches via
`reprocess-archive` with no API calls (the same pattern as `kill_events`).

---

## `stats[]` gold breakdown fields (verified 2026-07-09, spike 14)

Spike to scope a later "souls over time vs your rank" feature: what soul-income
breakdown do the `stats[]` snapshots actually carry, and is it a complete
decomposition of `net_worth`? Answered entirely from already-archived data — no
live call, **zero rate-limit budget**. Verified over the 480 stored matches
(5,160 player-timelines / 44,624 snapshots) and cross-checked against the
git-tracked fixtures `out/02_match_metadata_86714494.json` and
`out/05_match_metadata_86707774.json`. **It is a two-layer breakdown, and a
complete decomposition of net worth for real (game_mode 1) matches.**

- **Scalar fields (11).** Every snapshot carries these, **100% present, 0% null,
  100% monotone non-decreasing** across all 44,624 snapshots:
  `gold_lane_creep`, `gold_lane_creep_orbs`, `gold_player`, `gold_player_orbs`,
  `gold_neutral_creep`, `gold_neutral_creep_orbs`, `gold_boss`, `gold_boss_orb`,
  `gold_treasure`, `gold_denied`, and `gold_death_loss`. All are income *credits*
  except **`gold_death_loss`, which is a debit** (souls lost on death).
- **`gold_sources[]` array.** Each snapshot also carries `gold_sources[]`, one
  entry per income `source` (an integer enum **1–13**) shaped
  `{source, kills, damage, gold, gold_orbs}`. This is **strictly richer** than
  the scalar fields: the scalars are roll-ups of sources 1–7, while the small
  passive sources **8–13 appear only here** (present 94.7% for 8–12, 56.4% for
  13). Source → meaning, from the observed kills/damage profile:
  `1` = hero kills, `6` = assist share (kills but no damage) → together these
  are `gold_player`; `2` = lane creep; `3` = neutral creep; `4` = boss;
  `5` = **treasure** (urn/idol/sacrifice-style, no kills/damage) → `gold_treasure`;
  `7` = denies → `gold_denied`; `8`–`13` = passive/non-combat income
  (comeback, ability, etc.), not surfaced by any scalar field. Verified
  `gold_player = source 1 + source 6` on the fixtures (`5159 + 4522 = 9681`).
- **Sum vs `net_worth`:** `Σ gold_sources(gold + gold_orbs)` reconstructs
  `net_worth` **within 5% for 97% of player-timelines in `game_mode == 1`**
  (median residual ~1%) — an effectively-exact decomposition. The scalar credits
  alone undercount by ~5% because they omit sources 8–13. **`game_mode == 4`**
  (a bot-like mode; 150 matches / 1,199 timelines here) carries a **synthetic
  `net_worth` ramp with an all-zero gold breakdown** — 0% reconcile — so any
  income baseline must **filter on game_mode** (its fields are present and
  non-null but *zero*, so a presence check does not catch it).
- **Coverage across match age:** the scalar set is present & non-null in 100% of
  snapshots in every month (2024-08 → 2026-06) and every era; `gold_sources[]`
  present for 100% of players in every era; anonymized `account_id == 0` players
  carry the full breakdown too. Cadence is the standard 180 s → 300 s.

**Consequence:** a future souls-over-time feature can read cumulative income by
source straight from `stats[]` (income *by source* is given, not derived),
backfilling history via `reprocess-archive` with no API calls — provided it
excludes `game_mode == 4`. Design and effort estimate live in
`spikes/14_gold_breakdown.md`.

---

## Damage taken: `damage_matrix` and `stats[].player_damage_taken` (verified 2026-06-28, damage-taken spike)

Spike for the damage-taken report: can we recover (a) how much damage you take
per game and (b) which enemy heroes deal it, from already-archived raw_json with
no new fetch? **Yes for both** — re-inspecting two archived matches
(`out/02_match_metadata_86714494.json`, `out/05_match_metadata_86707774.json`);
no live call, zero rate-limit budget.

- **`match_info.damage_matrix`** shape (end-of-match, per-source time series):
  - `damage_dealers[]`: one entry per source player, keyed by
    `dealer_player_slot` (a `player_slot`, 0–12; **slot 0 = environment /
    non-roster**, e.g. creeps/towers/boss), holding `damage_sources[]`.
  - each source: `damage_to_players[]` (one entry per victim, keyed by
    `target_player_slot`, with a **cumulative** `damage[]` series) and a
    `source_details_index` into `source_details`.
  - top-level `sample_time_s[]` gives the timestamp of each `damage[]` index;
    arrays vary in length (a source that went active late has fewer samples).
  - `source_details.stat_type[]` (0 Bullet … noisy: also Ability/Melee/Unknown/
    Misc/UnknownAbility) and `source_details.source_name[]`.
  - **"Damage dealt TO you"** = read your slot as `target_player_slot`, take
    **each source's final (cumulative) `damage[]` value**, sum per
    `dealer_player_slot`, then map the dealer slot → hero via
    `match_info.players[].player_slot`/`hero_id`.

- **Reconciliation caveat (important):** `damage_matrix` is **gross,
  pre-mitigation** output damage. It does **not** equal net
  `player_damage_taken`: for one player the enemy-team `damage_matrix` total was
  ~157k vs a net `player_damage_taken` of 48k. So `damage_matrix` is sound for a
  *relative* per-enemy ranking, but is **not** an absolute damage-taken total.

- **No reliable by-type split of damage taken.** The only type signal is
  `source_details.stat_type`, which is noisy and lives only on the gross scale;
  there is no weapon/spirit split of net damage taken anywhere. The damage-taken
  *total* therefore comes from `stats[]`, not a type breakdown.

- **`stats[].player_damage_taken`** is present for all 12 players, a per-tick
  cumulative series whose **last** entry is the net total — the same `stats[]`
  the `player_damage`/`healing` totals already read (contradiction 5). This is
  the clean source for the per-game damage-taken metric and its live population
  baseline.

**Consequence:** total damage taken is materialized into
`match_players.player_damage_taken` (from `stats[]`) and surfaced as a
continuous Performance metric (lower-is-better) against a live population
baseline; the per-enemy-hero ranking is materialized into `damage_taken_sources`
(from `damage_matrix`) and surfaced on the Deaths screen as a raw relative
ranking (no verdict). Both backfill via `reprocess-archive` with no API calls,
the same pattern as `kill_events` and `laning_stats`.

---

## Analytics endpoints: filters and rank granularity

All analytics endpoints share these query params (full list per endpoint
in `out/03_openapi.json`):

- `min/max_unix_timestamp` — filter by match start time. **Date-range
  filtering works**, so eras map directly onto explicit timestamp ranges.
  Verified shrinkage on `hero-counter-stats`: default 30 d ≈ 33.4 M
  matches_played summed, last 7 d ≈ 5.87 M, 7 d + Eternus-only ≈ 0.16 M
  (`out/03c_counter_default.json`, `..._7d.json`, `..._7d_eternus.json`).
- `min/max_average_badge` (0–116) — see badge encoding below.
- `min/max_match_id` — alternative era boundary (IDs are monotonic).
- `min/max_duration_s`, `min_matches`, `account_id(s)`, `game_mode`
  (STRING variant here — `normal`/`street_brawl`/…, not the numeric
  match-metadata value; see contradiction 8).
- **No patch/version filter exists.** Eras must be expressed as timestamp
  or match-id ranges. Default window is the last 30 days (contradiction 7).

**Badge encoding:** `badge = tier * 10 + subtier`, subtier 1–6. Tiers from
`/v1/assets/ranks` (`out/03c_ranks.json`): 0 Obscurus, 1 Initiate,
2 Seeker, 3 Alchemist, 4 Arcanist, 5 Ritualist, 6 Emissary, 7 Archon,
8 Oracle, 9 Phantom, 10 Ascendant, 11 Eternus. Observed buckets in live
data: 12–116, 65 distinct values (no tier 0, no badge 11 in that window),
see `out/03d_hero_stats_badge_bucket.json`. **Finest granularity: a single
badge value** (tier+subtier) via equal `min_average_badge` and
`max_average_badge`. Note the filter applies to the *match's team-average*
badge, not to individual players.

**`/v1/assets/ranks` shape (verified 2026-06-15, spike 10, `out/10_assets_ranks.json`):**
12 entries, each `{tier, name, color, images}`. The `images` object carries
the badge art. All 12 tiers have `images.large` / `large_webp`
(`.../ranks/rank{tier}/badge_lg.png`). **Tiers 1–11** additionally have
per-subrank art `images.large_subrank{1..6}` (+ `_webp`, + `small_subrank{1..6}`
variants), following the pure pattern
`.../ranks/rank{tier}/badge_lg_subrank{subtier}.png`. **Tier 0 (Obscurus) has
NO subrank art** (only `large`/`small`). Subrank URLs follow a pure
tier+subtier pattern if ever needed (subrank 6's badge is `badge_lg_subrank6.png`,
which the asset depicts with stars). **Currently unused:** because the badge
filter only partitions cleanly at decade/tier granularity (finding 6), the rank
selector and baselines are tier-granular, so `/api/ranks` derives only the
per-tier `badge_lg.png` and does not expand subranks.

> **Changed 2026-08-02 (spike 15).** The names above are the *legacy* ladder.
> Since the Jul 30 2026 cutover `/v1/assets/ranks` returns the seasonal names,
> `images.large` moved to `.../ranks/rank{tier:02d}_lg.png`, and subrank art moved
> to `api.deadlock-api.com/v1/assets/ranks/{tier}/{subrank}/image`. See "Ranked
> seasons and rank systems".

Endpoint specifics:

- **`/v1/analytics/hero-counter-stats`** — one row per
  `(hero_id, enemy_hero_id)` with `wins`, `matches_played` (exactly what
  `baseline_hero_matchups` needs) plus aggregate K/D/A, net worth,
  obj_damage, etc. for both sides. Has `same_lane_filter` (lane-opponent
  baselines!) and `min_matches`. **No bucket param**, so fetching N rank
  brackets costs N requests (~1,406 rows, ~550 KB each).
- **`/v1/analytics/item-stats`** — one row per item (146 rows for
  hero_id=7) with `wins`, `losses`, `matches`, `players`,
  `avg_buy_time_s` (the spec's `avg_purchase_s`), `avg_sell_time_s`,
  and relative (% of match duration) variants. Filter by `hero_id`. Its
  `bucket` enum is `no_bucket, hero, team, start_time_*, game_time_*,
  net_worth_by_*` — **no `avg_badge` bucket** (a literal
  `bucket=avg_badge` call returns 400, `out/03c_item_stats_badge_bucket.json`),
  so per-bracket item baselines also cost one request per bracket.
  - **`bucket=hero` works and gives per-hero-per-item rows in ONE call**
    (verified 2026-06-13, `out/07_item_stats_bucket_hero.json`): 5,892 rows,
    ~1.4 MB, the **`bucket` field holds the hero_id** (38 distinct heroes,
    values 1–81, all ≤ 83; ~155 items each). Row keys are unchanged from
    `no_bucket` (`item_id, wins, losses, matches, players, avg_buy_time_s`,
    relative variants) — there is no separate `hero_id` key, you read it
    from `bucket`. This means `baseline_hero_item_stats` can be filled with
    **one request per era** (mapping `bucket → hero_id`,
    `avg_buy_time_s → avg_purchase_s`), not one per hero per era. Still no
    badge bucketing, so per-bracket item baselines would remain N requests.
- **`/v1/analytics/hero-stats`** — supports `bucket=avg_badge`: one call
  returns per-hero-per-badge rows (2,470 rows, ~1.1 MB) with
  `wins/losses/matches` and totals, plus `matches_per_bucket`. Useful for
  overall hero baselines at the finest granularity in a single request.

**Hero totals (verified 2026-12-24, spike 16, `out/16_*`).** Fifteen requests, 2026-06-04
to 2026-06-11, Normal:

- `hero-stats?bucket=avg_badge` summed into decades equals `hero-stats` filtered to each
  decade **exactly**, for all 38 heroes in all 11 brackets from 10 to 116. The
  single-badge loss in finding 6 is a property of narrow *filters*, not of the bucket.
- `bucket` is the badge (12 to 116 seen), one row per (hero, badge), and
  `wins + losses == matches`. No bucket below 10 was returned for this window (later
  windows do have one, see the next point). The all-time window
  answered 200 (2,532 rows), where most all-time `item-stats` calls return 504.
- **Bucket 0 is games with no recorded rank** (verified 2026-12-25 from responses the
  worker archived). It appears once the window reaches past the Jul 30 2026 ranked launch,
  and is large: 224M of 300M player-games in the open era. `item-stats` filtered to badges
  0-9 answers 200 with `[]` for the same window, so those games have hero totals but
  **never** item rows, and no retry will change that.
- **Same population as `hero-counter-stats`:** with `same_lane_filter=false`, each hero's
  pair counts sum to exactly 6 x its hero total (bracket 60-69).
- **Consistent with `item-stats`**, though not provable from its rows. The spec describes
  the badge filter in the same words, no item exceeds its hero's total (the highest is
  99.7%), and items per game is 17.0 against 16.97 in our own matches.
- `item-stats` and `hero-counter-stats` default to `min_matches=20`, so **a missing row
  means under 20 matches, not zero**.
- **`hero-counter-stats` defaults to `same_lane_filter=true`.** Leaving it out does not
  give all matchups. Our "overall" call left it out until 2026-12-24, so every
  `same_lane = 0` row stored before then was really a same-lane row. The parameter is now
  always sent, and migration 027 queues those rows for refetching.

Budget note for the nightly baseline snapshot: at tier granularity
(11 brackets), matchups + items is roughly 11 + 11 requests, about
2 minutes at the 1-per-5 s limit. Finest granularity (66 brackets) would
be ~11 minutes. Both fine.

---

## Patch sources for era detection

**Steam News API** (`GetNewsForApp`, appid 1422450 confirmed in the
response, `out/04_steam_news.json`):

- No key required; `?appid=1422450&count=30&maxlength=0` returns mixed
  feeds — filter to `feedlabel == "Community Announcements"`
  (`feedname == "steam_community_announcements"`) to get only Valve posts.
- Item fields: `gid, title, url, is_external_url, author, contents,
  feedlabel, date (unix), feedname, feed_type, appid`.
- `contents` is BBCode-ish on a single line: paragraphs as `[p]...[/p]`,
  change lines start with `- `. No newlines, no `<br>`, no `<li>`.
  Change-line heuristic that works: count regex matches of `\[p\]\s*-\s`.
- Valve's own titles already classify updates:

| Post | Change lines | Chars |
| --- | --- | --- |
| Gameplay Update - 03-06-2026 (major) | 1177 | 92,167 |
| Gameplay Update - 05-22-2026 (major) | 307 | 25,897 |
| Gameplay Update - 04-30-2026 (major) | 162 | 12,211 |
| Minor Update - 06-04-2026 | 14 | 1,348 |
| Minor Update - 05-25-2026 | 1 | 890 |
| Apollo - A Cut Above (hero release) | 0 | 1,295 |

  Calibration: the title prefix (`Gameplay Update` vs `Minor Update`) is a
  near-perfect major/minor classifier on its own; a change-line count
  above ~100 separates the same classes. Hero-release posts have ~0 change
  lines but are era-worthy — score titles that aren't `Minor Update`
  generously.

**deadlock-api patch endpoints** (supplement): `/v1/patches` returns the
Valve forum RSS as JSON (`title, pub_date, link, content_encoded`);
`/v1/patches/big-days` returns just the big-patch dates
(`out/03c_big_days.json`) — but it appears to **lag**: its latest entry is
2026-03-11 even though Gameplay Updates shipped 2026-04-30 and 2026-05-22.
Use Steam News as the primary source, big-days as a sanity cross-check.

---

## Open questions (not yet verified — do not assume)

- Which team number is Amber vs. Sapphire (`data-model.md` says 0 = Amber);
  nothing in the responses names the teams.
- Whether 322 history entries is truly the complete history or capped.
- The cost of each endpoint against the 65,000-unit quota (see "Rate-limit
  quotas"), and whether an API key raises it.

---

## Assets endpoints (verified 2026-06-11)

Raw samples: `spikes/out/06_assets_heroes.json`, `spikes/out/06_assets_items.json`.

### `GET /v1/assets/heroes` — 61 entries

Fields always present: `id` (INTEGER), `name` (TEXT, human-readable e.g. "Infernus"),
`class_name` (TEXT, internal e.g. "hero_inferno"), `images` (object),
`disabled` (bool), `in_development` (bool), `player_selectable` (bool).

Image URL key: `images.icon_hero_card` is the canonical card art URL (present in
58/61). `images.icon_hero_card_webp` is the WebP variant. Other keys:
`icon_image_small`, `minimap_image`, `top_bar_vertical_image`, etc.

Loader mapping to `heroes`: `id → hero_id`, `name → name`,
`images.icon_hero_card → image_url` (may be NULL for 3 unreleased heroes).

IDs are small non-sequential integers: 1–83 range with gaps.

### `GET /v1/assets/items` — 851 entries; 319 are shop items

Counts from the response archived 2026-12-23 (726 and 251 on 2026-06-11).

**Discriminator: `type == "upgrade"`** → shop/purchaseable item. The other 532
entries are `"ability"` (hero abilities, 437) or `"weapon"` (hero gun items, 95).
Only `"upgrade"` entries ever have `item_tier` or `item_slot_type`.

**Filter for `match_item_purchases`**: join `item_id` against the set of IDs where
`type == "upgrade"` (resolves the open question about distinguishing shop
purchases from ability entries in per-player `items[]`).

Fields on every `"upgrade"` entry (319 total):
`id` (INTEGER), `name` (TEXT, always differs from `class_name`; human-readable except on
125 items, 69 of them live and mostly holiday-themed, whose name is an internal
`upgrade_...` id such as `upgrade_yule_log`),
`item_slot_type` (TEXT: `"weapon"`, `"vitality"`, or `"spirit"`),
`item_tier` (INTEGER: 1–5), `cost` (INTEGER, soul cost).
`image` present in 300/319; `shop_image` present in 253/319 — prefer `shop_image`
when loading `items.image_url`, fall back to `image`.

Active vs disabled upgrades: `shopable == True, disabled` absent or False (242
items) are live; `shopable == False, disabled == True` (77 items) are disabled
and should still be loaded (needed to parse older matches).

Loader mapping to `items`: `id → item_id`, `name → name`,
`item_tier → tier`, `item_slot_type → slot_type`,
`shop_image ?? image → image_url`, `cost → cost`, `is_active_item → is_active`,
`disabled → is_disabled`, `component_items → item_components`, and
`tooltip_sections` + `description` + `properties` → `details_json`.

**Descriptive fields** (verified 2026-12-24 from the archived 2026-12-23 response;
trimmed sample in `tests/fixtures/assets_items_details.json`). "Live" is the 242 items above.

- `cost` (INTEGER), `is_active_item` (bool): on every shop item. 81 live items are
  active. All 17 live tier-5 items cost 9999, which looks like a placeholder.
- `description`: object with optional `desc`, `desc2`, `active`, `passive`. Empty for 91
  live items.
- `tooltip_sections`: list of `{section_type?, section_attributes: [...]}`, where
  `section_type` is `innate`, `passive` or `active`. Each attribute may have
  `loc_string` (text) and lists of property names: `elevated_properties`,
  `important_properties`, `properties`, and `important_properties_with_icon`
  (objects with `name`).
- **Neither text source is complete.** Five live items (Spirit Rend, Mystic Reverb,
  Cheat Death, Indomitable, Juggernaut) have text only in `tooltip_sections`, and others
  have extra text there. Leech has text only in `description`. 86 live items have no
  text in either.
- `properties`: object keyed by property name. `value` is a string, number or null, with
  optional `label`, `prefix`, `postfix`, `disable_value`. Most entries are unused
  defaults; `tooltip_sections` names the ones the game shows. Quirks: distances carry
  their unit in the value *and* the postfix (`"8m"` + `"m"`), the prefix `{s:sign}` means
  "show a plus sign", and a few disabled items hold junk (`"asdasd"`, `""`).
- `component_items`: list of `class_name`s, on 64 shop items (61 live), one or two each.
  All resolve to shop items in the same response.
- `upgrades`: stat bonuses, **not** links to other items.
- **Markup:** `span`, `br`, `img`, and inline `svg` with its children. The descriptions of
  41 live items contain an SVG or image. An `img` has an `alt`, and a label with the
  same words usually follows it.

---

## Not-parsed / unfetchable matches (spike, verified 2026-06-19)

Gathered by the throwaway `scripts/spike_not_parsed.py` to decide the
deferral detection rule and give-up policy. Raw bodies archived in
`spikes/out/notparsed_*`.

**The metadata endpoint signals "no data for this match" with HTTP 400,
NOT 404.** Observed body shape:
`{"error":"Match salts for match <id> cannot be fetched","status":400}`.
No 404 / 202 / 425 / 409 / 429 was seen. ("Salts" are the per-match
metadata/replay decryption keys deadlock-api fetches from Steam before it can
return metadata — see the mechanism note in the follow-up section below.)

> **Correction (see follow-up below).** An earlier draft of this section
> claimed these matches' "replays Valve has purged" / are "genuinely gone".
> That was an over-reach: the passive 400 does not say *why* salts are missing,
> and the (a) sample below was fired too fast to trust. The follow-up spike
> tests recoverability properly.

### (a) Are existing `unavailable` rows recoverable? (n=12)

| result | count |
| --- | ---: |
| 400 "salts cannot be fetched" | 12 |

Recovered (now 200): none. **But this result is not trustworthy:** all 12
probes went out in ~1 minute, and fetching salts for an uncached match routes
through Steam, which is rate-limited to **10 req / 30 min per IP** (see
mechanism note). So most of these 400s are likely the rate limit, not missing
data. The follow-up spike re-tests within the limit.

### (b) Signal for the newest matches from live account history

| match_id | already_fetched | status | category | headers |
| ---: | :---: | ---: | --- | --- |
| 89193045 | True | 200 | 200 (data available) | Content-Type=application/json, Cache-Control=public, max-age=604800 |
| 89103814 | True | 200 | 200 (data available) | Content-Type=application/json, Cache-Control=public, max-age=604800 |
| 89034903 | True | 200 | 200 (data available) | Content-Type=application/json, Cache-Control=public, max-age=604800 |
| 88653444 | True | 200 | 200 (data available) | Content-Type=application/json, Cache-Control=public, max-age=604800 |
| 88639055 | True | 200 | 200 (data available) | Content-Type=application/json, Cache-Control=public, max-age=604800 |
| 88579983 | True | 200 | 200 (data available) | Content-Type=application/json, Cache-Control=public, max-age=604800 |

### (c) Does re-requesting change the answer?

No not-ready match was available to re-probe in this run.

---

## How salts/metadata fetching actually works (from OpenAPI, verified 2026-06-19)

From `spikes/out/03_openapi.json` (the live spec), the salts pipeline is:

- **`GET /v1/matches/{match_id}/metadata`** has a `disable_steam` flag
  (default *off*): "skip the Steam fallback when the metadata is not available
  in S3 and return an error instead." So our plain `/metadata` call already
  *does* try Steam. The 400 means even the Steam fallback couldn't get salts.
- **`GET /v1/matches/{match_id}/salts`** is the direct salts fetch. Its
  documented rate limits: **DB 100 req/s, but Steam fallback 10 req/30 min per
  IP** (and 10 req/10 s globally). Uncached old matches always hit the Steam
  path, so a burst of probes self-inflicts 400s.
- **`POST /v1/matches/salts` ("Match Salts Ingest")** lets community members
  submit salts they harvested from their own client — this is how most matches
  get salts in the first place (confirms: salts exist for a match only once
  someone who was in it, running the ingest tool, surfaces it, or Steam still
  serves it).
- **`force_refetch`** is a flag on `/v1/players/{id}/match-history` only
  ("refetch the match history from Steam"). It refreshes the match *list*, NOT
  per-match salts — so it is **not** a lever for recovering a specific match.

## Recoverability re-test, within the rate limit (spike #2, verified 2026-06-19)

`scripts/spike_salts_recovery.py`: 4 `GET /v1/matches/{id}/salts` calls (Steam
fallback on), well spaced, ~30 min after spike #1 so the Steam window had reset,
on the 4 newest `unavailable` matches (ids ~28.2M).

| context | result |
| --- | --- |
| `GET /v1/matches/recently-fetched` | 200, fresh match 89.5M — the fetch pool is **live** |
| 4× `GET /v1/matches/{id}/salts` (spaced) | **4/4 HTTP 400 "salts cannot be fetched"**, **no 429**, no rate-limit headers |

**What this supports (and what it doesn't):** with the pool demonstrably live
and the rate limit *not* blown (no 429), the direct salts fetch still fails for
these old matches. So for them, deadlock-api currently cannot obtain salts from
Steam — most likely because Valve's game coordinator no longer serves
salts/replays for matches this old. This is *not* proof every old match is
permanently gone (n=4), and such a match could still be recovered if a
participant submits salts via `POST /v1/matches/salts` — but our worker can't
trigger that.

**Implications for the drain loop (deferral, crates/ingest/src/drain.rs):**

- The 400-salts signal is **ambiguous by design** between "too new, salts not
  harvested yet" (recoverable soon) and "too old, Steam won't serve them"
  (effectively unrecoverable by us). There is no field that separates them.
- Deferral handles both correctly *because* it retries slowly: hourly retries
  are ~1 req/hour, far under the 10 req/30 min Steam-salts limit, so (i) a NEW
  match's salts get fetched once the pool reaches them, and (ii) 400s that were
  merely **rate-limit fallout from a bulk backfill** (the common case while
  importing an account) clear themselves on a later, unhurried retry. Old,
  truly-unfetchable matches keep failing and are given up after MAX_DEFER_AGE_S.
- This is the corrected justification for the design: NOT "those matches are
  proven gone," but "recoverable ones recover within the retry window; the rest
  age out." The existing `unavailable` rows are therefore left as-is (no requeue
  migration); the nightly revive still re-probes them slowly.

## Ability level-up entries in `players[].items[]` (verified 2026-07-07, spike 13)

Evidence: 480 stored matches decoded from `matches.raw_json` (301 contain the
tracked self player), classified against the archived assets response
`spikes/out/06_assets_items.json`. No API calls. Reproduce with
`python spikes/13_ability_levelups.py`.

**Separation.** Each `players[].items[]` entry is classified purely by the
assets `type` of its `item_id`: `"upgrade"` = shop purchase, `"ability"` =
ability level-up, `"weapon"` = hero gun item. Separation is clean — across all
301 self matches only **2 distinct `item_id`s (9 occurrences)** were absent
from the assets archive (deprecated items), and self players carried 7–16
ability entries each (median 13). Ordering by `game_time_s` gives a valid
level-up timeline in every match.

**One entry = one ability point.** Each `"ability"` entry is a single ability
point spent. The count of entries sharing an `item_id` = points invested in
that ability, always **1–4** (observed distribution: 1×19, 2×183, 3×494,
4×502 — never exceeds 4, i.e. unlock + up to 3 upgrades). The sequence of
`item_id`s ordered by `game_time_s` **is** the player's skill-up order.

**Ability identity (question 2 — yes).** The assets entry for an ability
`item_id` gives:

- `name` (e.g. "Bullet Dance", "Shining Wonder"),
- `ability_type` (slot: `signature`, `ultimate`, …),
- `heroes` (list of hero_ids that can train it).

A match's distinct ability `item_id`s belong to the played `hero_id`: **1196 of
1198** ability item_ids across the sample matched the player's hero via the
`heroes` list (99.8%). Almost every match has exactly **4 distinct abilities**
(292 of 301; 8 matches had 3, one anomalous match had 6 with 2 non-matching
ids — a rare hero-ability-swap / bad-data case, ~0.3%). So the specific ability
and its slot are reliably identifiable; the level reached = its entry count.

**`upgrade_id` is an opaque node token, NOT a level integer.** The first point
of an ability carries `upgrade_id == 0` (a plain level-up) in only ~61% of
matches (184 of 301); in the rest the first point already carries a non-zero
`upgrade_id` (a specific upgrade modifier node was chosen). So `upgrade_id`
cannot be read as an ordinal level — use the entry *count* for level and
`game_time_s` for order. (Mapping `upgrade_id` values to named upgrade nodes is
unverified and out of scope.)

**`imbued_ability_id` belongs to shop entries, not ability entries.** It is
`0` on every one of the 3900+ ability entries examined; it is non-zero on 493
*shop* entries, where it names the ability an imbue item (e.g. "Quicksilver
Reload", "Surge of Power") is bonded to. It is irrelevant to ability-level
tracking.

**Caveat — banked points share a timestamp.** 327 abilities across the sample
had ≥2 points recorded at the *same* `game_time_s` (points banked and spent
together). Ordering is unambiguous *between* distinct timestamps but arbitrary
*within* a tie, so a strict "Nth ability point" order can reorder same-second
points. Level (count) is unaffected.

**Coverage (question 3 — complete).** Every one of the 301 self matches has ≥1
ability entry, including the oldest stored match (2024-10-10) through the newest
(2026-06-26). No older-match gap: the data has been present in `raw_json` for
the full history. (The 179 stored matches without a self player are co-player /
recurring-player matches; ability data is present for all their players too, it
just isn't the tracked account.)

## Ability level-up extraction rule (verified 2026-07-08)

The concrete rule the ingest code (`ingest::parse::derive_ability_events`)
implements, re-confirmed against the committed test fixture
`tests/fixtures/match_metadata_86714494.json` cross-referenced with the assets
archive: for each `players[].items[]` entry, keep it as one **ability point**
iff its `item_id` is an assets `type == "ability"` id (the same discriminator as
the shop-purchase filter, inverted). Within a player, sort the kept entries by
`game_time_s` ascending and assign `point_number` = 1-based ordinal over that
sorted sequence. The ordinal is **derived**, not from the payload — the payload
guarantees only `game_time_s`, and same-second "banked" points therefore **tie**:
their relative order is arbitrary within a tie but exact between distinct
timestamps (matches the banked-points caveat above). The ability reached level
*k* = the count of its entries (1–4). The ability's display name / slot come
from the assets entry (`name`, `ability_type`), loaded into the `abilities`
reference table; the played `hero_id` is stored per event from the player row,
never inferred from the ability's `heroes` list. Fixture cross-check: the trimmed
fixture carries 24 ability entries across its 12 players (2 each) over 16 distinct
abilities, every one resolving to a named assets `type == "ability"` row.

## Street Brawl (`game_mode 4`): reported vs unreported fields (verified 2026-11-28)

Prompted by a Brawl-heavy user who read the site as "broken". Answered entirely
from already-archived data, with **no live call and zero rate-limit budget**: the
local store held 225 Brawl matches (1,800 player rows, all `game_mode_version 1`,
2026-01-23 → 2026-11-13) and 467 Brawl match-history summary rows. One body
(match 136494270) was decoded field by field through `tracker/rawstore` and
compared with a Normal match. The trimmed copy is the committed fixture
`tests/fixtures/match_metadata_brawl_136494270.json`.

Shape: the payload has the **same keys as Normal** at match level, player level
and per `stats[]` snapshot. There are **8 players** per match, not 12.
`assigned_lane` takes the values {0, 1, 4, 6}. The `stats[]` cadence is the
standard 180 s one, and a match is short (~15 min, ~5 snapshots).

**Reported (real values, safe to store and average):** `kills` / `deaths` /
`assists`, `net_worth`, `last_hits`; the `stats[]` finals `player_damage`,
`boss_damage` (obj damage), `player_healing`, `player_damage_taken`; `items[]`
shop purchases (225/225 matches; only 2/1800 players have an empty array) **and**
ability level-up entries (1797/1800 players); `death_details[]`;
`damage_matrix`. Zeros in these fields occur at Normal-like rates, so a 0 there
is a genuine 0.

**Not reported — present, non-null, and always `0`:**

- **`denies`.** It is 0 on 1800/1800 Brawl players, on the flat player field
  **and** on every `stats[]` snapshot, and on 467/467 Brawl **match-history**
  rows. For comparison, Normal has 18,297/22,068 nonzero. A presence or null
  check cannot catch this. The value is a placeholder, not a measurement.
- The `stats[]` **gold breakdown** (`gold_*`, already recorded under "`stats[]`
  gold breakdown fields"), plus `neutral_damage` / `neutral_kills`, are all 0.
  `power_up_buffs[]` is empty. None of these are ingested.
- **`average_badge_team0/1`.** 0 on every stored Brawl match, before and after
  the Jul 30 2026 ranked launch (1,208/1,208 player rows, checked 2026-12-23 in
  the local store, no live call). A Brawl match can't be placed in a rank bracket.

**Consequence (ingestion-spec "Parsing notes"):** a stat the match's mode does
not report is stored **NULL**, never the API's 0. That covers
`match_players.denies`, `laning_stats.denies` and
`account_match_summaries.denies` under `game_mode 4`. The mode → unreported-stat
table lives in `crates/tracker/src/modes.rs`. Already-stored rows are corrected by
`reprocess-archive` with no API calls.
