# Stage 3: item pages, hero pages, ability paths

> **Historical.** These prompts were written before the backend moved to Rust, and
> their slices are built. The `.py` files they name no longer exist. Kept as a record.

Five slices, one prompt each. Run 3.1 to 3.4 in order. 3.5 does not depend on them, but it edits the same hero page file as 3.4, so don't run the two at once.

The "What I found" notes were checked on 24 December 2026 against the working tree, the docs and the local database.

Before starting:

- Look into the matchup baselines. Every "overall" row equals its same-lane row, so the In-lane toggle changes nothing on the baseline side. No slice below fixes this, and 3.1 must not build on those totals.
- Let the failed item baseline calls finish retrying. Until then the buyer ranking in 3.2 and the popular-items block in 3.4 have gaps.

---

## 3.1 Item reference data

Read docs/slice-rules.md first and follow it. Slice 3.1: reference data for item pages.

**Problem.** I am building a page per item that shows what the item does, which heroes buy it most, and when. The items table holds only name, tier, slot type and image, and there is no per-hero match total to turn purchase counts into a buy rate.

**What I found, to be checked.**

- The newest archived /v1/assets/items response in raw_api_responses (23 December 2026) already has the descriptive fields, so no request is needed. It holds 851 entries: 319 are shop items, of which 242 are live and 77 disabled. docs/api-findings.md still says 726 and 251.
- `description` is an object with `desc`, `desc2`, `active` and `passive`, any of which may be absent. 86 of the 242 live items have no description text there or in `tooltip_sections`. The text contains HTML spans, and 41 live items have inline SVG or images in it.
- `properties` holds stat values with labels and units. `component_items` lists components by class_name, not id. `upgrades` holds stat bonuses, not links to other items. `cost` and `is_active_item` are present and not stored.
- The loader is `load_items` in tracker/reference.py. tracker/refresh_assets.py only fetches and calls it.
- baseline_hero_item_stats has rows only for calls that succeeded. On 24 December the all-time span had only bracket 110-116, and the current era was missing 20-29 and 70-109.
- baseline_hero_matchups cannot supply hero match totals. Its pair counts fit about two opponents per game, not six, and the API leaves out small pairs.
- api-findings says /v1/analytics/hero-stats with `bucket=avg_badge` returns per-hero, per-badge match totals in one call. That would be one request per era span: 13 for a full refresh and one a night for the open era.

This slice is a spike and a data change, with no UI.

**In scope:**

- Record the descriptive fields in docs/api-findings.md from the archived response, correct the old counts, and add a trimmed fixture. Include an item with no description, one with markup, one with components, and a disabled one.
- Add the fields the item page needs to items through an additive migration and `load_items`, with tests. Include cost, whether the item is active, whether it is disabled, and its components. Resolve components to item ids; an unknown component is kept out and logged, not guessed.
- Decide how description markup is made safe, and do it in one place. The frontend must never render raw HTML from the API.
- Decide and document the denominator for the share of a hero's games in which an item was bought, at the same era and bracket grain as baseline_hero_item_stats. My preference is hero-stats with `bucket=avg_badge`, summed into the decade brackets. First show that those sums agree with the bracketed totals, because api-findings records that single-badge filters lose about 15% of matches.
- A buy rate must use the same brackets on both sides. If a bracket has no item rows because its call failed, leave it out of the denominator too, and report which brackets were used.

Before any live request, tell me how many the spike makes and what the choice adds to each refresh at 1 request per 5 seconds. Wait for my approval.

**Out of scope:**

- Any API endpoint or frontend work for item pages.
- Hero ability descriptions.
- Scraping or hand-writing item text. An item without a description has its stats and nothing else.
- Fixing the matchup baselines.

**Done when:** api-findings has the new entries; the loader tests cover the new columns, including items where a field is absent; the denominator is written into docs/data-model.md; and tests cover a bracket that has hero totals but no item rows.

---

## 3.2 The item page

Read docs/slice-rules.md first and follow it. Slice 3.2: the item page.

**Problem.** Interviewees found items confusing and asked for a full page per item: what it does, which heroes most often buy it, and when. It is also the feature I most want as a fun reason to explore the site. It should include the player's own use of the item, which reference sites cannot show.

Depends on slice 3.1. Read what it added before proposing.

**What I found, to be checked.**

- Population baselines follow more than patch and rank range. The Dates and Compare against controls also move them, through `Scope.baseline_era_ids` and `Scope.baseline_badges`.
- `get_scope` answers 404 for the whole request when the account is private. With no account_id it falls back to the default user's own account, so "no account" is not a state the API sees today.
- Stored item baselines are Normal-only.
- The old /items route redirects to /heroes and must keep doing so.

**In scope:**

- An item detail API, and a page at an item route that works under both the normal and the /player base path and carries the scope.
- Sections:
  - **What it does:** the reference fields from 3.1. An item with no description shows its stats, with no apology text.
  - **Who buys it:** heroes ranked by buy rate with sample sizes, at the baseline eras and ranks of the scope.
  - **When:** typical purchase time per hero.
  - **Your use:** for each hero the player plays, their buy rate with an interval, their timing against the norm, and the existing item verdict from service.items with its current labels.
- What it does, who buys it and when must work for a visitor with no account, and must not disappear because some account is private. Propose how to split the endpoint, and what happens to the date window and comparison settings that need an account to resolve. Private accounts stay hidden exactly as they are now.
- Print which eras and rank brackets the population numbers cover, including when a bracket is missing.
- Item names and icons in the hero Items table and in Match detail link to the page.
- Honest empty states: an item with too few games anywhere, a Street Brawl scope, and a visitor with no account (the personal section is absent, not empty).

**Out of scope:**

- Which enemy heroes the item is bought against, and any written notes (slice 3.3).
- An item index or search page.
- Build paths or recommendations. Naming an item's components is fine.

**Done when:** acceptance scenarios cover a popular item, an item with no description, a disabled legacy item, a hero below the sample floor in the ranking (handled by a stated rule), a missing rank bracket, the personal section for a player who has never bought the item, a visitor with no account, and a private account.

---

## 3.3 Bought against, and your notes

Read docs/slice-rules.md first and follow it. Slice 3.3: who an item is bought against, and my notes on why.

**Problem.** I want the item page to show who an item is bought against and why. Match data cannot prove an item counters a hero: players buy counter items when they are already losing to that hero, so win rate with the item is misleading. What the data can show is behaviour: how much more often the item is bought when a given enemy hero is in the match. The why will be short notes I write myself.

**What I found, to be checked.**

- match_item_purchases and match_players cover the players of every fully ingested match, so the population is the matches in this database, not all of Deadlock. That has to be printed with the number. On 24 December it was 493 Normal matches, all from one tracked account's history.
- There are about 43 possible enemy heroes per item. Testing each at 95% would list roughly one per item by chance alone.
- Six buyers in a match face the same enemy team, so their rows are not independent. An interval that treats them as independent is too narrow.
- Match metadata has had no team rank since 30 July 2026. A narrowed rank range drops every newer match.
- The newest confirmed era began on 11 June 2026, and 29 candidates are pending. A note only goes stale when I confirm a newer era.

**In scope:**

- A statistic in stats/, with tests: for an item and an enemy hero, the difference in buy rate between matches with and without that enemy hero, controlled for the buyer's own hero, with an interval and a sample floor. Propose the exact method and its limits. It must handle the many comparisons per item and the shared matches. Use hypothesis for property tests.
- In the proposal, say whether the scoped player's own rows are excluded, as they are from the live baselines, and how many pairs in my database would clear the floor. If almost none would, stop and tell me.
- The item page lists the enemy heroes the item is bought against more often, only where the corrected result excludes no difference, each with its sample size. Heading and copy say bought more often against, never counters. When nothing qualifies, say so and why.
- The population follows the scope's baseline eras and ranks like the other live baselines. When a rank range leaves too few matches, say that recent matches carry no rank.
- Editorial notes: a seed file under db/seeds/ keyed by item, optionally by enemy hero, holding the note text, a date, and the patch era it was written for. Identify the era by its start date, not its database id. The page shows notes in a section visibly marked as my opinion, separate from the statistics, with a stale marker when the note's era is not the newest confirmed one. An item with no note shows no section.
- Cache the population query the way live baselines are cached (api/cache.py).

**Out of scope:**

- Win rate with the item against a hero.
- Writing any real notes. The seed file ships with its format documented and no entries; tests use obviously fake text.
- An editor UI for notes.
- Confirming or changing eras.

**Done when:** acceptance scenarios cover a clear bought-against relationship in a fixture, a fixture with no real relationships (nothing is listed), a pair below the floor (not shown), a note for the current era, a stale note, and an item with no notes.

---

## 3.4 Hero page additions

Read docs/slice-rules.md first and follow it. Slice 3.4: hero page additions.

**Problem.** From one detailed interview: when you pick one of your heroes, its header should stay visible so it is clear whose data you are reading; the page should show popular items you are not buying; and clicking an enemy hero in Matchups should show the games you played against them.

**What I found, to be checked.**

- frontend/src/screens/heroes/HeroDetail.tsx renders its sections from a HERO_SECTIONS list (record, matchups, items, skill order, laning, performance) with a SectionNav.
- At 1100px and below, SectionNav is already pinned to the top of the screen. A pinned hero header has to stack with it, and jump links have to clear both.
- MatchupTable is also used by the all-heroes grid, so any new row behaviour must be opt-in.
- service.items only returns items the player has bought. Slice 3.1 added the buy-rate denominator and 3.2 the item page.

**In scope:**

- The selected hero's name, icon and record stay visible while scrolling the hero page, on wide and narrow screens.
- A popular-items-you-rarely-buy block: items with a high buy rate on this hero in the scope's baseline population that the player buys clearly less often, judged with an interval on the player's own buy rate and a minimum number of games on the hero. Each links to its item page. Define high and clearly less in stats/ and document them. Leave out disabled items. The copy describes a difference and never says the player should buy the item.
- From a matchup row on the hero page, a list of the player's games against that enemy hero on this hero, linking to Match detail. It uses the same scope as the row, including In-lane, so its length equals the row's game count.

**Out of scope:**

- Counter-item suggestions inside matchup rows.
- Changes to the skill order section (slice 3.5) or the all-heroes grid.
- Redesigning the hero page beyond the pinned header.

**Done when:** acceptance scenarios cover a player below the games minimum (the block explains what is needed), a player who buys every popular item (the block says so), a hero with no buy-rate baseline at this scope (the block says so), the games-against list for a matchup with few games, the same list with In-lane on, and the all-heroes grid unchanged.

---

## 3.5 Ability paths

Read docs/slice-rules.md first and follow it. Slice 3.5: full ability paths with a population comparison.

**Problem.** Ability builds were the main topic of two interviews. The current view shows only the opening four points and the first maxed ability. Players want the whole upgrade path, when in the match each point is taken, and what other players of the hero do. They asked about high-rank players in particular, which this data cannot answer.

**What I found, to be checked.**

- ability_events stores one row per ability point with game_time_s for all players of a match (docs/data-model.md, Ability events). On 24 December only 287 of 644 matches had rows. The other 357 still have their archived body, so `reprocess-archive` should fill them in with no API calls.
- No match currently has both ability rows and a team rank. After the backfill 186 Normal matches would, with one at badge 70 or above. Matches since 30 July 2026 carry no team rank, so this does not improve as more players sign up.
- Before the backfill the median hero has 72 Normal player-games with ability rows, and the lowest has 27.
- stats/ability_order.py aggregates whatever games it is given. `personal_ability_points` in api/queries.py is what limits it to the scoped player, and it does not return game_time_s.
- "No baseline" for skill order is stated in docs/data-model.md, docs/presentation-spec.md (the Skill order section and the API list), the docstrings in stats/ability_order.py, api/service.py and api/app.py, and the InfoTip in HeroDetail.tsx.

**In scope:**

- Before building, ask me to run the backfill, giving me the exact command and what it rewrites. Then report the population per hero.
- Extend the pure aggregation in stats/ability_order.py to the full path for the scoped player: the order abilities are maxed, and the typical timing of key points.
- The same aggregation for a comparison population on the same hero: all other players in ingested matches, chosen by the same baseline eras, ranks and mode as the other live baselines, with the scoped player excluded. Below a population floor, nothing is shown. Propose the floor; BASELINE_FLOOR is the starting point.
- The Heroes skill section shows the player's path beside the population's most common paths, each with game counts. It states the population in words: how many games, from how many players, and at which ranks, saying plainly when ranks are unknown. It never calls the population high-rank or typical of all Deadlock.
- When a narrowed rank range or a comparison bracket leaves the population below the floor, give the reason, including that recent matches carry no rank.
- Full paths will rarely match exactly. Propose what counts as the same path, for example the order abilities are maxed, and show how many games the most common one covers.
- Amend every "no baseline" statement listed above: a descriptive comparison is now allowed, and a verdict still is not.
- Cache the population query the way live baselines are cached (api/cache.py).

**Out of scope:**

- Any strength or weakness verdict on skill order.
- Win rate by ability path. The existing wins and losses split stays as it is.
- Ability descriptions or build recommendations.
- New ingestion, including fetching ranks for other players. If something needed is missing from ability_events, report it.

**Done when:** acceptance scenarios cover a hero with a clear most-common path, a hero with no common path, same-second banked points (ties handled as the data model describes), a population below the floor (comparison hidden, with the reason), a rank range that removes every ranked match, and a player with too few games for their own path.

---

## What to watch at the proposal step

| Slice | Watch for |
|---|---|
| 3.1 | Whether hero-stats totals agree with the bracketed totals. If they don't, the fallback is one request per bracket: about 156 for a full refresh instead of 13. |
| 3.2 | How the endpoint is split. The public sections must not leak anything about a private account. |
| 3.3 | How many pairs clear the floor. With one tracked account it may be too few to be worth building yet. |
| 3.4 | The definitions of high and clearly less, and copy that drifts into advice. |
| 3.5 | What counts as the same path. Too strict and every path is unique; too loose and it says nothing. |

Slice 3.3 gets stronger as more players sign up. In 3.5 the overall comparison does too, but the rank part does not.
