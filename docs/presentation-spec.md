# Deadlock Stat Tracker: Analysis & Presentation Layer

Third and final design doc, building on the data model and the ingestion worker spec. This one describes what users actually see: the screens, the queries behind them, the API contracts between backend and frontend, and the rules for presenting statistics honestly.

## Architecture shape

Three layers, with a strict one-way flow:

```
[ingestion worker] --writes--> [SQLite] <--reads-- [backend API] <--JSON-- [frontend]
```

- The **worker** (already specced) is the only thing that writes match data.
- The **backend API** is a thin web server exposing read-only JSON endpoints. It owns all SQL and all statistics math (Wilson intervals, shrinkage). It is the `api` crate (axum), which shares the `stats` and `tracker` crates with the worker.
- The **frontend** is a single-page app (React + Vite is the default suggestion, and matches your existing fantasy analyzer experience) that renders tables and charts. It contains zero statistics logic; it displays what the API computed.

Deployment path, restated from our discussion: everything runs on `localhost` first, then the identical stack moves to a small VPS when friends join. The only change at that point is adding simple authentication and pointing a domain at it.

### CLI stepping stone

Before any frontend exists, ship a `stats` command that prints the matchup table to the terminal using the same backend functions. This gets the statistics layer testable in week one and guarantees the logic never lives in UI code.

## The scope selector (global UI state)

Every analytical screen shares one control cluster, and every API call carries its values:

| Control | Options | Default |
|---|---|---|
| Account | any tracked account | your `is_self` account |
| Era | current era / pick several / all time | all time (see below) |
| Dates | any time / last 30 days / last 90 days / since I came back | any time |
| Rank range | full slider from lowest to highest badge | all ranks at first; tighten once you have volume |
| Compare against | same rank range / one bracket above my rank | same rank range |
| Min. games | the fewest games an improvement-digest entry may rest on; tables show thinner rows too, marked as such | 3 |

**Min. games** shows, as a control and in the printed scope, only on the screens with the digest: Overview and Improvement. **On a phone** (720px and narrower) the controls fold behind a "Change scope" button; the printed scope and the coverage line stay visible.

Three rules:

1. Scope is encoded in the URL query string, so any view can be bookmarked or sent to a friend and renders identically.
2. The active scope is always visibly labeled on screen ("All eras, all ranks, 134 games"), because a stat without its scope printed next to it is how misreadings happen. On `/heroes` with no hero picked it names the most played hero, which is whose report is shown.
3. A request carries only the settings its endpoint uses. After a change of scope the previous numbers stay up, dimmed, until the new ones arrive, unless they are about another account, game mode or hero. Then the affected sections say "Loading…" and the page around them stays.

**Rank names follow the games.** The ladder's names changed on Jul 30 2026, so badge 50-59 is Ritualist before then and Mystic after (data-model.md, "Naming a badge range"). The rank selector, the printed scope and the item page name a bracket in the ladder of the eras they cover. When those eras fall on both sides of the change, both names print: "Mystic (Ritualist before Jul 30, 2026)". A name that didn't change prints once. The comparison group is the exception: it is a step up from the account's rank today, so it keeps today's name, and the line under the scope gives the old one.

The era default is all time because an unanalyzed match has no era yet: with an era selected, a freshly imported account would open on empty screens (see "Provisional summaries"). The Dates control is the quick way to narrow to recent play.

### Date window

The **Dates** control narrows every analytical screen to a recent stretch of play, so habits and patches from before a break don't mix into today's numbers. It is the `date_window` scope param, with three presets: `last-30-days`, `last-90-days` and `since-return` ("Since I came back"). Omitted means any time.

- **Resolved on the server, printed on screen.** The URL stores the preset, never the dates, so a bookmark means "the last 30 days when opened". `GET /api/scope-window` returns the dates in use and the scope label prints them. Every window starts at 00:00 UTC and runs to now, so every tab agrees through the day; the printed dates are UTC days.
- **Since I came back** starts on the UTC day of the first match after the account's most recent break. A break is `RETURN_GAP_S` = 30 days or more between consecutive matches (data-model.md, "Session / tilt analysis"). Every known match counts as activity, in any mode and including unanalyzed summaries, whatever the other filters say, so the date is the same on every tab. A player who is away right now sees their last run; it moves only when they play again.
- **No break found.** The current run then starts at the first match, so nothing is filtered, the numbers equal those with no window, and the label says no break was found. An untracked account (reachable at `/player/:id`) is only known from games shared with tracked players, so a break can't be told from missing data: nothing is filtered and the label says its match history isn't tracked.
- **With an era selection, both apply.** Personal matches must fall in a selected era and in the window.
- **Baselines use whole eras.** Every population baseline, stored or live, covers each era the window overlaps (and that is selected, when eras are selected), in full. Your games are compared with the field on the same patches, though over wider dates than yours, so the scope names those eras and their dates. The stored baselines exist only per era; the live ones follow the same rule so there is one rule to print, and because a 30-day population is often too small for a verdict. With no era selected, a window that starts before the first era uses the all-time baseline.
- **Self-baselines stay in the window.** Tilt, Recurring players and hero records compare against your own record over the same windowed matches.
- **On the command line,** every `statlock stats` command takes the same presets as `--date-window`, and its header prints the resolved dates and the era ids the baselines cover.
- **Not windowed:** the rank chart, the last 10 matches, the hero picker and match detail, which ignore the era selection too.

### Comparison group

The **Compare against** control chooses who the population baselines describe. It is the `compare_to` scope param, with one value, `bracket-above` ("One bracket above my rank"). Omitted means **Same rank range**: the baseline covers the ranks in the rank range, as it always has.

- **It moves only the baseline side.** Your games, wins, win rates, means, intervals, kills, purchase times and trend points stay exactly as the rest of the scope selects them. `adjusted_rate`, `delta` and `verdict` compare the two sides, so they do move.
- **Which bracket.** Brackets are the decade brackets the baselines are stored in (one rank tier each). The bracket above is the tier after the account's `current_rank` (the rank timeline contract below), resolved on the server at request time. The rank range then filters only your own matches; the baseline ignores it.
- **Where it applies.** Every population baseline: Matchups, Items, Performance (Overall, Laning and Over time), the Deaths timeline and the Improvement digest, including Overview's Focus areas. Eras, dates and In-lane narrow it exactly as they narrow the default baseline. Self-baselines (Tilt, Recurring players, hero records, Over time's win rate) are unaffected.
- **"What wins your games" keeps its default split.** That card divides your own games by the field's lane averages, so moving the field would change personal numbers. It always uses the field at the selected rank range, and says so.
- **When there is no bracket above, there is no comparison.** The personal side renders as usual, every baseline field is empty, and the scope bar gives the reason. It never falls back to the default baseline, which would put the wrong group behind the printed label. The reasons:
  - **`top_bracket`**: the account's rank is already in the top tier (badge 110 and above).
  - **`no_rank`**: the account has no rank point, or its latest one is from an earlier rank *system*, where the same badge names a different rank. A rank from an earlier season of the current system still counts.
  - **`street_brawl`**: ranks come from Ranked Normal games, and Brawl matches carry no team rank (api-findings).
- **Local games can be old.** Matchup and item baselines come from deadlock-api's analytics. The live ones (Performance, Laning, Over time, Deaths) come from matches recorded here, and match metadata has carried no team rank since the Jul 30 2026 ranked launch, so that group is made of older matches. The scope bar prints how many games it holds and the date of the newest, plus the bracket's old name when the newest predates the current rank system.
- **On the command line,** every `statlock stats` command takes `--compare-to bracket-above`, and its header prints the bracket or the reason there is none.

## Navigation: six tabs and a management gear

The app shows six nav tabs — **Overview, Heroes, Items, Performance, Insights, Improvement** — so a first-time visitor can navigate cold. Management (the Accounts importer and the Era manager) lives behind a gear icon in the header, shown only to viewers who can manage (see "Management" below). Match detail stays a drill-in route reached from the recent-matches list.

Sub-views are addressed by URL **path** (`/performance/laning`, `/insights/deaths`, `/heroes/all`), never by query param: the scope bar rewrites the query string from scope values alone, so a `?tab=` parameter would be silently erased by the first scope change. Nav and sub-view links always carry the current query string, so the active scope follows every navigation (scope rule 1).

**Legacy routes.** Every route from the earlier ten-tab layout redirects into the new structure with the query string preserved, so old bookmarks and shared links keep rendering the same data:

| Old route | Redirects to |
|---|---|
| `/matchups` | `/heroes/all` — the aggregate matchup grid; `hero_id` still acts as the "my hero" filter |
| `/laning` | `/performance/laning` |
| `/trends` | `/performance/trends` |
| `/deaths` | `/insights/deaths` |
| `/tilt` | `/insights/sessions` |
| `/recurring-players` | `/insights/players` |

`/performance` and `/improvement` kept their paths. `/items` redirected to `/heroes` until the Items tab took the path back. It cannot do both: `hero_id` is a scope param that nav links carry, so a redirect on it would bounce the tab itself.

**Item page** (slice 3.2). `/items/:itemId` is a drill-in route under the Items tab. It is reached from the item list at `/items`, and from item names and icons in the hero Items table and in Match detail, and works under `/player/:accountId` too.

**Glossary** (slice 2.4). A header button, shown to everyone, opens a short panel that defines verdict, interval, baseline and scope once. It is a panel rather than a page, so reading it never loses the screen or the scope.

## Whose stats you see

A read without `account_id` is about the viewer's own account.

- **Signed in:** the account you log in to Steam with.
- **Signed out:** none. Every account-scoped endpoint returns the empty state it has for an empty database, and the screens about an account (all but Items, item pages and match detail) show one landing page with the demo link and a Steam login. It never falls back to the operator's stats. A link that carries `account_id` works for anyone, unless that profile is private.
- **Login off, and on the command line:** the local user's own account.

## Public profiles & sharing

Reads are open by default (the honesty contract below applies to every viewer, not just the owner), and a verified owner may make their own profile private (see **Private profiles** below). Any account the app holds data for, and that isn't private, is shareable at **`/player/:accountId`** — the same six tabs, scoped to that account and rendered read-only. On this route:

- The account is **pinned by the URL path**, not the scope query param: the scope bar's Account switcher is hidden and the pinned id can't be edited away. Every other scope filter (era, rank range, hero, mode, min games) stays usable, and in-app links are prefixed with `/player/:accountId` so navigation stays on the profile.
- **All management and write UI is hidden** regardless of login state — the gear menu, the era-candidate banner, inline rename, the account importer, and the login/logout controls. (The API still enforces every write; hiding the UI is presentation.)
- The route makes **no write**. Overview is requested with `nudge=false`, so it files no discovery request. The onboarding progress card and the deep-analysis unlock line are skipped, since both poll the progress endpoint, which nudges the worker. The data coverage line reads the side-effect-free coverage endpoint, so it still renders here.
- A small **profile header** shows the account's public display name (Steam persona or bare id — never anyone's private label) and current rank badge, standing in for the hidden account switcher.
- An account we hold **no data** for (or a malformed id) gets a friendly "this account isn't tracked here" page naming what tracking would show, not empty screens.

**Demo profile.** When `DEMO_ACCOUNT_ID` is configured, the logged-out landing (see "Whose stats you see") shows a prominent "View a live demo profile" button linking to that account's `/player/:id` — the primary path for a cold visitor who won't sign in. It is surfaced to the frontend on `/api/auth/me` (`demo_account_id`) and self-hides when unset. The same landing points the visitor at Steam login.

**Link previews.** The API injects Open Graph / Twitter card tags into the SPA shell per request (`crates/api/src/meta.rs`), so a pasted link unfurls with a real title. A `/player/:id` link is personalized with the resolved public name and rank via cheap indexed lookups; every other path — and any lookup that misses or errors — falls back to generic site tags. `og:url` comes from `DEADLOCK_BASE_URL` and is omitted when unset.

**Private profiles.** Profiles are public by default. The **verified owner** of an account can switch theirs to private from the gear menu ("Private profile"). The verified owner is the signed-in user whose Steam login *is* that account (`users.steam_account_id`). Having merely added an account to your own list (a `user_accounts` link) is not proof of ownership and does not qualify. The flag is stored as `users.profile_private` (schema v24) and set by `PUT /api/accounts/{id}/privacy`, which returns 403 for anyone but the verified owner.

While an account is private, everyone except its signed-in verified owner gets one fixed result: HTTP 404 `{"detail": "This profile isn't available."}`. The same body comes back from every account-scoped read: every endpoint that takes the scope params (a request with no `account_id` is about the viewer's own account, so it never reaches someone else's), `/api/players/{id}/profile`, `/api/players/{id}/coverage`, `/api/accounts/{id}/progress`, and the owner-only `POST /api/accounts/{id}/refresh`. None of these writes anything for a hidden account. Its `/player/:id` link-preview tags fall back to the generic site tags, exactly as for an unknown account. In the browser, `/player/:id` shows "This profile isn't available." with no name, rank or counts and no hint of which case applies. The owner app shows the same sentence in place of a screen's data. If the configured `DEMO_ACCOUNT_ID` is private, `/api/auth/me` returns `demo_account_id: null` to everyone but its owner, so the demo button self-hides. The owner, signed in, still sees everything as before.

The check lives in one function, `api::privacy::is_hidden`. Every route in `crates/api/src/app/routes.rs` declares its `Access`, and the scoped and account kinds call it before the handler runs; `crates/api/src/meta.rs` calls it for link previews. A test walks the route table and asserts that every GET refuses a private account unless it is on a short list of exemptions.

**The item page is the one page a private account does not blank** (slice 3.2). What an item does and who buys it are not about any account, so `GET /api/items/{id}` uses a third kind, `Access::Population`: a hidden account is treated as no account at all, and the body is identical to the one an anonymous visitor gets. `/player/:id/items/:itemId` shows the usual "This profile isn't available." notice with those public sections under it. The personal half, `/api/items/{id}/use`, gives the usual 404.

With auth off (single-user mode) there is no owner to verify. The flag is ignored on every read and cannot be set: the PUT returns 403, and the control never renders.

A private account can still appear in other people's data. This is deliberate for now and a later decision: as a roster row, kill-feed entry and trade in `/api/matches/{id}` (and, with `?account_id=` set to it, that match's purchases and ability order); as a teammate or opponent on other accounts' Recurring players; inside the kill-trade counts of other accounts' matchups; in the account switcher (`/api/accounts`) of any user who added it, and in the name returned by the rename endpoints; inside population and global baselines (aggregate only); in `/api/sync-status` queue counts; and in the operator's `statlock stats` CLI. Ingestion continues and no data is deleted.

> Note: this section documents behavior added after the original five-tab spec; the `/player/:accountId` route, the `/api/players/{id}/profile` endpoint, server-side OG injection, and `DEMO_ACCOUNT_ID` were not in the earlier draft.

## Screens

### 1. Overview (home)

The landing page: "how am I doing, and where should I look next."

- **Rank over time** — a graph of the rank series (the rank timeline contract below), with the current badge and a view selector beside the title:
  - **Views:** All time, Since ranked launch (the default: every `seasonal` point), and one entry per selectable (`seasonal`) season, newest first, the current one suffixed "(current)". The view is the `rank_view` search param (`all`, `since-launch` or a season slug). It is omitted at the default, and any other value falls back to the default. It is NOT a scope parameter: it only slices this chart, and the scope bar doesn't carry it.
  - **Rank systems are never connected on the chart.** Each unbroken run of one `rank_system` is its own line; a legacy point and a seasonal point are never joined, because the two ladders aren't one scale. A labeled divider marks each season start in view.
  - **Every name is the point's own.** Tooltip (badge art, name + subtier, date, season label) and the Low/High labels read the resolved name on each point, never a lookup against `/api/ranks`. The x axis is one step per ranked match.
  - **A single season** shows its server-computed `peak` above the chart, or "No ranked games in {season} yet." when it has none.
  - **The current badge** (here and in the public profile header) appends the season label when `current_rank` is from a season that is no longer current.
- **Focus areas** — the 30-second hook: the improvement digest's `summary` (section 5), so up to three things to work on with up to two strengths beside them. Each is a compact card with its verdict, linking into Improvement. The strip renders the same entries in the same order as Improvement and selects nothing itself. It leaves out the provisional chip, like the hero cards. Hidden when both sides are empty and under Street Brawl (the digest is Normal-only).
- **Across all your heroes** — shown above Focus areas, only while no hero has `VERDICT_FLOOR` games in scope (section 5, "Across all your heroes").
- **Your heroes** — the most-played heroes as compact cards (games, win rate + interval, verdict color, per-row provisional flag) from `/api/hero-records`, sorted by games client-side (presentation ordering), each linking into that hero's detail on the Heroes tab. Shares a two-column row with the rank chart on wide screens.
- Last 10 matches: hero, result, KDA, souls, link to match detail. A row that is known but not yet analyzed carries its real state in plain words, from `last_matches[].analysis_state`: **Queued**, **Waiting on deadlock-api**, **Unavailable** or **Not queued**, each with a one-line explanation on hover. When any shown row is unavailable, one line under the table gives the likely cause (nobody in the match submitted it to deadlock-api) and what the player can do (run deadlock-api-ingest while playing, or use the web upload), matching the README's "Before you start".
- **Sync status is no longer a card here.** It is a small header indicator — a dot (amber while the queue is non-empty, an operational state, not a verdict) plus a compact count — whose tooltip carries the full old card text: fetched/queued/unavailable counts and the last discovery/maintenance times. The `unavailable` count still doubles as the "how many old reports still need unlocking" meter. The no-account empty state keeps the full sync detail inline, where it matters most.
- If an era candidate is pending confirmation, the banner lives here — **shown only to viewers who can manage**, since it links into the Era manager, which nobody else can reach.

### 2. Heroes

Merges the old Matchups and Items tabs into one hero-centric screen: a played-heroes list beside a per-hero detail. The list comes from `/api/hero-records` — one row per hero with games, win rate + Wilson interval, and a verdict against the account's **own overall in-scope rate** (the tilt/recurring self-baseline), plus a per-row provisional flag. Rows order most-played first.

**Selection.** The selected hero is the scope's `hero_id` — the same parameter the scope bar's "My hero" control writes, so the list and the control can never disagree. With no hero selected the detail opens on the **most-played hero** (resolved in memory from the hero-records rows; the URL only changes when the user picks), so a user with data never sees an empty picker. An **"All heroes"** entry (`/heroes/all`) renders the aggregate matchup grid instead of a detail; there the path is authoritative — changing "My hero" filters the grid exactly as the old Matchups screen did, without leaving the aggregate view.

The detail view has seven sections: Record, Matchups, Items, Popular items, Skill order, Laning and Performance. Those that had a standalone screen reuse its endpoint, narrowed to the hero: matchups and items via `hero_id`, laning and performance by keeping only that hero's row of the account-wide response.

**Pinned hero header** (slice 3.4). The hero's icon, name and wins/games stay at the top of the screen while the detail scrolls, so it is always clear whose data is on it. At 1100px and below it sits directly under the pinned section bar, and jump links clear both. It shows raw counts, not a win rate, because a rate would need its interval. The counts are the hero list's, so they include provisional games that the sections below may not cover.

**Thin samples say what is missing.** On the hero's record, and in its Laning and Performance sections, a row below `VERDICT_FLOOR` reads "Not enough games yet: 2 of 5". Its explanation names the hero and says a verdict becomes possible at that point, not certain. The number still missing is the server's `games_needed`. When it is `null` (the baseline is missing or thin, so more games can't help) the badge names no number and reads **No comparison** or **Too few baseline games**. Matchup and item rows read the same way, and their explanation says the games must be against that enemy or with that item. The API sends no `games_needed` for them, so theirs names only the floor.

#### Matchup table (the aggregate grid and the per-hero section)

One row per enemy hero:

| Column | Source |
|---|---|
| Enemy hero | `v_my_matchups` |
| Games / Wins | personal counts |
| Win rate + 95% CI | Wilson interval, rendered as a bar with whiskers, never a bare number |
| Global baseline | the field's rate in the same matchups, weighted by your own heroes and eras (data-model.md, "Matching the player's mix") |
| Adjusted delta | shrinkage estimate minus global |
| Verdict | badge, worded as in "Verdict labels" below |

Verdict logic: a row earns Strength or Weakness only when the Wilson interval excludes the global rate. A softer 70% band earns the muted **Possible** tiers. Everything else gets a neutral gray label, no matter how lopsided the raw percentage looks. A row whose global baseline is itself thin (`0 < global_matches < BASELINE_FLOOR`, data-model.md "Baseline sample floor") never earns a verdict either: the API marks it `verdict_reason: "thin_baseline"` and the badge reads **Too few baseline games** (neutral gray), with a tooltip naming the baseline's game count and suggesting a wider rank range. The baseline rate and its game count stay visible. Games on a hero that has no baseline against the enemy count on neither side: `games` and `wins` hold the compared games, `left_out_games` the rest, and a line under the table lists them. Kill counts cover every game. Sorting defaults to |delta| among significant rows.

**Verdict labels** (slice 2.4), shared by every screen that shows a verdict badge:

| API value | Badge |
|---|---|
| `clear_strength` / `clear_weakness` | Strength / Weakness |
| `leaning_strength` / `leaning_weakness` | Possible strength / Possible weakness |
| `not_enough_data`, `verdict_reason: "thin_baseline"` | Too few baseline games |
| `not_enough_data`, `verdict_reason: "few_players"` | Too few other players |
| `not_enough_data`, `verdict_reason: "always_bought"` (items) | Too few games without it |
| `not_enough_data`, `verdict_reason: "no_hero_baseline"` (items) | No comparison yet |
| `not_enough_data`, `verdict_reason: "no_comparison"` or no baseline games | No comparison |
| `not_enough_data`, fewer than `VERDICT_FLOOR` games | Not enough games yet: 2 of 5 |
| `not_enough_data`, otherwise | Too close to call |

The first matching row from the top wins, so a baseline problem is named before a thin personal sample, which more games would not fix.

**Direction marker** (slice 2.4). In the Matchup, Item and Performance tables an arrow beside the delta says whether your number is above (↑) or below (↓) the baseline. It is the sign of the server's `delta`, drawn as a shape in the text color, so color keeps meaning significance. It says where the number sits, not whether that is good: a lower-is-better metric says "lower is better" under its name.

#### Item table (per hero)

Same table pattern, one row per item for the selected hero:

- Personal games/wins with the item, interval, **expected** win rate, adjusted delta, verdict.
- The expected rate is what you would win with the item if it helped you exactly as much as it helps other players on this hero, given how often you win on the hero anyway (data-model.md, "What an item is compared with"). So being good at a hero is no strength of every item bought on it. The bar's tooltip gives the numbers behind it: your record on the hero, and the field's rates with and without the item.
- The interval belongs to that comparison, so it is narrower than a plain one over the same games.
- One extra column: **purchase timing delta**, your average purchase time minus the global average (`avg_purchase_s` columns). "You buy this 3:40 later than average" is independent of win rate and often the more actionable number.

Verdict labels and the direction marker work exactly as in the matchup table.

**What the baseline is made of.** One muted line under both tables, only when something is missing: that all-time was added up from the eras because its own numbers are incomplete, and which ranks are not fetched yet, in how many eras (`/api/baseline-coverage`).

**Games behind a matchup** (slice 3.4). On the hero page, an enemy hero's name opens the list of the player's games against that enemy on this hero, newest first, each linking to Match detail. It uses the row's own scope, In-lane included, so its length is the row's game count plus its `left_out_games`. The all-heroes grid has no such list, since one of its rows covers several of the player's heroes.

#### Popular items you buy less often (per hero, slice 3.4)

Items that are popular on the hero in the scope's baseline population and that the player buys clearly less often, by the rules of data-model.md, "Popular items bought less often". Most popular first, each with the player's buy rate and interval, the population rate, and the games behind both, linking to its item page. The text describes a difference: it never says to buy the item, and the bar never takes a verdict color. The section prints the eras and ranks its numbers cover, like the item page. When they span several eras it adds that part of a gap can come from playing in different eras from the population.

An empty list says why. A missing or thin baseline is named before a thin personal sample, which more games would not fix.

Items are inherently per-hero (`hero_id` is required by the endpoint); the most-played default means the section always has a concrete hero, so the old "pick a hero" prompt no longer exists.

#### Skill order (per hero)

Your own skill-up habits on the selected hero, from `/api/hero-skill-order?hero_id=`: the most common **opening sequence** (first four points) and the ability you **max first**, each with the game count it rests on, then the same two facts split by **wins vs losses**. The split appears only once **each** side clears the sample-size floor (`VERDICT_FLOOR`); below it, a note explains why. Underlying rows come from `ability_events` (see data-model.md); the aggregation is pure `stats::ability_order`.

**Ability paths** (slice 3.5) follow, by the rules of data-model.md, "Ability paths": the order you max abilities in, beside the most common orders of the hero's other players. Each path shows its games, the population's also their players, and the third ability that usually comes next. A table then gives the typical time each ability is unlocked and maxed, yours beside theirs, each with its games.

- **A descriptive comparison, never a verdict.** It says what you did and what others did. No strength or weakness, no verdict color, no win rate by path, no advice (an InfoTip says so).
- **The population is stated in words**: how many games, from how many players, over which eras and at which ranks, with the number of games that have no known rank. The text says these are matches analyzed on this site, not all of Deadlock, and never calls the players high-rank.
- **A hidden comparison says why.** Below the floor it names the players it has and needs. When the rank range dropped games because they have no rank, it says how many, and that recent matches carry none.
- With no ability data of your own (old or summary-only matches), the section says so and still shows the population.

#### Laning and Performance sections

The hero's row of `/api/laning` and `/api/performance`, rendered with the same metric-table component the Performance tab uses (see below), so a hero's early game and per-game numbers sit beside its matchups and items.

### Items (the item list)

The Items tab, at `/items`: every shop item as a link to its page, in three columns by shop category (Weapon, Vitality, Spirit) and by tier within each. A search box filters by name. The list is reference data: it is the same for every scope and every viewer, so it shows no statistics, needs no account, and stays up under the notice for a private or untracked profile.

Items no longer in the shop sit in a folded section below, because their pages still describe older matches. A search opens it. Items the API names only by an internal id (`upgrade_...`, api-findings) are left out, because that name would mean nothing to a reader. Their pages still open by URL.

### Item page (slice 3.2)

One page per item, at `/items/:itemId`, in up to five sections.

**What it does.** The reference fields from data-model.md, "Item details": tooltip text and stats, cost, tier, slot, whether it is active, and its components as links. An item with no text shows its stats and says nothing about the missing text. A disabled item says it is no longer in the shop. A tier-5 cost of 9999 is a placeholder (api-findings) and is not shown.

**Who buys it, and when.** One table of heroes: buy rate, the games behind it, and the average purchase time, at the scope's baseline eras and ranks (data-model.md, "Buy rate"). Heroes that can't be ranked are named under the table with the reason, never as 0%. Above it the section prints its own coverage: the share of games the numbers rest on, the eras and rank brackets they cover, and each missing bracket with its reason:

- **`fetch_failed`**: the call failed and will be retried.
- **`not_fetched`**: that era has not been fetched yet.
- **`not_reported`**: the call worked and returned no item rows. This is always so for games with no recorded rank (badges 0-9).

**Bought more often against** (slice 3.3). The enemy heroes this item is bought against more often, by the rules of data-model.md, "Bought against". Each row shows the difference in points, its corrected interval, and the matches, players and purchases on both sides. The section always prints its own population: how many Normal matches analyzed on this site, that this is not all of Deadlock, and which eras and ranks. The wording describes what players bought. It never says "counters", never implies the item works, and gives no verdict or verdict color. An empty list says why: too few matches, too few purchases of the item, or no difference large enough to rule out chance. When a rank range leaves matches out because they carry no rank, it says how many.

**Notes** (slice 3.3). The author's own notes on the item, optionally about one enemy hero, from data-model.md, "Item notes". They sit in their own section, marked as opinion and separate from the statistics, each with its date and patch era. A note for an era that is not the newest confirmed one carries a stale marker. They don't depend on the scope. With no note there is no section.

**Your use.** For each hero the player has analyzed games on: how often they bought the item, with an interval, next to the same hero's population rate; their purchase timing against the norm; and the item verdict from the hero Items table, unchanged. The buy-rate bar never takes a verdict color, because buying more or less often is not a strength or a weakness. A player who never bought the item gets one sentence instead of a table of zeros.

**Without a usable account** (none, or one hidden from the viewer) every section but *Your use* still works, and that one is absent. Eras, rank range and the fixed date windows apply as usual. "Since I came back" and "One bracket above my rank" need an account, so they are not applied, and the section says so. This differs from "Comparison group" above on purpose: an account that *has* no bracket above still gets no numbers and the reason, but a missing account must not blank a section that is not about an account.

**Street Brawl.** Stored item baselines are Normal-only, and "Bought more often against" follows the same rule, so only *What it does* and any notes render.

### 3. Performance

One tab with a three-way segment control sharing one scope bar: **Overall**, **Laning**, and **Over time**. The segments are paths (`/performance`, `/performance/laning`, `/performance/trends`) — see Navigation. Overall and Laning are Normal-only; Over time renders under Street Brawl too, each gate applying per segment.

#### Overall (continuous metrics)

Per-hero and overall continuous-metric performance — the "what am I actually doing in the game" companion to win rate. One block per scope row (overall first, then each hero A→Z), each a small table with one row per metric: **net worth per minute** (`net_worth` over `duration_s`), kills, deaths, assists, last hits, denies, player damage, obj damage, healing, and **damage taken** (net, post-mitigation total from the last `stats[]` entry; like deaths, lower is better). Net worth is per-minute; the rest are per-game averages.

Each row reuses the matchups vocabulary — sample size, an interval bar (here a mean with its 95% **t**-interval, drawn on the metric's own scale rather than as a percentage), a baseline column, a raw delta in metric units, and a verdict. The baseline is the **live population mean** for that metric at the same scope — every other player's ingested games, the owner excluded — since there is no stored continuous baseline (data-model.md, "Continuous-metric baselines"). It is weighted by your own mix of heroes and eras, so playing a hero more than the field does never counts as a strength or weakness. Games on a hero nobody else played are left out of both sides, and a line under the block says how many.

Two honesty notes specific to this view:

- **Verdict is good/bad, not above/below.** For a metric where lower is better (deaths), beating the field reads as a *strength*. The statistics layer stays value-neutral; the assembly layer flips the tier (data-model.md), so the frontend still just renders the verdict it's given.
- **No baseline, no comparison.** A metric nobody else has data for — a hero only you have played, or an all-NULL column — shows personal-only and reads **No comparison** rather than comparing against nothing.
- **Thin samples name a number.** Below `VERDICT_FLOOR` a metric's badge says how many games there are and how many are needed, exactly as in the Heroes detail. Laning shares this rule.
- **Thin baseline, no verdict.** A population of fewer than `BASELINE_FLOOR` player-games (but more than zero) is shown with its mean and game count, but the metric gets no verdict: `verdict_reason: "thin_baseline"`, a **Too few baseline games** badge, and a tooltip that names the count and suggests what can still be widened (scenario 30). The same goes for a baseline that is worth fewer than 10 equal players (`"few_players"`, **Too few other players**). Laning shares this rule.

#### Laning (early game)

Lane outcomes drive Deadlock games, so this view reports the early game directly: **net worth, last hits, and denies at the lane-end mark** (~10 minutes, `stats::laning::LANE_END_S`), per hero and overall, each against the live population at the same mark. It is the Overall view's early-game sibling and shares its layout exactly — one block per scope row (overall first, then heroes A→Z), one metric per row, with sample size, a 95% **t**-interval bar, a baseline column, a raw delta, and a verdict — reusing the same components and the same assembly path (`continuous_rows` in `crates/api/src/service/metrics.rs`), so the two can't drift.

Two differences from the Overall view:

- **Read at a fixed time, not per minute.** Every player's snapshot is taken at the same lane-end mark, so the values are raw cumulative numbers (net worth, last hits, denies), directly comparable without normalizing by duration. The values come from the per-player `stats[]` time series, materialized once into `laning_stats` (data-model.md, "Laning stats") — last hits is the snapshot's `creep_kills`, since the per-snapshot `last_hits` field is null (docs/api-findings.md).
- **No end of laning, no value.** A match shorter than the mark (`duration_s < LANE_END_S`), or without a lane-end snapshot, simply drops out (never a fabricated 0), exactly as it does for early deaths, so it can't distort your mean or the baseline.

#### Over time (trends)

Win rate and the same continuous metrics as a chronological series (`/api/trends`) — "am I getting better," the project's namesake question. Two view modes, toggled in the UI: a **rolling average** over the last N games (window size adjustable, default 20) or **calendar buckets** (week or month). The toggles are view state, not scope — they live in component state, deliberately not in the URL, which the scope bar owns.

Each metric renders as a sparkline against a gold reference line. For `win_rate` it is flat, at the account's overall in-scope win rate. For a continuous metric each point has its own `baseline`, the live population mean weighted by the heroes and eras of that window's games, so the line moves when the player's heroes do (absent when there is no baseline). The honesty floor carries into time: a window or bucket under `VERDICT_FLOOR` games reads *not enough data* — a greyed hollow dot that breaks the trend line — so a lucky 3-game week never looks like a real swing. The headline number of each card is the latest point with a value; its color and badge are that point's `verdict` from the API (win rate against your own record, a metric against the population, withheld on a thin baseline exactly as in Overall). The page never colors a number for merely sitting above or below the line. The window field keeps what is being typed as a draft and commits on blur or Enter, clamped to 2–200. The response carries the `provisional` flag (see below).

### 4. Insights

The coaching analyses that aren't hero- or metric-shaped — **Deaths**, the session analysis (titled **"Do you tilt?"**), and **Recurring players** — as distinct cards on one screen, each deep-linkable (`/insights/deaths`, `/insights/sessions`, `/insights/players`; landing on a section scrolls it into view). Under Street Brawl, Deaths and Recurring players show a compact Normal-only note inside their card while "Do you tilt?" keeps rendering — the gate is per-section, so muting two analyses never silences the third.

#### Deaths (coaching)

Aggregates the per-kill `kill_events` table (and the `damage_taken_sources` table) across the scoped match set into coaching views — the cross-game companion to the per-match kill trades the match-detail view already shows. All attribute via `match_players` on `(match_id, player_slot)`, so an anonymized opponent (`account_id = 0`) still counts under the hero it piloted. The two rankings render side by side (they're both raw, no-verdict counts); the timing chart keeps the full width beneath them.

- **Who kills you.** A ranking of enemy heroes by how often they were the one that killed you, with the games you faced each for context. These are **raw counts with no verdict** — there is no stored per-matchup death baseline, so, exactly like the match-detail trades, the screen never fabricates one. Deaths off fewer than `VERDICT_FLOOR` games faced are muted (a count off one game means little). Tower/creep deaths (NULL killer) belong to no hero and are excluded from this ranking.
- **Who damages you.** Beside the kill ranking, the enemy heroes that deal you the most damage, as **average gross damage per game** you faced them (from `damage_matrix`, materialized into `damage_taken_sources`; data-model.md, "Damage taken"). Also **raw, no verdict and no baseline** — this is pre-mitigation damage that doesn't reconcile with the net damage-taken total, so it's an honest *relative* ranking only. Environment/non-roster damage (NULL source) and your own damage are excluded, the same way the kill ranking drops tower/creep deaths.
- **When you die.** Your deaths bucketed into game-minute bins (`stats::deaths`, the long tail folded into a trailing `30m+` bin), shown as a small bar chart of **deaths per game** in each minute against the **live population baseline** for that minute (everyone else at this scope, computed straight from `kill_events` — see data-model.md, "Continuous-metric baselines"). Fewer deaths is better, so the assembly layer flips the verdict tier (like the `deaths` metric on Performance): a minute clearly below the field reads as a *strength*, clearly above as a *weakness*. A minute with no population to compare against stays neutral (*not enough data*). When the field's games at this scope are fewer than `BASELINE_FLOOR`, every minute carries `verdict_reason: "thin_baseline"`, the bars stay neutral, and one line under the chart says the baseline is only N games and suggests what can still be widened (scenario 30). The field is weighted by the player's own heroes; games on a hero nobody else played are left out, and a line says so. A minute in which you never died can earn a verdict from the number of clean games alone (data-model.md, "The one exception"). Untimed deaths can't be placed on the timeline and are dropped from it (they still count in the by-hero ranking).

#### Do you tilt? (sessions)

A time-aware view of *when* you play well, not *against whom*. Two tables side by side for the scoped account, each built from play sessions inferred from match-time gaps (see data-model.md, "Session / tilt analysis"). Sessions are built from all of the account's matches and only then filtered, so a game's position and streak don't change with the scope:

- **By game number in session** — one row per session position (`1`, `2`, …, `6+`).
- **By loss streak** — one row per count of consecutive losses immediately before the game, within the session (`0 losses`, `1 loss`, `2 losses`, `3+ losses`).

Both tables reuse the matchups columns verbatim — sample size, Wilson interval bar, a "Your overall" baseline column, adjusted delta, verdict — but the baseline each bucket is judged against is **your own overall win rate in scope**, not a global population rate (the screen says so). Thin buckets read **Not enough games yet** under the usual floor. A blurb states the session-gap constant and the session/overall game counts so the numbers are never shown without their scope. Rows render in their natural order (the progression is the signal), so unlike the other tables this one isn't re-sortable.

#### Recurring players

The other real players who keep sharing your matches (data-model.md, "Recurring players"). Two tables side by side for the scoped account:

- **Teammates** — your win rate *with* each player who recurs on your team.
- **Opponents** — your win rate *against* each player who recurs on the enemy team.

Both reuse the matchups columns minus the hero icon — sample size, Wilson interval bar, a "Your overall" baseline column, adjusted delta, verdict — and, like the session analysis, the baseline each player is judged against is **your own win rate over the same matches** (overall, or on the selected hero when the "my hero" filter is set), not a global rate. A player is listed only once you've shared at least `MIN_CO_OCCURRENCE = 3` games; thinner co-occurrences are left off, and listed players under the 5-game verdict floor read **Not enough games yet**. Other players are shown minimally — a tracked account's name, otherwise just `Account <id>` (names are a later source). Rows render most-shared first and aren't re-sortable. A blurb prints the baseline and the co-occurrence threshold so the numbers are never shown without their scope.

### 5. Directions for improvement

The screen the whole project exists for. Not a table of everything, but a short ranked digest across matchups, items and per-hero habits. Matchups and items each fill the same three lists:

- **Confirmed weaknesses**: negative deltas that hold up among everything the digest compared, largest first.
- **Confirmed strengths**: the same for positive deltas (knowing what to lean on is coaching too).
- **Watch list**: gaps that lean one way but don't reach that bar.

A 95% interval that excludes the baseline is enough for the Matchup and Item tables, but not here. The digest picks what stands out from hundreds of rows, and some always do by luck, so it corrects for the number of comparisons (data-model.md, "Many verdicts at once"). A row can therefore be a Weakness in its table and only a possible one here. A line above the lists says how many comparisons were made and about how many chance alone would put on the watch lists.

Each entry renders as a sentence, not a row: "Against Haze (120 games) you win 32% vs. a global 51% [CI 24–40%]. Weakness." With 12 games and 25% the interval is 9–53%. It holds the 51%, so that is at most a possible weakness on the watch list. This is the screen to show friends first.

**Across all your heroes.** A player who spreads a few games over many heroes has no hero with enough games to judge, but the games together do say something. While no hero has `VERDICT_FLOOR` games in scope (counting provisional ones), Improvement opens with a block pooled over every hero played, and Overview shows the same block above Focus areas. The server decides whether it exists (`across_heroes` in the API contract).

- **Three numbers:** deaths per game and net worth per minute, which are the entries of Performance's overall row, and the early-death share (data-model.md): how many of the player's games had a death in the first 10 minutes. Each shows its own sample size, 95% interval, baseline with its game count, and verdict. The rest of the overall row is one link away.
- **All heroes, always.** The My hero filter does not change the block, and when one is selected the block says so.
- **Analyzed games only, for early deaths.** Death times come from full metadata. When no game has been analyzed the block says so in words and shows no number, never 0%.
- **It steps aside.** Once any hero reaches `VERDICT_FLOOR` games the block is gone and the screens open as described below.

**The summary comes first.** The screen opens with a short summary: up to three things to work on and up to two strengths, side by side. "What wins your games" and the full lists follow below it, complete. The Overview's Focus areas strip shows the same summary. The server chooses the entries (`summary` in the API contract):

- **Confirmed before leaning.** Each side takes its confirmed entries first. Open places go to watch-list entries that lean the same way, but only those whose own 95% interval excludes the baseline: a weaker lean turns up in three rows out of ten with nothing behind it. The rest are only counted. The watch list holds both directions, so a leaning strength is never offered as something to work on.
- **Kinds take turns.** Within each of those two tiers: the best habit, the best matchup, the best item, then the second of each, and so on. Each kind keeps its own order (`priority` for habits, `delta` or the raw gap for the others), because no single number ranks the kinds fairly (data-model.md, "Digest priority"). Habits go first because they are the player's own play.
- **One stat per hero.** Lane-end and full-game versions of the same stat on the same hero (denies, last hits, deaths, net worth) take one place per side, the better-ranked one.
- **What is still unproven.** Each side gives its full confirmed and leaning counts, calling leaning ones "possible" to match their badges. A leaning entry is marked unconfirmed, and a side with nothing confirmed says so in words.
- **Wording.** An entry says how the stat differs from the baseline and how sure we are. It never says or implies that changing it will raise win rate. A win condition is cited only as an association in the player's own games, with both win rates, their intervals and game counts, and which games it covers.

**Habits by hero.** The third entry kind is a per-hero metric from Performance or Laning (deaths, net worth per minute, denies at lane end, …) whose verdict there is clear or leaning. An entry is that screen's metric row with the same numbers. Only its verdict can differ: a clear one that doesn't survive the digest's correction, or has fewer than `BASELINE_FLOOR` games, becomes leaning. The baseline is the mean for other players of the same hero, so a support hero is compared with other players of that hero. On a hero played in several roles that mean mixes the roles.

- **Its own field, grouped by hero.** Habits arrive in `habits`, one group per hero, each with its own confirmed weaknesses, confirmed strengths and watch list. They never join the matchup and item lists; only the summary mixes the kinds. A hero with no entries has no group, and the pooled overall row is not a habit.
- **Order.** Entries follow `priority` (data-model.md, "Digest priority"), because deaths per game and net worth per minute share no unit. Heroes with a confirmed weakness come first, ordered by their top one; the rest follow A→Z.
- **Collapsed.** Each hero is a collapsible card whose header counts its three lists; only the first starts open. The watch list is collapsed again inside it, with a note that many of these fade with more games: on a real account about as many leanings appeared (69 of 238 comparisons) as chance alone would give (about 60).
- **As a sentence:** "Denies on Infernus (37 games): you average 1.5 vs 4.7 for other Infernus players (140 games) [CI 1–2]." When comparing one bracket above, the group is named: "for Mystic Infernus players".
- **Not a cause.** Full-game numbers are partly a result of winning and losing, so the section says so. The lane-end ones are less affected, which is why a habit confirmed both at lane end and over the full game shows both.

**What wins your games** lists the lane-end conditions (of three tried) whose two win rates differ by more than chance explains, each with both rates, their intervals and the interval of the gap. Leaning ones are not shown. One with a negative gap sits under its own heading, "Goes with losing", because under the main one it would read as advice.

### 6. Management (behind the gear)

The header gear (visible only to viewers who can manage) opens a small menu with the two management surfaces; neither takes a nav tab:

- **Accounts** (`/accounts`): the account importer (adding a tracked account returns 202 and queues discovery; the onboarding progress card appears on success), a live ingestion-status panel polling `/api/sync-status`, and the tracked-accounts list with inline rename.
- **Era manager** (`/eras`), the small page backing the patch-notes detection discussed below:
  - List of eras with start dates and labels, read-only: the way to add one here is to confirm a candidate. Matches are re-binned by their start time, so that is always safe.
  - Pending era candidates with a link to the source patch notes post, change-line count, and Confirm / Dismiss buttons.
  - Confirming a candidate also closes the previous era at the new start date and triggers a baseline fetch for the new era's date range, so the new era has global numbers from day one.

> **Who can manage.** With Steam login configured (`DEADLOCK_BASE_URL` set), the management surfaces — the gear and the Accounts screen — show for authenticated users. The Era manager and the era banner show only for the site's admin, because all users share the eras: the Steam account in `ADMIN_ACCOUNT_ID`, or nobody when that is unset. `/api/auth/me` says so as `is_admin`, and the API refuses anyone else's confirm or dismiss with 403. A candidate can be decided once; a second decision is a 409. In local single-user mode (no login configured) the build-time `VITE_OWNER=true` flag shows them instead, and whoever may write is the admin. Hiding the gear and not registering the routes is convenience only; the API enforces authentication (or the explicit local `DEADLOCK_OPEN_WRITES=1` escape hatch) on every write. This supersedes the earlier `DEADLOCK_OWNER` interim owner gate described in previous revisions of this spec.

## Patch-notes-assisted era detection

Add to the nightly maintenance loop:

```
poll Steam News API (GetNewsForApp, Deadlock app id) for new posts
for each unseen post:
    score = f(title keywords, change-line count, hero-name mentions)
    if score > threshold:
        INSERT INTO era_candidates (post_url, posted_at, score, status='pending')
```

```sql
CREATE TABLE era_candidates (
    candidate_id  INTEGER PRIMARY KEY AUTOINCREMENT,
    post_url      TEXT NOT NULL,
    post_title    TEXT,
    posted_at     TEXT NOT NULL,
    change_lines  INTEGER,
    score         REAL,
    status        TEXT NOT NULL DEFAULT 'pending'  -- pending | confirmed | dismissed
);
```

Design stance: **the system proposes, you decide.** Confirming a candidate creates the `patch_eras` row with one click; dismissing it leaves the current era running. A heuristic can count change lines, but it cannot know that a single urn rework line outweighs forty number tweaks. Start the threshold loose (flag generously, dismiss freely) and tighten it once you've seen a month of candidates.

## API contract sketch

Reads are GET, and most take the scope params (`account_id`, `era_ids`, `date_window`, `badge_min`, `badge_max`, `compare_to`, `min_games`); the list says where one is scope-free. Badges run from 0 to 116; one outside that, or `badge_min` above `badge_max`, is a 422 on every endpoint. The writes are `POST /api/accounts`, `PUT`/`DELETE /api/accounts/{id}/name`, the privacy, refresh and era-candidate routes, and `POST /api/auth/logout`; signing in uses `GET /api/auth/login`, `callback` and `me`. The route table is `crates/api/src/app/routes.rs`.

```
GET /api/overview               (optional nudge=false skips the discovery-request write; last_matches[].analysis_state)
GET /api/matchups?hero_id=optional
GET /api/matchups/{enemy_hero_id}/games?hero_id=required   (the games behind one matchup row, newest first)
GET /api/items?hero_id=required
GET /api/popular-items?hero_id=required   (popular items on a hero that the account buys clearly less often)
GET /api/item-list             (public, takes no scope params: every named shop item, for the Items tab)
GET /api/items/{item_id}       (public: what an item does, who buys it and when; never 404s for a private account)
GET /api/items/{item_id}/use   (the scoped account's own use of the item, per hero)
GET /api/hero-skill-order?hero_id=required   (your opening sequence + first-maxed ability on a hero, wins/losses split; `path` = your ability paths, `population` = the live population's, `timing` = both sides' unlock and max times; a descriptive comparison, no verdict)
GET /api/performance            (continuous metrics per hero + overall, population-baselined)
GET /api/laning                 (net worth / last hits / denies at the lane-end mark, population-baselined)
GET /api/death-patterns         (deaths by enemy hero [raw], + death timing per game-minute vs live population)
GET /api/trends?hero_id=optional (win rate + metrics over time; own mode/granularity/window_games params, window_games at most 200; provisional-aware; metrics[].tracked=false for a stat the scope's game_mode doesn't report; metrics[].points[].baseline is each point's own baseline, and metrics[].baseline with its baseline_games that of the latest point that has a value; metrics[].verdict and verdict_reason judge the latest point that has a value)
GET /api/tilt                  (session-index + loss-streak buckets, self-baselined; provisional-aware)
GET /api/improvement?hero_id=optional (the digest: matchup + item lists, per-hero habits[], win_conditions[], the short summary, and across_heroes for a player with few games on every hero)
GET /api/recurring-players?hero_id=optional   (teammates + opponents, self-baselined)
GET /api/hero-records          (per-hero games/wins/Wilson/verdict vs own overall; provisional-aware; backs the Heroes list, its most-played default, and the Overview hero cards)
GET /api/heroes                (light played-hero picker — hero_id, name, image; backs the scope bar)
GET /api/scope-window          (the resolved date window: date_window, date_from, date_to, reason, gap_days, baseline_all_time, baseline_eras[]; backs the printed scope)
GET /api/baseline-coverage     (what the stored matchup and item baselines are made of at the scope)
GET /api/scope-comparison      (the resolved comparison group: compare_to, reason, current_rank, bracket, local_games, local_newest_match_at, local_bracket_name; backs the printed scope)
GET /api/ranks                 (rank tiers for the rank selector and printed scope, named for the eras the scope covers)
GET /api/matches/{match_id}    (match detail drill-in; optional account_id sets the "you" perspective)
GET /api/eras                  (+ POST confirm/dismiss for candidates)
GET /api/sync-status
GET /api/accounts              (scope-free; backs the Account picker — account_id, display_name, is_self)
GET /api/accounts/{id}/progress (scope-free; polled onboarding counts — known/analyzed/queued-by-tier)
GET /api/players/{id}/profile   (public, label-free profile header for /player/:id — display_name, current_rank, seasons, has_data; side-effect-free)
GET /api/players/{id}/coverage  (public, scope-free, side-effect-free account coverage — known/analyzed and each unanalyzed state, plus last_synced_at and discovery_requested; backs the coverage and last-synced lines)
POST /api/accounts/{id}/refresh (owner-only; files a discovery request through the mailbox, 10-min cooldown per account — 202 queued/already_queued, 401/403/409/429)
PUT /api/accounts/{id}/privacy  (verified Steam owner only; body {"private": bool} -> 200 {account_id, private}; 401/403)
```

A private account (see Public profiles & sharing) answers every account-scoped call above with 404 `{"detail": "This profile isn't available."}` for anyone but its signed-in verified owner. `/api/auth/me` carries `profile_private` (bool, or null when the viewer has no verified Steam account).

`/api/scope-window` returns `reason: null` for a window that filters by date. `reason` is `"no_break"` or `"untracked"` when `since-return` found nothing to filter on, and `date_from` is then `null`. `baseline_eras` lists the whole eras the population baselines cover, each `{era_id, label, started_at, ended_at}` with `ended_at: null` for the open era. When the baselines are not era-limited, `baseline_all_time` is `true` and the list is empty. `baseline_all_time: false` with an empty list means the selected eras and the window don't overlap. An unknown `date_window` is a 422 on every endpoint.

Example response row for /api/matchups:

```json
{
  "enemy_hero_id": 17,
  "enemy_hero_name": "Haze",
  "games": 12,
  "wins": 3,
  "winrate": 0.25,
  "ci_low": 0.089,
  "ci_high": 0.532,
  "global_rate": 0.514,
  "global_matches": 48211,
  "left_out_games": 0,
  "adjusted_rate": 0.37,
  "delta": -0.144,
  "verdict": "leaning_weakness",
  "verdict_reason": null
}
```

The interval holds the global rate, so this is a possible weakness, not a confirmed one. `global_matches` is what the weighted baseline is worth in games (data-model.md, "How big a weighted baseline is"), not a plain count.

An item row has the same fields without `left_out_games`. Its `global_rate` is the expected rate, and it also carries what that comes from: `hero_games`, `hero_winrate`, `field_winrate` and `field_winrate_without` (the last three `null` when unknown). Every Performance and Laning metric entry, `early_deaths` and every `/api/trends` metric carries `left_out_games` and `baseline_players`, the baseline's worth in equal players (`null` when there is none). `/api/death-patterns` has `timeline_left_out_games`.

`/api/baseline-coverage` returns `{matchups, items}`, each `{all_time_from_eras, since, eras, missing}`. `all_time_from_eras` is true when all-time was asked for and is the sum of the eras, starting at `since`. `eras` is how many eras are read, and `missing` lists the rank brackets with a gap, each `{badge_min, badge_max, name, earlier_name, renamed_at, eras}` where `eras` is in how many of them it is missing. The tables are bare lists, so they can't carry it themselves.

`verdict_reason` (additive, slice 0.5) is `"thin_baseline"` when the row's population baseline has more than zero but fewer than `BASELINE_FLOOR` games, `"few_players"` when it is worth fewer than 10 equal players, and on item rows also `"always_bought"` or `"no_hero_baseline"` (data-model.md, "What an item is compared with"). Otherwise it is `null`. It is carried on matchup and item rows, on every Performance and Laning metric entry, on every `/api/trends` metric, and on every Deaths timeline bin. Self-baselined rows (Tilt, Recurring players, hero records) carry it too, always `null`. The verdict of a row with a reason is always `not_enough_data`.

With `compare_to=bracket-above`, a population-baselined row with **zero** baseline games carries `verdict_reason: "no_comparison"`, whether there is no bracket above or that bracket has no games for the row. Its badge reads **No comparison**. At the default setting such a row keeps `null`.

`/api/scope-comparison` returns `reason: null` when the comparison is on, or `"top_bracket"`, `"no_rank"` or `"street_brawl"` when there is no bracket to compare with. `current_rank` is the rank timeline's current rank (also present when it is unusable), and `bracket` is `{tier, name, badge_min, badge_max}` in the current rank system, or `null`. `local_games` counts the player-games behind the live baselines across all heroes, `local_newest_match_at` is the newest one's start time, and `local_bracket_name` is what the bracket was called in that match's rank system, or `null` when that is the current system. All three are `null` without a bracket. With no `compare_to`, every field is `null`. An unknown `compare_to` is a 422 on every endpoint.

`/api/improvement` also carries `comparisons`, `{total, watch_by_chance}`: how many rows could have earned a verdict, and about how many of them chance alone would put on the watch lists. Each `win_conditions` entry is `{key, label, description, met, not_met, gap, gap_low, gap_high}`, sorted by `gap`, largest first. The interval of the gap never holds 0.

`/api/improvement` carries `habits` (additive, slice 2.1): a list of `{hero_id, hero_name, hero_image_url, provisional, confirmed_weaknesses, confirmed_strengths, watch_list}`. Each entry is a Performance or Laning metric entry plus `kind: "habit"`, `report` (`"performance"` or `"laning"`, since both have a `denies` and a `last_hits`) and the hero fields. The list is empty when nothing qualifies.

`/api/improvement` also carries `summary` (additive, slice 2.2): `{work_on, strengths}`, each `{entries, confirmed, leaning}`. `entries` holds at most three (`work_on`) or two (`strengths`) digest entries, in display order. `confirmed` and `leaning` count every digest entry of that direction, habits included, not only the ones shown. A summary entry is the digest entry unchanged plus `association`, and:

- an item also carries `hero_name`, since the same item can appear for two heroes;
- a habit also carries `provisional`, true iff it comes from Performance and any of that hero's matches in scope is a summary.

`association` is a copy of the `win_conditions` entry about the same lane-end stat (lane net worth → `won_lane`, lane deaths → `clean_laning`, lane last hits → `last_hit_lead`), and only when that condition was surfaced with a positive gap. It is `null` for every other entry. It covers the same games as `win_conditions`: every hero in scope, or the one in `hero_id`.

`/api/improvement` also carries `across_heroes` (additive, slice 2.3). It is `null` when any hero has `VERDICT_FLOOR` or more games in scope, or when there are no games. Otherwise it is `{games, heroes, provisional, metrics, early_deaths}`, and `hero_id` does not change it:

- `games` and `heroes` count the games in scope and the heroes they cover. `provisional` is true iff any of those games is a summary.
- `metrics` holds the `deaths` and `net_worth_per_min` entries of `/api/performance`'s overall row, unchanged.
- `early_deaths` is `{games, games_with, rate, ci_low, ci_high, baseline_rate, baseline_games, baseline_players, left_out_games, verdict, verdict_reason, games_needed}`. `games` counts only the games that can be judged, and `games_with` those with an early death. It is `null` when no game can be judged.

`games_needed` (additive, slice 2.3) is on every Performance and Laning metric entry (so on every habit), every Deaths timeline bin, every `/api/hero-records` row and `early_deaths`. It is the number of games still missing before a verdict is possible: 0 once the floor is met, and `null` when the baseline is missing, thin or made by too few players, since more games would not help.

`priority` (additive, slice 2.1) is on every Performance and Laning metric entry and every Deaths timeline bin, and so on every habit. It is a sort key, not a number to display, and is `null` when it can't be computed (no baseline, fewer than two games, or identical values in every game).

`/api/item-list` returns `[{item_id, name, image_url, tier, slot_type, is_disabled}]`, by tier and then name. It leaves out items with only an internal name.

`/api/items/{item_id}` (slice 3.2) returns `{item, population, bought_against, notes}`, or 404 `{"detail": "Item not found"}`. It takes the scope params, but a missing `account_id` never falls back to the default account.

- `item`: `{item_id, name, image_url, tier, slot_type, cost, is_active, is_disabled, details, components}`. `details` is `[{type, text[], stats[{label, value}]}]` and `components` is `[{item_id, name, image_url}]`. Fields not loaded yet are `null`, and `details` is then empty.
- `population`: `{reason, comparison_reason, not_applied, floor, coverage, heroes}`.
  - `reason` is `null` when there are numbers, else `"street_brawl"`, `"no_comparison"` (`comparison_reason` then says why, as in `/api/scope-comparison`), `"no_eras"` (the selected eras and dates don't overlap), `"no_baseline"` (no usable bracket) or `"no_purchases"` (usable brackets, but nothing reported for this item).
  - `not_applied` lists `"since-return"` and `"bracket-above"` when they were dropped for lack of an account.
  - `coverage` is `{all_time, games_used, games_in_scope, share, eras[]}`, each era `{era_id, label, started_at, ended_at, used[], missing[]}` with `era_id: null` for the all-time span. A bracket is `{badge_min, badge_max, name, earlier_name, renamed_at}`, and a missing one adds `reason`. The names are as in `/api/ranks`, for that era's dates, and all three are `null` for badges 0-9. The counts are player-games, and `share` is `null` when there are none. `coverage` itself is `null` for `"street_brawl"`, `"no_comparison"` and `"no_eras"`, which select no brackets.
  - `heroes` is `[{hero_id, hero_name, hero_image_url, games, buyers, buy_rate, avg_purchase_s, rank_status}]`, ranked heroes first and in order.
- `bought_against` (slice 3.3): `{reason, floor, all_time, eras, brackets, matches, unranked_matches_left_out, purchases, heroes_tested, pairs_tested, heroes}`.
  - `reason` is `null` when heroes are listed, else `"street_brawl"`, `"no_comparison"`, `"no_eras"` (as for `population`), `"too_few_matches"` (no enemy hero clears the floor), `"too_few_purchases"` (this item doesn't) or `"none_found"`.
  - `eras` is `[{era_id, label, started_at, ended_at}]`, empty for all time. `brackets` is a list of brackets as in `coverage`, or `null` for all ranks. They are named for the dates of the ranked matches counted here, not for the whole era.
  - `matches` is the population. `heroes_tested` counts this item's comparisons and `pairs_tested` all those the interval is corrected for. With the first three reasons nothing is read, and the counts are `null`.
  - `heroes` is `[{hero_id, hero_name, hero_image_url, difference, ci_low, ci_high, facing, not_facing}]`, clearest first. `difference` and its bounds are shares (0.05 is 5 points). `facing` and `not_facing` are `{matches, players, buyers}`.
- `notes` (slice 3.3): `[{text, written_on, enemy_hero, era, is_stale}]`, general notes first. `enemy_hero` is `{hero_id, hero_name, hero_image_url}` or `null`. `era` is `{label, started_at}`, with a `null` label when no confirmed era starts then.

`/api/items/{item_id}/use` returns `{reason, games, buyers, buy_rate, ci_low, ci_high, heroes}`. `reason` is `"street_brawl"` or `null`. Each hero is `{hero_id, hero_name, hero_image_url, hero_games, buyers, buy_rate, ci_low, ci_high, population_buy_rate, population_games, item}`, most games first, where `item` is that hero's `/api/items` row for this item, or `null` when it was never bought.

`/api/matchups/{enemy_hero_id}/games` (slice 3.4) returns `[{match_id, start_time, won, kills, deaths, assists, duration_s}]`, newest first, for the scoped account's games on `hero_id` against that enemy hero. It has one entry for every game the `/api/matchups?hero_id=` row counts at the same scope, `in_lane` included, and is empty when there are none.

`/api/popular-items` (slice 3.4) returns `{reason, comparison_reason, games, games_minimum, games_needed, popular_share, popular_count, population_games, coverage, items}`.

- `reason` is `null` when items are listed. Otherwise it is the first that applies of `"street_brawl"`, `"no_comparison"`, `"no_eras"` (these three as for the item page's `population`), `"no_baseline"` (no usable bracket has games on this hero), `"thin_baseline"` (fewer than `BASELINE_FLOOR`), `"too_few_games"` (the player's own), `"nothing_popular"` or `"none_below"` (popular items exist, and none is bought clearly less often).
- `games` counts the player's analyzed games on the hero. `games_needed` is how many more are needed to reach `games_minimum`, and `null` when a baseline reason applies.
- `popular_share` is the threshold for popular. `popular_count` is how many popular items were compared, and `null` when none were.
- `population_games` is the hero's baseline games. It and `coverage` (as for `/api/items/{item_id}`) are `null` for the first three reasons.
- `items` is `[{item_id, name, image_url, games, buyers, buy_rate, ci_low, ci_high, population_buy_rate, population_games}]`, most popular first.

Note the response carries everything the UI needs pre-computed, including the verdict. The frontend never recomputes statistics, which keeps the math in exactly one tested place.

## Presentation rules (the honesty contract)

1. **No bare percentages.** Every personal rate renders with its interval. Small samples get visibly huge whiskers, and that's the feature working.
2. **Color means significance, not magnitude.** A 20-point delta on 4 games stays gray; a 6-point delta on 80 games can be red. Color is reserved for "the interval excludes the baseline." Where a screen picks what stands out from many rows (the digest), a row must also hold up among all of them to count as confirmed.
3. **Sample sizes are always visible**, on personal rows and on the global baselines alike.
4. **Scope is always printed** next to any number it produced.
5. **Empty states explain themselves.** A new user sees "3 matches ingested, 47 queued, come back in an hour," not a blank table.
6. Baseline-backed fields are always era-scoped server-side via explicit date ranges (see ingestion spec, Loop 3); "all time" is a deliberately wide explicit range, never an omitted parameter. With a date window, a population baseline covers every whole era the window overlaps (and that is selected), and the printed scope names those eras and their dates.

## Provisional summaries (instant onboarding)

A freshly imported account is useless until the rate-limited drain loop fetches full match metadata — hundreds of matches take hours. But discovery's match-history call already carries per-match hero, K/D/A, net worth, last hits, denies, result, and duration, which it materializes into `account_match_summaries` at import time (ingestion spec; schema v17). The presentation layer reads those summaries so summary-capable screens render within seconds and **upgrade in place** as metadata lands.

**The union view.** `v_account_matches` (schema v19) is one per-`(account_id, match_id)` row set over two sources:

- **`source = 'full'`** — `match_players ⋈ matches`, every column populated.
- **`source = 'summary'`** — an `account_match_summaries` row whose `(account_id, match_id)` has **no** `match_players` row yet. Its damage/healing (`player_damage`, `obj_damage`, `healing`, `player_damage_taken`), `era_id`, `team`, and badge columns are **NULL** — "we don't know", never zero.

The anti-join is the no-double-count guarantee: the instant a match's metadata is ingested (in ingestion's own transaction), its `summary` twin disappears and the `full` row replaces it. Every match is counted exactly once, and the upgrade is atomic.

**Which screens read it.** The personal reads that don't need enemy composition select from the view: Overview's last matches, Performance, Trends, Tilt, and the per-hero record (`/api/hero-records`). Matchups, Items, Laning, Deaths, and Recurring players are unchanged — they genuinely need full metadata (enemy roster, purchases, lane snapshots, kill events), which a summary doesn't carry, so they stay `full`-only and never go provisional.

**Two honesty rules fall out of the NULLs, not special-case code:**

- **NULL input → NULL metric.** A metric whose source column is NULL yields NULL for that row (e.g. a summary row contributes its kills but not its damage-taken); the stats layer already drops non-finite values, so the metric reads its own honest sample size. A summary row with an unknown result (`won IS NULL`) is dropped from any win-rate stream — it can neither win nor lose a bucket.
- **Narrowed scope drops summaries.** Era- and badge-narrowed scopes exclude summary rows automatically, because NULL fails both `era_id IN (…)` and the badge `BETWEEN`. At the default all-time, full-range scope (no era filter, badge predicate dropped) summaries are included. A date window alone keeps them too: a summary knows its start time, so it can honestly be placed inside or outside the window. The population baseline on Performance/Trends is always `full`-only — a baseline must rest on real metadata, never another account's provisional guess.

**The `provisional` flag (contract).** Any response that can mix sources carries a top-level `"provisional": true|false`, true iff any contributing row is summary-backed, so the UI can badge the result "these numbers will improve" and re-poll. It appears on `/api/overview`, `/api/performance`, `/api/trends`, `/api/tilt`, and `/api/hero-records` (which also flags each hero row individually; Overview also carries per-row `source`). `/api/improvement` mixes sources only in its habits and in `across_heroes`, so it carries the flag on each `habits[]` group (true iff the group has a Performance entry and any of that hero's matches in scope is a summary) and on `across_heroes`, instead of at the top level. **Absent means always-full**: endpoints that never read summaries omit the flag entirely rather than hard-coding `false`. `/api/performance` returns `{"provisional": bool, "rows": [...]}` (the rows were a bare list before this contract).

**Rank timeline (contract, schema v22).** `/api/overview` carries three rank
fields: `mmr_series`, `seasons` and `current_rank`. `/api/players/{id}/profile`
carries `current_rank` and `seasons` only, not the series. All three are computed
server-side by `api::service::ranks::rank_timeline`.

- **`mmr_series`:** one point per rank row, oldest first:
  `{match_id, badge, start_time, season, rank_system, tier, subtier, name, color, badge_url}`.
  - Each point is named in the ladder of the season it falls in, so badge 55 is
    "Ritualist" in `legacy` and "Mystic" in `seasonal`.
  - Points before the first season are omitted.
- **`seasons`:** the seasons that have started, newest first:
  `{slug, label, rank_system, started_at, is_current, peak}`.
  - `peak` is that season's highest point (the first time it was reached), in the
    same shape as a series point.
  - `peak` is `null` for a season with no ranked games yet, and always `null`
    for `legacy`.
- **`current_rank`:** the latest series point, carrying its own `season`, or
  `null`.
- **No account:** the no-account overview returns `seasons: []`.
- **`/api/ranks`:** `[{tier, name, earlier_name, renamed_at, color, badge_url}]`, low to
  high. It takes the scope's `era_ids`, `date_window` and `account_id`, and like the item
  page works without a usable account.
  - `name` is the tier's newest name in the eras the baselines cover.
  - `earlier_name` is the name it had before `renamed_at`, when those eras also cover the
    older ladder and the name changed. Otherwise both are `null`.
  - `badge_url` is still always the legacy art.

**Progress endpoint.** `GET /api/accounts/{id}/progress` backs the onboarding UI's poll with cheap indexed counts: `known` (summary rows held), `analyzed` (matches with full metadata), and remaining queue depth by tier (`prioritized_pending`, `backfill_pending`, `deferred`, `unavailable`, keyed on `fetch_queue.discovered_for_account`). As the drain loop works, `analyzed` climbs toward `known` and the pending tiers fall. When `deferred + unavailable > 0` the progress card shows a quiet hint that some matches are waiting on data submission to deadlock-api, linking to the community ingest tool (the likely cause: the match salts were never submitted).

## Frontend presentation of onboarding and mode

These rules describe how the React app renders the contracts above. The frontend computes no statistics — it renders the counts and flags the API provides.

**Onboarding progress module.** After an import (Accounts screen) and on Overview whenever an account is still analyzing, a progress card polls `/api/accounts/{id}/progress`: every 5 s while the prioritized window is pending, and every 15 s during the backfill or while `known` is still 0 (the first answer usually comes before the worker has looked the account up). See "Polling" below for when it stops. It has two phases so the prioritized recent window reads differently from the slow backfill: while `prioritized_pending > 0` it shows **"Analyzed X of Y recent matches"** where `X = analyzed`, `Y = analyzed + prioritized_pending`; once that's drained it shows **"Full history loading in the background — X of `known` matches analyzed."** The card removes itself when nothing is pending. `analyzed` may then still be below `known`: matches that are waiting upstream, unavailable or never queued would keep the card up forever, and the coverage line already reports them. The unlock line below follows the same rule. The same counts drive the deep-analysis empty states, which show a live **"{feature} unlocks as matches are analyzed: X of Y done"** line instead of a bare "nothing yet."

**Data coverage line.** Directly under the printed scope in the scope bar, so it shows on every tab and on `/player/:id`, one compact line says how complete the scoped account's data is. It is backed by `GET /api/players/{id}/coverage`. That endpoint is public, scope-free and side-effect-free (it never files a discovery request), and the owner app uses it too. Response:

```
{account_id, tracked, known, analyzed, queued, waiting_upstream, unavailable, not_queued, complete}
```

- `analyzed`: the account's matches with full metadata (`match_players` rows).
- `known`: `analyzed` plus every discovery summary with no `match_players` row, so `analyzed ≤ known` and the four states below sum to `known − analyzed`.
- Each summary-only match is classified by its own `fetch_queue` row (joined on `match_id`, whichever account discovered it): `pending`, `backfill` or `failed` → `queued`; `deferred` → `waiting_upstream`; `unavailable` → `unavailable`; no row at all → `not_queued`. The same mapping produces Overview's `last_matches[].analysis_state` (plus `analyzed` for a full row), and it lives in one service helper.
- `tracked`: the account is a tracked account (its own history is discovered). `complete`: `known > 0` and `analyzed == known`.

Wording:

- Incomplete: **"Coverage: analyzed X of Y known matches"**, followed by "· Z unavailable" and "· N not queued", each only when it is above 0.
- Complete: **"Coverage: all Y known matches analyzed"**.
- Untracked (`tracked` false, e.g. a co-player's public profile): **"Coverage: X matches analyzed from tracked players' games; this account's own history isn't tracked here"**.
- Tracked but nothing known yet: **"Coverage: no matches known yet"**.

The help text (an InfoTip on the line) breaks down every state with its count. It also says that the line is account-wide (all modes and eras, not the current scope), and that **Statlock only knows about matches deadlock-api lists in this account's match history**: a game missing from that list never appears here. An amber warning marker appears only when `unavailable + not_queued > 0`. Like the header sync dot, this marks an operational state and never a verdict, so presentation rule 2 holds. Queued and waiting matches are work in progress and stay neutral. A complete or untracked line is never warning-styled.

**Last synced and Refresh.** A second line sits beside the coverage line, so it also shows on every tab and on `/player/:id`. It says when deadlock-api was last checked for the scoped account's new matches. It reads two additive fields of the coverage response:

- `last_synced_at`: `sync_state.last_synced_at`, an ISO time, or `null` when the account was never synced or isn't tracked.
- `discovery_requested`: true while a `discovery_requests` row is waiting for the daemon.

Wording:

- Synced: **"Last synced 12 minutes ago"**, or **"Last synced just now"** under a minute. Hovering shows the exact local time.
- Tracked but never synced: **"Not synced yet: first import pending"**, with no time. A never-synced account must never show a time, an epoch, or "0 minutes ago".
- Untracked: no sync text at all. The coverage line already says this account's history isn't tracked here.

**Refresh** renders only for the signed-in owner: the viewer can manage (`useCanManage`), and the scoped account is in their own `/api/accounts` list. It never renders under `/player/:id`, which stays read-only, or for a never-synced account. Pressing it calls `POST /api/accounts/{id}/refresh`:

- **202 `{account_id, status, requested_at}`.** `status` is `"queued"` when this press filed the mailbox row, and `"already_queued"` when a row was already waiting (for example, from the automatic nudge), in which case nothing new is filed. Either way the line says **"Refresh queued. The worker checks this account for new matches, usually within 5 minutes."** The note stays as long as `discovery_requested` is true.
- **429 with `Retry-After`.** The 10-minute cooldown (ingestion spec, "Manual Refresh") is active, and nothing is filed. The `detail` says why in plain words, and the line shows it. For example: "Refresh already requested 1 minute ago. You can refresh again in 9 minutes." or "This account was checked 2 minutes ago. You can refresh again in 8 minutes."
- **409.** Never synced, so nothing to refresh yet. **403.** Not your account, or writes are disabled. **401.** Not logged in.

The coverage query polls every 15 s while `queued > 0` **or** `discovery_requested` is true. When the daemon's visit lands, the row disappears and `last_synced_at` moves forward. The line then reads the new time, the queued note clears, and the poll stops unless the visit queued new matches.

**Polling.** Every poll above stops after 10 minutes without a new answer, so a stopped worker or a failing endpoint isn't asked forever. The header's sync indicator asks once a minute, and stops after an hour without a change. When its `last_discovery_at` moves, the coverage line is read again. When the coverage line's sync time or match counts change, the open screen refetches, at most once a minute while matches are queued and once more when the last one is done. That is how provisional numbers deepen without a reload. A hidden tab doesn't poll.

**Dates of matches** are in the viewer's own timezone everywhere, so one match never shows two days. The Dates control's windows and the era ranges are UTC days, and the scope bar says so.

**Errors.** A failed request says what happened: the server's own sentence when it sent one, otherwise whether the server failed or couldn't be reached, with a button to try again. A failed refresh keeps the numbers already on screen. An unknown address, match id or item id gets a plain "not found" page. Commands for starting the worker or the API, here and in empty states, show only to the admin (see "Who can manage"), or without login to the `VITE_OWNER` viewer.

**Provisional badge.** Summary-capable views (Overview, Performance › Over time, Insights › Do you tilt?) render a small inline badge — *"early results, deepening as matches are analyzed"* — when the response's top-level `provisional` is true. The Heroes list and the Overview hero cards badge individual rows from `/api/hero-records`' per-hero flags the same way. The badge is **always in the DOM** and only toggles a visibility class, so it appears and disappears with the flag without shifting layout. It never blocks or greys the numbers; those already render honestly from whatever sources are present.

**Mode scope control and Normal-only analytics.** The scope bar carries a **Mode** control (Normal default, Street Brawl the alternative), serialized as the `game_mode` scope param (`"1"` Normal, `"4"` Street Brawl) that every analytical endpoint already honors — this extends the scope-selector table above, which predates the control. Street Brawl is a minor mode and must never mix into Normal analytics. With five tabs the gate applies per tab, per segment, or per section, so muting one analysis never silences its Brawl-friendly neighbors:

- **Render under Brawl:** Overview (minus the Focus areas strip and hero cards, which rest on Normal-only analytics and link into Normal-only views), Performance › Over time, and Insights › Do you tilt? — their endpoints honor `game_mode`, and summaries carry Brawl rows, so a Brawl player still sees their record, KDA, farm stats, and trend lines.
- **Normal-only, full note:** the whole Heroes tab, Performance › Overall and › Laning (per segment), and Improvement show the short "deep analysis is Normal-only" note rather than an empty table. Their population baselines are Normal-centric even where the endpoint honors `game_mode`.
- **Normal-only, compact note:** Insights › Deaths and › Recurring players show a one-line note inside their card while the session analysis beside them keeps rendering.

In every case the gate lives in the wrapper (tab, segment, or section), so the gated view's query never fires under Brawl.

**Stats a mode does not report.** Street Brawl sends some stats as a placeholder 0 (today only `denies`; docs/api-findings.md, "Street Brawl"). Ingest stores them NULL, so they never reach an average or a baseline. On a view that renders under Brawl, such a metric shows a short muted **"Not tracked in Street Brawl"** in place of its number, sparkline and baseline. It never shows 0, and never a bare "—", which would read as "no data yet". The API states this rather than the frontend inferring it. `/api/trends` carries `metrics[].tracked: bool` (additive), which is false for a metric the scope's `game_mode` does not report and always true for `win_rate`. The mode → unreported-stat table lives in one place, `crates/tracker/src/modes.rs`.

## Verify-before-building list

Carried over from earlier discussion, the things the first hour of implementation should confirm against the live API before trusting this spec:

1. Which nullable `match_players` columns the metadata endpoint actually populates (lane, denies, purchase timestamps).
2. Whether analytics endpoints accept date-range or version filters that map onto eras, or only fixed windows (if fixed, eras approximate via date ranges).
3. The finest rank-bracket granularity the analytics endpoints return.
4. Steam News API output for a known major patch vs. a known minor one, to calibrate the era-candidate scoring.

## Acceptance scenarios

1. A matchup with 2 games never displays a verdict, regardless of record.
2. With Compare against at "Same rank range", changing the rank range changes both personal stats and the baseline consistently (baseline re-sums counts across the included brackets). With "One bracket above my rank", changing the rank range changes only the personal stats; the baseline stays on the bracket above the account's current rank.
3. Redrawing an era boundary recomputes every era-scoped stat correctly with no re-ingestion.
4. A bookmarked URL with scope params renders the identical view on another machine opened on the same UTC day over the same data. A relative date window is stored as its preset, so opened later it resolves to later dates, and the printed scope shows the dates in use.
5. The improvement screen never shows an unconfirmed delta outside the watch list.
6. With the database empty, every screen renders a helpful empty state, not an error.
7. On Recurring players, a co-player you've shared only 2 games with is never listed; one you've shared 3–4 with is listed but shows no verdict (only ≥5 can), and an untracked player appears as `Account <id>`.
8. Every legacy route (`/matchups`, `/laning`, `/trends`, `/deaths`, `/tilt`, `/recurring-players`) redirects into the six-tab structure with the scope query string intact.
9. For a user with data, `/heroes` with no `hero_id` opens on the most-played hero's detail — never an empty picker.
10. Under Street Brawl, Performance › Over time's Denies card reads "Not tracked in Street Brawl", with no number and no sparkline, and `/api/trends?game_mode=4` returns it with `tracked: false` and null values and baseline. Every other card still shows its numbers, and under Normal every metric is `tracked: true` with unchanged values.
11. An account with unavailable matches shows "Coverage: analyzed X of Y known matches · Z unavailable" with warning styling, beside the printed scope on every tab (Overview, Heroes, Performance, Insights, Improvement), in both the owner app and `/player/:id`. `unavailable` counts every known match whose queue row is unavailable, whichever account discovered it.
12. A fully analyzed account's coverage line reads "Coverage: all Y known matches analyzed", with no warning styling and no unavailable or not-queued part.
13. A known match with no `fetch_queue` row counts as not queued, never as queued or unavailable, and gives the coverage line warning styling.
14. Visiting `/player/:id` makes no write. For a stale tracked account, `discovery_requests` stays empty after the coverage call and `/api/overview?nudge=false`. Under a pin the frontend never requests `/api/accounts/{id}/progress`, including on deep-analysis empty states, and requests Overview with `nudge=false`. The owner's Overview still nudges as before.
15. Overview's recent matches label each known-but-unanalyzed row with its state in plain words (Queued, Waiting on deadlock-api, Unavailable, Not queued). When a shown row is unavailable, one line under the table names the likely cause and the ingest tool or web upload. A row that is analyzed carries no label.
16. An untracked co-player's coverage line on `/player/:id` says its matches come from tracked players' games, with no warning styling.
17. On every tab, in the owner app and on `/player/:id`, the scope bar shows the scoped tracked account's last sync as relative text ("Last synced 12 minutes ago"), with the exact local time on hover. `/api/players/{id}/coverage` returns `last_synced_at` and stays side-effect-free.
18. The signed-in owner of an account last synced more than 10 minutes ago presses Refresh. `POST /api/accounts/{id}/refresh` returns 202 `{status: "queued"}`, exactly one `discovery_requests` row exists for the account, and `refresh_requested_at` is stamped. This holds even when the last sync is inside the 30-minute automatic-nudge floor. The UI then reads "Refresh queued. The worker checks this account for new matches, usually within 5 minutes." The coverage query polls every 15 s while `discovery_requested` is true.
19. A second Refresh press within 10 minutes of the last press, or of the last completed sync, files nothing: the `discovery_requests` row count and `refresh_requested_at` are unchanged. The API returns 429 with `Retry-After`, and the UI shows its plain-words reason ("…You can refresh again in N minutes."). When the automatic nudge has already queued a row, Refresh returns 202 `{status: "already_queued"}` and files nothing new.
20. No Refresh control renders for an anonymous visitor, for a signed-in user whose accounts don't include the scoped one, or anywhere under `/player/:id`. The API refuses all three: 401 when auth is on and nobody is logged in, 403 for a signed-in non-owner, and 403 when writes are disabled. None of them writes a `discovery_requests` row or `refresh_requested_at`.
21. A tracked account that was never synced shows "Not synced yet: first import pending", with no time and no Refresh control, and `POST …/refresh` returns 409 and files nothing. An untracked account shows no sync text at all.
22. A signed-in user whose Steam login is account A sets their profile private from the gear menu. `PUT /api/accounts/A/privacy {"private": true}` returns 200, and `/api/auth/me` then reports `profile_private: true`. Setting it back to false makes every read below public again.
23. With A private, an anonymous visitor and a signed-in user other than A's owner each get 404 "This profile isn't available." from every scoped analytical endpoint called with `account_id=A`. Called with no `account_id` they answer about the viewer's own account instead. The same holds for `/api/players/A/profile`, `/api/players/A/coverage` and `/api/accounts/A/progress`, and for `POST /api/accounts/A/refresh` by a user who added A. None of these calls writes a `discovery_requests` row or `refresh_requested_at`.
24. With A private, A's owner signed in gets 200 from all of those read endpoints, with the same body as before the flag was set.
25. With A private, the SPA shell for `/player/A` carries the generic link-preview tags (no name, rank or badge image) for anonymous and non-owner requests, and A's signed-in owner gets the personalized tags. `/player/A` in the browser shows "This profile isn't available.", with no name, rank or counts, and the owner app shows that sentence in place of a screen's data.
26. A signed-in user who has added A to their own accounts, but whose Steam login is a different account, gets 403 from `PUT /api/accounts/A/privacy`, and the flag is unchanged. With auth off, the same PUT returns 403, and a flag already set has no effect on any read.
27. The demo profile (`DEMO_ACCOUNT_ID`, not private) still works for an anonymous visitor: its profile, coverage, Overview (`nudge=false`) and link-preview tags are unchanged, and `/api/auth/me` returns its `demo_account_id`. If the demo account is private, `/api/auth/me` returns `demo_account_id: null` to everyone but its owner, so no demo button renders.
28. A matchup with a large personal sample (150 wins of 200 against a ~0.5 global rate) returns `clear_strength` with `verdict_reason: null` when its baseline has `BASELINE_FLOOR` games. The same personal record against a baseline of `BASELINE_FLOOR − 1` games returns `not_enough_data` with `verdict_reason: "thin_baseline"`, and still reports `global_rate` and `global_matches`.
29. The same holds for a continuous metric on Performance. A large personal sample against a population of `BASELINE_FLOOR − 1` player-games gets `not_enough_data` with `verdict_reason: "thin_baseline"`, with `baseline_mean` and `baseline_games` still present. Against `BASELINE_FLOOR` player-games it keeps its verdict and `verdict_reason: null`.
30. In the UI, a thin-baseline row's verdict badge reads "Too few baseline games" in neutral gray, never "Not enough games yet". Its tooltip reads "The baseline here is only N games, too few for a reliable comparison." followed by the first advice that can still help, so it never suggests widening something already at its widest: "Try widening the rank range." while the rank range is narrowed; else "Try including more eras.", "Try setting Dates to Any time." or both in one sentence, for whichever is set; else "This scope is already at its widest, so it needs more recorded games." The Deaths timeline shows one line under the chart saying the same, with the field's game count. When comparing one bracket above, the advice never suggests the rank range, which doesn't move that baseline: it suggests eras or dates if set, else "Try setting Compare against to Same rank range."
31. Self-baselined screens (Tilt, Recurring players, hero records) are unaffected by the baseline floor: their verdicts are unchanged and every row carries `verdict_reason: null`.
32. With `date_window=last-30-days` on 2026-12-23, every analytical endpoint counts only the account's matches from 2026-11-23 00:00 UTC onward. A match one second earlier is excluded. `last-90-days` does the same from 2026-09-24.
33. For an account with several breaks of 30 days or more, `since-return` starts on the UTC day of the first match after the most recent one. A gap of exactly 30 days counts; one second less does not. Street Brawl and unanalyzed matches count as activity.
34. For an account with no 30-day break, `since-return` returns the same body as no window on every analytical endpoint, and the scope reads "Since I came back (no break of 30+ days found, showing all dates)". For an untracked account it also filters nothing, and the scope says that its match history isn't tracked.
35. When a window starts partway through era A and runs into era B, personal numbers count only matches inside the window. Matchup, item, Performance, Laning, Over time and Deaths baselines cover all of A and B and nothing earlier. The scope names both eras and their full dates. A window starting exactly on B's boundary does not include A.
36. With a window and selected eras, personal matches satisfy both, and baselines use only selected eras the window overlaps. If none overlap, every screen shows its empty state, not an error, and the scope says the selected eras and dates don't overlap.
37. Choosing a preset prints its name and resolved dates on every tab, for example "Last 30 days (Nov 23 to Dec 23, 2026)". The preset survives tab changes, other scope changes and reload. With no window the URL, requests and numbers are unchanged. An unknown `date_window` is a 422 from the API and is ignored by the frontend.
38. For an account whose current rank is badge 46, `compare_to=bracket-above` returns the same personal numbers as no `compare_to` on Matchups, Items, Performance, Laning, Over time and Deaths, while every population baseline covers only badges 50-59. An item's interval may differ, since it belongs to the comparison. On Improvement, every entry's numbers match its Matchups or Items row, and "What wins your games" is identical.
39. For an account in the top bracket (badge 110 or above), `bracket-above` returns the personal numbers with no baseline, `not_enough_data` and `verdict_reason: "no_comparison"`. The scope bar says "You're already in the top bracket, so there is no bracket above to compare with."
40. An account with no rank, or whose latest rank is from an earlier rank system, behaves as in 39. The scope bar says "No current rank is known for this account, so there is no bracket above to compare with."
41. Under Street Brawl, `bracket-above` behaves as in 39 on Over time. The scope bar says "Street Brawl has no ranks, so there is no bracket above to compare with."
42. When the bracket above has 1 to `BASELINE_FLOOR − 1` games for a row, the row keeps its baseline value and count and carries `verdict_reason: "thin_baseline"`. With zero games it carries `"no_comparison"`.
43. The scope label names the comparison group on every tab, for example "vs Mystic (one bracket above Sentinel)". A line under it gives the locally recorded game count and newest match date, and the bracket's old name when those matches predate the current ladder. Every baseline number shows the group's name and its own game count.
44. The setting survives tab changes, other scope changes and reload. At the default, the URL and requests are unchanged. An unknown `compare_to` is a 422 from the API and is ignored by the frontend.
45. A hero metric with at least `BASELINE_FLOOR` games that is on the bad side of that hero's population mean by more than the digest's corrected level appears in that hero's `confirmed_weaknesses` with `kind: "habit"` and the same numbers as its Performance or Laning row. Its sentence names the hero, games, mean, baseline mean with its game count, and interval.
46. Deaths confidently below the hero's population mean appear under `confirmed_strengths`, never as a weakness.
47. A habit whose 70% interval clears the baseline, but not at the digest's corrected level, appears only in `watch_list` as leaning, even when its row on Performance is clear. One with fewer than `VERDICT_FLOOR` or `min_games` games, or with a thin baseline or one of too few players, appears nowhere.
48. With `hero_id`, only that hero's habit group is returned. Without it, each hero with at least one entry has a group, and the pooled "overall" row never appears.
49. Habits are ordered by `priority`, nulls last. Matchup and item entries keep the values and order of their tables; only a clear verdict may become leaning.
50. With more than three confirmed weaknesses and more than two confirmed strengths, `summary` holds exactly three and two, all confirmed, and its counts give the full totals. The full lists and habit groups are unchanged and complete.
51. Each side of the summary lists confirmed entries before leaning ones, shows a leaning one only when its own 95% interval excludes the baseline, and within a tier takes the best habit, matchup and item in turn. A leaning strength never appears under `work_on`, nor a leaning weakness under `strengths`. One stat on one hero appears at most once per side.
52. For a player with only strengths, `work_on.entries` is empty and the screen says "No confirmed or possible weakness at this scope." The strengths still show.
53. With nothing confirmed, leaning entries are marked unconfirmed, and the summary says how many are possible and that more games could confirm or erase them. With none leaning either, it says no stat is clearly different yet, which doesn't prove they match the baseline. When there are no win conditions either, the screen's empty state (scenario 6) takes its place.
54. A lane-end habit whose matching win condition is surfaced with a positive gap carries it as `association`. The text gives both win rates, intervals and game counts, names the games covered, and calls it an association. Otherwise `association` is `null`.
55. Improvement opens with the summary, above "What wins your games" and the full lists. Overview shows the same entries. Both render them in server order, without filtering or slicing.
56. A player with 6 games across 4 heroes, none with `VERDICT_FLOOR` games, gets `across_heroes` with 6 games and 4 heroes. Its deaths and net worth per minute equal Performance's overall row, and `early_deaths` carries its own game count, Wilson interval and baseline. Overview shows the block above Focus areas and Improvement shows it above everything else, each number with its sample and interval.
57. A game counts once toward the early-death share however many early deaths it has. A death at `LANE_END_S` counts; one second later does not. The baseline is the same share over other players' games on the same heroes at the same scope, weighted by the player's own mix. A share clearly below it is a strength, and a baseline under `BASELINE_FLOOR` games gives no verdict.
58. For a thin player whose games are all provisional summaries, `early_deaths` is `null` and the screen says it needs analyzed matches, never 0%. With some games analyzed, it covers only those and shows that smaller count.
59. A game that ended before the lane-end mark, or whose death records are incomplete with no known early death, is left out of the share on both sides.
60. Once any hero has `VERDICT_FLOOR` games, `across_heroes` is `null`, and Overview and Improvement open with the same content as before.
61. A hero metric or hero record with 2 games reads "Not enough games yet: 2 of 5", and its explanation names the hero and says a verdict becomes possible, not certain. A thin baseline still reads "Too few baseline games", and a row with no baseline promises no number.
62. Selecting a hero leaves the block unchanged, and it says it covers all heroes. With no bracket above to compare with, it shows the personal numbers with no baseline.
63. Every verdict reads as its everyday label from "Verdict labels". Below `VERDICT_FLOOR` games the badge says how many games there are and how many are needed, on every table. A row with a thin or missing baseline never shows a games target, whatever its own sample.
64. Hovering or focusing an interval bar shows the rate, both 95% bounds, the baseline value, and the game counts behind the rate and the baseline. Win rates show one decimal there. With no baseline it says so and names no baseline count. The interval on screen is unchanged.
65. In the Matchup, Item and Performance tables an arrow beside the delta says whether the number is above or below the baseline, with the same words for screen readers. It never takes a verdict color. It is absent below `VERDICT_FLOOR` games and without a baseline, and an exact tie shows "=".
66. Deaths above the baseline show ↑, and the row says "lower is better" on screen. A higher-is-better metric above its baseline shows the same ↑ without that note.
67. A Glossary button in the header, on public profiles too, opens one definition each of verdict, interval, baseline and scope. It opens by keyboard, closes on Escape, and changes neither the screen nor the scope.
68. A popular item's page lists heroes by buy rate, each with games and average purchase time, and names the eras and rank brackets covered with their share of games.
69. An item with no description shows its stats and components, and no text about the missing description.
70. A disabled item says it is no longer in the shop. With no population rows it says no purchases are reported, never 0%. The player's own past purchases still show.
71. A hero with under `BASELINE_FLOOR` games is not ranked and shows no rate. A hero with no item row is listed as under the reporting minimum, never 0%. Both are named below the table.
72. A bracket with only one side of the buy rate counts in neither, and is printed as missing with its reason. Badge 0-9 reads as games with no recorded rank, not as a failed fetch.
73. For a player who never bought the item, Your use says so with their game count and interval, and shows no verdict.
74. For a hero the player buys it on, timing and verdict equal that hero's `/api/items` row, and the buy rate counts only analyzed games.
75. A visitor with no account sees What it does and Who buys it. Your use is absent, and `/use` is never requested.
76. With account A private, `/api/items/{id}?account_id=A` returns the same body to a non-owner as with no account, for every date and comparison setting. `/use` returns the standard 404. `/player/A/items/{id}` shows the unavailable notice above the public sections, with nothing about A.
77. Without a usable account, "Since I came back" and "One bracket above" are not applied, and the page says so.
78. Under Street Brawl the page shows What it does and says the rest covers Normal only.
79. Item names and icons in the hero Items table and Match detail link to the page, keeping the scope and the `/player` base.
80. An unknown item id shows "Item not found", not a backend error.
81. The Items tab lists every named shop item under its category and tier, each linking to its page with the scope and the `/player` base kept. It also works with no account, and under the notice on a private profile.
82. Items no longer in the shop are listed apart from live ones. Items with only an internal name are not listed.
83. Typing in the search box keeps the items whose name contains the text, ignoring case, retired ones included. No match says so.
84. An item bought clearly more often when a hero is on the enemy team lists that hero under "Bought more often against", with the difference, its corrected interval, and the matches and purchases behind it.
85. With no real relationships in the data, no hero is listed, and the section says no difference was large enough to rule out chance.
86. A pair below the floor is not shown, however large its difference.
87. The section says its numbers come from the N matches analyzed on this site, not all of Deadlock, and names the eras and ranks.
88. When a rank range leaves too few matches, the section says so, and that recent matches carry no rank.
89. A note for the newest confirmed era appears in its own section, marked as the author's opinion, with its date and era and no stale marker.
90. A note for an older era shows a stale marker naming that era.
91. An item with no notes shows no notes section.
92. At eras that ended before Jul 30 2026, badges 50-59 read "Ritualist" in the rank selector, the printed scope and the item page. At eras that started after it, they read "Mystic".
93. When the eras fall on both sides of the change, the names read "Mystic (Ritualist before Jul 30, 2026)". A rank whose name didn't change prints once.
94. "Bought more often against" names ranks from its own matches: when every ranked match it counts predates the change, badges 50-59 read "Ritualist" alone, even in an era that runs past it.
95. On the hero page, the hero's name, icon and wins/games stay visible while scrolling, on wide and narrow screens. On narrow screens the section bar stays visible too, and a jump link lands its heading below both.
96. With fewer than 10 analyzed games on the hero, the popular-items block says how many there are and how many are needed, and lists nothing.
97. An item bought in at least 40% of the hero's baseline games, where the player's 95% interval is wholly below that rate and their own rate is at most half of it, is listed with both rates, the interval and both game counts, and links to its item page. Disabled items are never listed.
98. For a player who buys every popular item, the block says none is bought clearly less often, and how many popular items it compared.
99. With no usable buy-rate baseline for the hero at the scope, the block says so, even when the player is also below the minimum. It never shows 0%.
100. The block names the eras and rank brackets its numbers cover, and any that are missing. Over several eras it adds that part of a gap can come from the era mix. Its text describes a difference and never advises buying.
101. Opening a matchup row on the hero page lists the games against that enemy on that hero, newest first, each linking to Match detail with the scope and the `/player` base kept. The list is as long as the row's game count, including for a matchup with one or two games.
102. With In-lane on, the list holds only games in the same lane pair, and is still as long as the row's count.
103. The all-heroes grid has no expandable rows and requests no game lists.
104. On a hero where at least 25% of the population's games with a path share one, the Skill order section shows that path beside the player's own, each with its game count, and the population's with its player count.
105. On a hero where no path reaches 25%, the section says there is no common path and still lists the most frequent ones with their counts.
106. Points taken in the same second have no known order. A game where that leaves the first two maxed abilities unclear counts toward no path, and the section says how many were left out.
107. With fewer than 30 different players in the population, no population path or time is shown, and the section says how many there are and how many are needed.
108. When a rank range or comparison bracket removes every ranked match, the comparison is hidden. The reason says how many of the hero's games were left out for having no rank, and that recent matches carry none.
109. With fewer than 5 games with a path, the player's own path reads "2 of 5 games", and the population's paths still show.
110. The section states the population's games, players, eras and ranks, and says how many games have no known rank. It never calls the population high-rank or typical of all Deadlock, and shows no verdict, verdict color or win rate by path.
111. The scoped player's games are never in the population, and the wins and losses split is unchanged.
112. With login on, a signed-out visitor opening Overview, Heroes, Performance, Insights or Improvement gets the landing page with the demo link and a Steam login. The API returns no account and none of the operator's numbers, and files no discovery request. Items and a link with `account_id` still work.
113. With login on, a signed-in user who names no account gets the account they logged in with, on every endpoint.
114. Only the account in `ADMIN_ACCOUNT_ID` can confirm or dismiss an era candidate. Another signed-in user gets 403 and sees no Era manager or banner, also when they have added the admin's account to their list. Without the setting nobody can. Deciding a candidate twice returns 409 and changes nothing.
115. The name a user gives while adding an account is never returned to another user who adds it. A name has at most 64 characters (400) and a user at most 1,000 names (409).
116. A Steam callback opened in a browser that did not start that login returns 400, creates no session, and never contacts Steam. A callback works once.
117. When every request slot stays taken for 10 seconds, a request gets 503 with `Retry-After`. A write that the browser marks as coming from another site gets 403.
118. A player who does exactly as well as the field on every hero, but plays a hero mix of their own, has a baseline equal to their own average on every pooled row: Performance, Laning, Over time, Deaths and the early-death share. The field's hero mix does not move it.
119. Games on a hero (or a matchup pair) that nobody else played are in neither the player's number nor the baseline, and their count is on the row and on the screen.
120. A baseline of 200 games by two other players gives no verdict and `verdict_reason: "few_players"`. The badge reads "Too few other players".
121. When the all-time matchup or item rows are incomplete, all-time baselines are the sum of the current eras, never both added together, and a line under the table says so and names the ranks not fetched yet.
122. A player who wins 60% on a hero and 62% with an item that also helps the field gets no verdict for it. The item's tooltip gives the hero record and the field's rates with and without the item.
123. Every entry on the confirmed lists holds up among all the comparisons of the digest. The screen says how many there were and how many chance alone would put on the watch lists.
124. A win condition is listed only when the interval of its gap leaves out 0, and one with a negative gap only under "Goes with losing".
125. A minute with no deaths in 50 games is a strength against a field at 0.10 deaths a game, and no clear verdict against one at 0.06. The `30m+` bin never gets a verdict this way.
