# Deadlock Stat Tracker: Ingestion Worker Behavior Spec

Companion to the data model doc. This describes how the background process that keeps the database fresh should behave. The implementation is the `ingest` crate (crates/ingest).

## What the worker is

A single long-running (or regularly launched) process with three jobs, run as separate loops on different schedules:

| Loop | Purpose | Cadence |
|---|---|---|
| Discovery | Find new match IDs for tracked accounts | Per account, 30 min – 24 h by activity |
| Drain | Fetch full metadata for queued matches | Continuous, rate-limited |
| Maintenance | Re-queue stale failures, refresh assets | Nightly (baselines: chunked into drain-idle gaps, see Loop 3) |

Keeping them separate matters: discovery is cheap (one match-history call per account), draining is the expensive part, and maintenance is housekeeping. Different costs, different schedules.

## Loop 1: Discovery

```
each daemon iteration:
    for each account DUE by sync_state.next_discovery_at (or flagged in discovery_requests):
        history = GET match-history(account_id)
        new = history where match_id > sync_state.last_match_id
              or the match is neither queued nor stored, NEWEST first
        for match in new:
            if (this is the account's FIRST sync or match_id <= last_match_id)
               and the match is not among the history's newest 50:
                status, priority = 'backfill', 0     # older remainder of an import
            else:
                status, priority = 'pending', 1      # fresh, user-facing work
            INSERT OR IGNORE INTO fetch_queue
                (match_id, status, priority, discovered_for_account=account_id)
        update sync_state.last_match_id to max seen
        update sync_state.last_synced_at
        update sync_state.next_discovery_at    # by activity, see below
```

Design notes:

- **`INSERT OR IGNORE` makes discovery idempotent.** If you and your brother both appear in the same match, it gets discovered twice but queued once. Idempotency (safe to run the same operation repeatedly) is the property to aim for everywhere in this system. It also makes the **first discoverer win**: a match already queued through another account keeps its original `discovered_for_account` and priority.
- **The first-import split (newest 50 pending, rest backfill).** A fresh import's newest matches are what the user opens the app for — and the oldest are the likeliest to 400 on missing replay salts — so only the newest 50 queue as priority-1 `pending`; everything older queues as `backfill`, which drains only when nothing fresh is eligible anywhere. Once an account is synced, its few new matches per cycle all queue at priority 1 so fresh games appear quickly.
- **`discovered_for_account` is the fairness handle.** The drain loop round-robins across the accounts owning eligible rows (see Loop 2), so two simultaneous bulk imports interleave instead of the first starving the second.
- **The high-water mark (`last_match_id`) tells new from old, not known from unknown.** The API sometimes lists a match only after newer ones. Until 2026-12-29 only ids above the mark were queued, so such a match was skipped for good (406 of them had piled up). Every id in the history is now checked against the queue and `matches`, which costs no extra request.
- **A visit that fails is not a sync.** No response, a non-200 and an unusable 200 body all return 0, leave `last_synced_at` alone and schedule the next try: 30 min, or 5 min while the account's first import is outstanding. One account's failure never stops the others.

### Activity-aware cadence (schema v20)

A flat 30-minute poll costs one API call per tracked account forever, and accounts accumulate permanently (every Steam login tracks one). At the 1-request-per-5-second budget, ~300 accounts × 1 call / 30 min already saturates the entire budget with discovery alone, starving the drain loop. So each account carries a **`sync_state.next_discovery_at`** and is rescheduled after every visit by how recently it was *played* (the max `start_time` in `account_match_summaries`, read after the summary upsert), not by a flat timer:

| Bucket | Condition | Next visit |
|---|---|---|
| Active | new matches this pass, or last match within 48 h | 30 min |
| Idle | last match 2–14 days ago | 6 h |
| Dormant | last match > 14 days ago, or never any | 24 h |

- The daemon's discovery pass selects only accounts **due** by `next_discovery_at` (`NULL` = due now, so accounts predating the migration are visited once and then scheduled). Total calls per cycle track the *active* account count, so the registry can grow without discovery swallowing the budget.
- **A failed visit reschedules on the active cadence too** (30 min; 5 min for a first import), not "due now" — otherwise a persistently-erroring account would be retried every single iteration instead of every 30 min.
- 30 minutes for an active account is deliberate. Deadlock matches run 25 to 45 minutes, so polling faster buys almost nothing and just burns the API's goodwill.
- The manual **run-once** path (`statlock ingest run-once`) still visits *everyone* regardless of schedule — the "catch up when you play" shape — and stamps the same schedule as a side effect, so a manual run and the daemon share one cadence.

### The `discovery_requests` mailbox (web → daemon)

An idle account's owner reopening the app should still feel current, but **the web process must never call the external API** — the rate limit is enforced only in the daemon, and a request-triggered fetch from the web process could blow past it. Instead, hitting `/api/overview` or `/api/accounts/{id}/progress` for an account whose last discovery is over 30 minutes old writes a row into **`discovery_requests`** (a small mailbox table, `INSERT OR IGNORE` keyed by `account_id`), unless Overview is called with `nudge=false`, which the public `/player` route always sends (an anonymous visitor's read must not write). The daemon treats a requested account as immediately due, discovers it on its next iteration, and deletes the row. A freshly-synced account (within the 30-min floor) or a never-synced one (owned by the immediate first-import path) files nothing.

**Manual Refresh (schema v23).** A signed-in owner of an account can press Refresh, which calls `POST /api/accounts/{id}/refresh` and files the same mailbox row. The press skips the 30-min floor: right after a match, the floor would almost always block it, because an active account was checked under 30 min ago. Instead it has its own **10-minute cooldown per account**, measured from both the last press (`sync_state.refresh_requested_at`, written by the web process) and the last completed sync (`last_synced_at`). The press is refused while either one is under 10 minutes old.

- Why 10 minutes: each press costs exactly one match-history call. Even a user pressing all ten of their accounts non-stop adds about 60 calls an hour, roughly 8% of the 720-calls-per-hour budget. The window is also longer than the daemon's worst-case pickup (one baseline span, about 3 min), so presses can't stack up. And no second match can finish inside it.
- A never-synced account is refused, because its first import is already immediate. The daemon's cadence and rate limiting are untouched: the daemon just sees a mailbox row, as before.

## Loop 2: Drain (the rate-limited heart)

```
forever:
    row = first non-empty tier of:
      (a) pending / due-failed rows with priority > 0:
            fairness: among accounts owning such rows (discovered_for_account),
            pick the one with the OLDEST sync_state.last_drained_at (NULL first,
            ties by account_id), then take its NEWEST match_id
      (b) pending / due-failed rows at priority 0 (legacy / revived rows):
            ORDER BY discovered_at, match_id DESC
      (c) 'deferred' rows whose retry is due: while Steam can be asked, those it has
            not refused yet first, then by priority; otherwise only recent games
      (d) 'backfill' rows: same per-account fairness as (a), newest first
    while metadata is paused: no row    # five 429s or five transient failures in a row
    if no row: sleep 60s, continue      # (daemon: baseline chunk first, Loop 3)

    after the fetch attempt completes -- ANY outcome, a 404 or 429 spent a
    request just like a 200 -- stamp sync_state.last_drained_at for
    row.discovered_for_account (the round-robin cursor)

    wait_for_token()                  # rate limiter, see below
    response = GET match-metadata(row.match_id)
                 with disable_steam=true, except for (c) while Steam can be asked
                 (what differs for those calls: see "The Steam quota")

    case response:
    200 -> parse (see Parsing notes), write in ONE transaction,
           mark status='fetched'
           if the body can't be parsed/inserted -> bad payload (below):
               treat as the match's fault, roll back, spend one attempt
    400 or 404 about "salts" ->          # nobody's fault: not parsed yet
           status='deferred', retry hourly, NO attempt spent
           (given up after 14 days)
    any other 4xx ->                     # the match's fault
           attempts += 1
           if attempts >= 5: status='unavailable'
           else: status='failed', next_retry_at = backoff(attempts)
    429 ->                               # our fault
           do NOT increment attempts; a deferred row stays deferred
           status='failed', next_retry_at = when the quota is back
           five in a row: pause all metadata calls until then
    5xx or timeout ->                    # the world's fault
           do NOT increment attempts
           status='failed', next_retry_at = now() + 5 minutes, doubling to
               1 hour while the same match keeps failing this way, and
               never sooner than a Retry-After header asks
           transient_strikes += 1        # any answer below 500 resets it
           if transient_strikes >= 5:
               pause all metadata calls for 15 minutes   # circuit breaker
               reset transient_strikes
```

A pause is a time in `worker_meta` (`metadata_paused_until`, `steam_quota_paused_until`),
never a sleep: discovery, maintenance and baselines go on, a restart doesn't forget it,
and `run-once` exits instead of waiting.

### The Steam quota

deadlock-api answers a metadata call from its own store, or else asks Steam. Only Steam has
the small quota (2-3 an hour per IP, 300 with an API key), and refused calls count against
it (api-findings, "Rate-limit quotas"). So the two are asked separately:

- **The store first.** New matches and backfill are fetched with `disable_steam=true`, which
  never asks Steam. A match that is not there costs one extra request, becomes `deferred`
  (`last_error = 'not stored'`) and spends no attempt. Any 4xx here means "not stored".
- **Then Steam, in order of importance.** Deferred matches are fetched without the flag:
  those Steam has not refused yet first, then by priority. They go before backfill, because
  an unused quota is lost and a used up one stops them after a few calls.
- **A 429 or a 5xx from a Steam call pauses only Steam calls** (`steam_quota_paused_until`).
  For a per-IP 429 the pause is the quota's whole `period`: retrying when `next_request_in`
  ended kept the quota used up for days in December 2026. For a "Global" quota, which
  everyone shares, the server's time is used. After a 5xx or a network error it is 5 min or
  the Retry-After header, and that match itself waits an hour.
- **Meanwhile, recent games are looked up again every hour** in the store (priority 1,
  discovered within 2 days), because uploads mostly come soon after a game.
- `deferred_since`, which starts the 14 days, is set only when Steam itself has said no.

### Rate limiting

Use a token bucket, the standard pattern and worth learning by name:

- The bucket holds one token (a larger one would allow bursts) and refills at `rate` tokens per second (say 0.2, i.e. one request every 5 seconds).
- Every API call costs one token. No token available means the worker sleeps until one is.
- The time of the last request is in a stamp file, read under a file lock for every request, so a one-off command and the daemon share one limit.
- Add jitter: before each call, on top of the wait for a token, sleep an extra random 0 to 2 seconds. Perfectly periodic traffic is the signature of a bot misbehaving; jitter makes you a polite citizen and avoids thundering-herd patterns if you ever run more than one worker.

Start very conservative (one request per 5 seconds is only ~17k/day, far more than a personal tracker needs) and check deadlock-api's published limits and headers before tuning up. They're community-run on donations; treat their servers the way you wish Valve treated your match report unlocks.

### Exponential backoff

```
backoff(attempts) = min(base * 2^attempts, cap) + jitter
base = 10 min, cap = 24 h, jitter = 0 to 30 s
attempts 1 -> ~20 min, 2 -> ~40 min, 3 -> ~80 min, 4 -> ~160 min; the 5th gives up
```

The intuition: if something failed just now, it'll probably still fail in one second, but it might work in ten minutes. Doubling the wait each time means transient problems resolve quickly while persistent ones stop wasting requests.

### Whose fault was it? (this distinction does a lot of work)

- **The match's fault** (a 4xx that is not about salts, **bad payload**): increment `attempts`, eventually give up to `unavailable`. These are your throttled old match reports.
- **Our fault or the world's fault** (429, network blips, 5xx): never count against the match. The match is fine; the conditions weren't. Retrying it later costs nothing.
- **Nobody's fault yet** (not stored, or Steam's "salts cannot be fetched"): the match is `deferred` and spends no attempt. It is given up 14 days after Steam first said no.

Mixing these up is a classic ingestion bug: a flaky network at 3 a.m. permanently marks 50 perfectly good matches as unavailable.

**Bad payload** is the newest match's-fault kind and the subtlest: an HTTP **200** whose body can't be turned into rows — empty, truncated, or an unexpected shape that makes JSON decoding, the parser, or the insert fail (including a `hero_id` the assets table doesn't know yet, which fails the foreign key). Left unguarded, that error ends the drain step while the row is still `pending`, so every later pass refetches the same match and fails again — one poison message halts ingestion for everyone. So the success path is wrapped: on any parse/insert failure we roll back the match transaction, archive the raw body into `raw_api_responses` (so nothing is lost for later forensics), record `last_error = 'bad payload: <message>'`, and spend one attempt exactly like a 404. The daemon logs a warning and moves on to the next row.

> **Where a successful metadata body is archived (deliberate spec change).** Every response is archived raw before parsing (hard rule 2) — with ONE exception for the highest-volume payload. A metadata body runs 1.2–1.6 MB, and a *successful* 200 was being stored twice: once in `matches.raw_json` and once in `raw_api_responses`. So for a metadata 200 that ingests cleanly, `matches.raw_json` IS the raw archive (stored zlib-compressed via `tracker::rawstore`, byte-identical to what was fetched, so any future re-parse or backfill — soul curves, death timing — works unchanged), and the duplicate `raw_api_responses` insert is skipped. The archive-on-failure above is exactly why the skip is safe: a 200 whose parse/insert fails never reaches `matches`, so it still gets archived into `raw_api_responses` (and `reprocess-archive` recovers from there). The only cost is a narrow window — a hard process crash *between* the fetch and the commit loses that in-memory body — but the row is still `pending`, so it's simply refetched: no durable loss. Every non-200 response and every other endpoint archive into `raw_api_responses` as before. Those bodies are stored zlib-compressed as well (`archive_response`), about a fifth of their size and byte for byte recoverable; rows from before that are plain TEXT until `statlock ingest compress-archive` converts them. Read either column only through `tracker::rawstore::load`, which handles both.

For the unknown-`hero_id` case specifically there's a recovery step before we give up: the drain worker refreshes the assets table **once per run** (a new hero usually just means the nightly asset refresh hasn't happened yet), and if the hero is still unknown it writes a placeholder `heroes` row (`name = 'Unknown hero <id>'`) so the match ingests now and the foreign key holds; the next nightly refresh overwrites the placeholder with the real name.

### Parsing notes

The metadata payload has no flat damage or healing fields. Each player
carries a `stats` time series sampled across the match, and the final
totals are whatever the LAST entry of that series holds. The parser
extracts player_damage, obj_damage, and healing from there (see
docs/api-findings.md for the exact shape).

Two rules follow:

- **A missing or empty series yields NULLs, never zeros.** A zero is a
  claim ("this player did no damage"); a NULL is an admission ("we don't
  know"). Averages and baselines must not be polluted by fake zeros.
- **A stat the match's mode does not report is NULL, never the API's 0.**
  Street Brawl (`game_mode 4`) sends `denies` as a literal 0 everywhere: the
  flat field, every `stats[]` snapshot, and match-history rows (see
  docs/api-findings.md, "Street Brawl"). The parser stores it NULL in
  `match_players`, `laning_stats` and `account_match_summaries`. The
  mode → unreported-stat table is `crates/tracker/src/modes.rs`, the one place both
  ingest and the API read it from. `reprocess-archive` re-applies the rule to
  rows stored before it existed, with no API calls.
- **The full series stays in raw_json untouched.** This finding confirms
  the per-minute data exists, which means future features (soul curves,
  death timing) backfill from already-ingested matches with no
  re-fetching. Do not extract more than the finals for now.

### Crash safety

Two rules make the worker survivable:

1. **All progress lives in the database, none in memory.** The queue, the high-water marks, and retry timestamps are all rows. Kill the process at any moment and restarting resumes exactly where it left off. This is why the data model has `fetch_queue` at all.
2. **One match = one transaction.** Either all of a match's rows land (match, 12 players, item purchases) or none do. A crash mid-write can't leave a half-ingested match that poisons later stats.

## Loop 3: Maintenance (nightly)

```
once per day (e.g. 4 a.m.):
    -- second chances: Valve's unlock throttle means yesterday's
    -- 'unavailable' may be fetchable today
    UPDATE fetch_queue
       SET status='pending', attempts=0
     WHERE status='unavailable'
       AND last_attempt_at < now() - 24h
       AND last_error IS NOT 'not parsed (gave up)';   -- see below

    -- monthly only: a genuine second chance for matches that aged out of the
    -- deferral path. Resets status, attempts, AND deferred_since (the last one
    -- matters most) for rows whose last_error is 'not parsed (gave up)'.
    once per ~30 days (tracked in worker_meta.last_gave_up_revive_at):
        UPDATE fetch_queue
           SET status='pending', attempts=0, deferred_since=NULL, last_error=NULL
         WHERE status='unavailable' AND last_error='not parsed (gave up)';

    refresh heroes / items from assets API

    -- let SQLite recount what its query planner relies on, only for tables that
    -- grew a lot since last time (sampled, so well under a second)
    PRAGMA optimize

    log a one-line summary:
        "discovered X, fetched Y, failed Z, backfill B, unavailable W, queue depth Q"
```

### Baseline refresh: off the nightly critical path

Baselines (one call per era span x decade bracket x endpoint — roughly 480
rate-limited calls when everything is due, as on a fresh database) are NOT part
of the nightly job above. They refresh **incrementally in the daemon's idle
gaps**: only when a drain step finds nothing eligible, the daemon refreshes **at
most one due era span** (~37 calls), then re-enters the loop immediately — so
new drain work is noticed right away and user-facing fetches always go first. A
fresh database converges to fully-built baselines over its idle time instead of
making its first user wait an hour before their first match ingests.

Per-span rules (unchanged in substance):

- For each era in patch_eras, plus one explicit all-time span, call analytics
  with min/max date params set to that era's boundaries. NEVER omit the date
  params: the endpoint defaults to a trailing 30-day window, which would
  silently store recent-meta numbers under an older era's label.
- Per bracket: matchups overall (`same_lane_filter=false`), matchups same-lane
  (`true`), and items. The filter is always sent, because the API defaults it to true. Plus **one**
  `hero-stats?bucket=avg_badge` call per span for the hero totals (v26), which covers
  every bracket at once, so its failure and its retry do too. It is recorded with
  `badge_min` 0.
- Due-ness is staggered by mutability and tracked per era in
  `baseline_refresh_state`: the open era refreshes **nightly** (not on every
  idle pass — it would otherwise re-fetch continuously whenever the queue is
  empty), recently closed eras weekly, old eras and the all-time span monthly.
- All spans evolve a single snapshot in place, replacing only the due eras'
  rows, so the latest snapshot stays complete for the read layer.
- Rows are swapped **per call, and only on success**: the old bracket is deleted
  in the same transaction that inserts its replacement. A failed call (non-200
  other than 429, or a 200 whose body isn't a JSON list) leaves the previous rows readable. A
  valid empty list is an answer ("no data"), not a failure.
- A failed call is recorded in `baseline_fetch_failures` (v25) and retried **on
  its own**, not with its whole era: 1 h after the first failure, doubling to a
  24 h cap. The era still counts as refreshed. The daemon retries up to 12 due
  calls per idle pass when no span is due; `run-once` retries all due calls after
  draining, whether or not nightly maintenance was due.
- A **429** is not that call's failure: it stops all baseline calls until the time
  the server gives (`worker_meta.baselines_paused_until`, so it survives restarts).
  The era stays due. Baselines share an hourly quota with match-history
  (api-findings, "Rate-limit quotas"), so pushing on would block discovery.
- **An interrupted span carries on with its next call**, not from its first
  (`worker_meta.baseline_pass_<era_id>`: calls done and when it began). Starting over
  spent the quota on the same first calls each time, and on 2026-12-31 the all-time span
  stopped getting anywhere. A span finished this way is dated from when it began.
- A refresh skips a call that is already waiting for its own retry, so one that always
  times out isn't paid for twice.
- **A 429 on match-history holds baselines back too.** The account is asked about again
  after 5 minutes (or the server's wait, at most 30), and baselines wait twice that long,
  so discovery gets the first room that comes free.
- A network error (no HTTP response) is that call's failure too. Three in a row stop
  the refresh and leave the span due: with no network, a span of timeouts would only hold
  up the other loops.

### When a maintenance step fails

Each step of the nightly job is logged and skipped if it fails, and the night is still
stamped as done. Before, one malformed assets body restarted the whole job on every pass
and nothing else ran. The failed step gets its next chance the following night.

The manual `run-once` shape runs the fast nightly part (if due), then discovery and
drain, and **only then** all due spans and failed-call retries. Baselines ran first
until 2026-12-23, when a full rebuild used up the shared quota and discovery got
nothing but a 429. They are checked on every run, so a rebuild cut short by a 429
resumes on the next one.

That nightly re-queue line is the entire automation story for your old match reports: every time Valve lets you unlock another batch, the tracker absorbs them within a day with zero manual steps.

**Why the nightly pass excludes `'not parsed (gave up)'`.** A match that spent `MAX_DEFER_AGE_S` (14 days) on the patient deferral path without ever parsing lands in `unavailable` with that specific `last_error`. Its `deferred_since` is 14 days old. If the nightly revive re-queued it, the next drain would get the same "salts cannot be fetched" 400, re-defer it, and immediately see `now - deferred_since >= MAX_DEFER_AGE_S` again — so it flips right back to `unavailable`, having burned one API call for nothing. Every night. Forever. So the nightly pass skips these rows, and a separate **monthly** pass (throttled via `worker_meta.last_gave_up_revive_at`) gives them a real second chance by resetting `deferred_since` too, letting a genuinely recovered old match restart the 14-day clock cleanly instead of aging out on the first retry.

## How it actually runs

Three reasonable shapes, in order of complexity:

1. **A script you run when you play** (`statlock ingest run-once`): runs discovery once, drains until the queue is empty, exits. Simplest possible start, and totally fine for week one.
2. **A scheduled task** (Windows Task Scheduler / cron) running that same script hourly. Set-and-forget without long-running process headaches. Probably the right MVP shape.
3. **A persistent daemon** (`statlock ingest run-daemon`) running all three loops, deciding itself what is due. The "real" shape, what the Compose stacks run, and what you'd want once a web UI reads the database live.

Because all state is in SQLite, these are the *same code* invoked differently. You can graduate from 1 to 3 without rearchitecting, which is the payoff of the crash-safety rules above.

## Observability (don't skip this)

A worker that runs silently in the background will fail silently in the background. Minimum viable visibility:

- Log every state transition: `match 38221904 pending -> fetched (1.2s)`.
- Log every rate-limit event and backoff decision.
- A tiny `status` command (or later, a UI badge) that prints queue depth, last discovery time, and counts by status. If `unavailable` climbs or `last_synced_at` goes stale, you want to notice in seconds, not weeks.

## Settled defaults (tune later, with reasons logged)

| Knob | Default | Why |
|---|---|---|
| Discovery interval | 30 min | Matches your match length; faster is waste |
| Drain rate | 1 req / 5 s + jitter (default) | Polite to a donation-funded API; configurable via `DEADLOCK_REQUESTS_PER_SECOND` — raise ONLY with the maintainers' blessing |
| Max attempts | 5 | Past 5, it's a throttle problem, not a retry problem |
| Backoff base / cap | 10 min / 24 h | Spans "blip" to "wait for Valve" |
| Re-queue window | 24 h | Matches the unlock-throttle rhythm |

## Test scenarios the implementation must pass

Worth writing down now, because these become your test suite and the acceptance criteria in your Claude Code prompt:

1. Run discovery twice in a row: queue contains no duplicates.
2. Kill the process mid-drain, restart: no match is lost or double-written.
3. Simulate a 429: the match's `attempts` is unchanged and nothing sleeps. After one from a Steam call, stored matches (backfill too), discovery and baselines go on, and Steam is not asked again until the quota is back. Five in a row stop all metadata calls, also after a restart.
4. Simulate five 404s on one match: it lands in `unavailable`; nightly job revives it.
5. Two tracked accounts in the same match: one queue row, one fetch, both visible in stats.
6. A 200 with an empty / `not json` / `{}` body: the match is marked `failed` (bad payload, one attempt spent) and the drain loop proceeds to the next queued match instead of crashing; five such payloads land it in `unavailable`.
7. A match whose players include a `hero_id` not in the assets table: exactly one asset refresh fires, and the match still ingests — via the refreshed assets, or via a `'Unknown hero <id>'` placeholder row if the refresh didn't learn it. A burst of new-hero matches triggers at most one refresh per daemon run.
8. Discovery on a malformed / non-list 200 body returns 0, does not count as a sync, and the daemon continues; history/mmr rows without a `match_id` are skipped, not crashed on.
9. The nightly revive never touches `'not parsed (gave up)'` rows; the monthly pass resets them (including `deferred_since`) exactly once per ~30 days.
10. An unexpected exception inside one daemon iteration is logged with a traceback and the daemon sleeps 30 s and continues; Ctrl-C and SIGTERM still end the daemon cleanly.
11. The first metadata fetch after a fresh import is that account's NEWEST match; a first import of more than 50 matches queues the newest 50 as priority-1 `pending` and the remainder as `backfill`.
12. Two simultaneous bulk imports interleave: consecutive fetches alternate accounts (round-robin on `sync_state.last_drained_at`), each account newest first.
13. `backfill` rows drain only when no `pending` or due-`failed` row is eligible anywhere, and no `deferred` row while Steam can be asked.
14. A queue holding any eligible drain work never triggers a baseline span; on a fresh database with one imported account, all 50 prioritized matches complete before the first span. An idle daemon refreshes at most one due span per pass (continuing the loop, not sleeping) and sleeps only when nothing is due.
15. Ingesting a Street Brawl match stores `denies` NULL for every player. Its reported stats (K/D/A, net worth, last hits, player/obj damage, healing, damage taken) and its purchases are stored as sent.
16. A Street Brawl match's `laning_stats` rows carry `denies` NULL.
17. Discovery stores a Street Brawl match-history row's summary `denies` as NULL, while a Normal row whose `denies` is 0 keeps 0.
18. `reprocess-archive` on a database holding Street Brawl rows with a stored `denies` of 0 sets them NULL (in `match_players` and `account_match_summaries`), leaves Normal rows untouched, and changes nothing on a second run.
19. A failed baseline call keeps that bracket's previous rows, records one failure, and is retried alone once its backoff elapses; success clears the record and invalidates the API's baseline cache.
20. Loading items stores `cost`, `is_active`, `is_disabled` and `details_json`. A field the response leaves out is NULL (an absent `disabled` means the item is live), and an item with no text keeps its stats.
21. Stored item text contains no markup. Words shown only as an image's `alt` text survive, and are not repeated when the text already says them.
22. Components are stored as item ids. An unknown component is logged and left out, and reloading leaves no stale or duplicate rows.
23. Hero totals are stored per era and decade bracket from one call per span. A failed call keeps the old rows and is retried alone.
24. A bracket with hero totals but no item rows is left out of both sides of the buy rate and reported as skipped.
25. After migrating to v26, every era already marked refreshed has its hero-totals call queued, without refetching the rest of the era.
26. The overall matchup call sends `same_lane_filter=false` and the same-lane call sends `true`. After migrating to v27, every stored overall bracket is queued for refetching, and same-lane rows are untouched.
27. A match listed below the high-water mark that is neither queued nor stored gets queued: urgent if among the history's newest 50, else as backfill.
28. A maintenance step that fails (no network, an unusable body) does not stop the others, and the night is stamped as done.
29. Two running processes share the 1-request-per-5-seconds limit, and a clock set back costs one ordinary wait.
30. The worker's heartbeat is renewed before every request.
31. A match that is not stored spends no attempt. Steam is asked first for matches it has not refused yet, new games before old ones.
32. A recent game that is not stored is looked up every hour while the Steam quota is used up.
33. A baseline span cut short by a 429 carries on with the refused call, makes none twice, and finishes as long as each run gets one call through. A refused match-history call is tried again before baselines go on.
