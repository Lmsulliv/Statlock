# Statlock

Statlock is a self-hosted statistics tracker for [Deadlock](https://store.steampowered.com/app/1422450/Deadlock/),
built around one goal: **helping you actually improve**. Instead of dumping raw
winrates, it treats your match history as a small statistical sample and is
honest about what that sample can and cannot say: matchup and item verdicts use
Wilson confidence intervals and Bayesian shrinkage toward population baselines,
and anything without enough games says "not enough data" instead of pretending
five matches are a trend. It runs as a small web app (in-app title: *Deadlock
Stat Tracker*) that continuously ingests your matches and turns them into
evidence you can act on.

<!-- screenshots: drop 1-2 images here before publishing, e.g.
![Overview](docs/img/overview.png)
![Heroes](docs/img/heroes.png)
-->

## Before you start: get your matches ingested

Statlock reads match data from [deadlock-api.com](https://deadlock-api.com), and
deadlock-api can only serve full metadata for matches whose identifiers have
been submitted to it. Players make sure their own matches are covered by running
the community's [deadlock-api-ingest](https://github.com/deadlock-api/deadlock-api-ingest)
tool, a lightweight background app that watches Steam's local HTTP cache and
submits match IDs and salts as you play. If you prefer not to run it, there is a
web-upload alternative at <https://deadlock-api.com/ingest-cache>. Without this,
older or uncovered matches show up in Statlock as pending or unavailable rather
than fully analyzed.

## What's inside

- **Overview**: rank over time and recent matches, with sync status at a glance.
- **Heroes**: your matchups (as and against every hero) and item performance,
  each with a confidence-aware verdict instead of a bare winrate.
- **Performance**: per-hero metrics (KDA, souls, damage, laning) compared
  against the population baseline at your rank, plus trends over time.
- **Insights**: death patterns (who kills you, and when in the game), plus
  session and tilt analysis and how you perform alongside recurring teammates.
- **Improvement**: the honest summary of where the evidence says you're strong
  or weak, and what remains simply unproven.

Any profile is shareable read-only at `/player/<account-id>`; pasted links
unfurl with the player's name and rank badge.

## Stack

Rust (axum) over SQLite, with a separate ingestion worker that drains
match data from deadlock-api.com under a strict rate limit. The frontend is
React + Vite + TypeScript, served by the API from a single origin, so there is
no separate frontend server and no CORS.

## Quickstart (local, single user)

Requires Docker. From the repository folder, create a file named `.env`
containing this one line (private single-user mode, no login):

```dotenv
DEADLOCK_OPEN_WRITES=1
```

Save it as plain UTF-8. (In Windows PowerShell, `echo ... > .env` writes UTF-16,
which Compose can't read.) Then start the app:

```sh
docker compose up -d --build
```

and register your account so the worker has something to fetch:

```sh
docker compose run --rm worker statlock ingest --db /data/tracker.db add-account <account-id-or-SteamID64-or-profile-url> --self
```

The app is at <http://localhost:8000>, reachable from this machine only. The
worker fetches your match history in the background (politely: one API request
per 5 seconds). See [docs/deploy.md](docs/deploy.md) for all environment
variables and the setup without Docker.

## Running locally without Docker (development)

For working on the code, run the API and the Vite dev server (hot reload)
directly. You need Rust (1.90 or newer) and Node 22. Vite serves the app at
<http://localhost:5173> and forwards every `/api/...` request to the API on
port 8000.

Once, after cloning (and `migrate` again after pulling a schema change):

```sh
npm --prefix frontend ci
cargo run -- migrate data/tracker.db
cargo run -- ingest --db data/tracker.db add-account <account-id-or-SteamID64-or-profile-url> --self
```

`serve` does not create or change the database: it refuses to start until
`migrate` has run.

**Writes are off unless you turn them on.** Without `DEADLOCK_OPEN_WRITES=1` in
the API's environment, reads work but every write (adding an account, renaming
one, confirming or dismissing an era) is refused with a 403. The server does not
read `.env`, so set the variable in the shell that starts it.

PowerShell (Windows), one terminal each, all from the repository folder:

```powershell
# 1. API: writes open, no login, reachable from this machine only
$env:DEADLOCK_OPEN_WRITES = "1"
cargo run -- serve --host 127.0.0.1 --port 8000

# 2. Frontend dev server
npm --prefix frontend run dev

# 3. The worker, which fetches the matches
cargo run -- ingest --db data/tracker.db run-daemon
```

bash / zsh, the same three:

```sh
DEADLOCK_OPEN_WRITES=1 cargo run -- serve --host 127.0.0.1 --port 8000
npm --prefix frontend run dev
cargo run -- ingest --db data/tracker.db run-daemon
```

Keep `--host 127.0.0.1` while writes are open: `0.0.0.0` would let anyone on
your network add accounts or change eras with no login. The Accounts and Era
manager screens only appear when `frontend/.env.local` contains
`VITE_OWNER=true` (copy `frontend/.env.example`).

## Deploying for real

For a public VPS deployment (Steam login, HTTPS via Caddy, Litestream backups,
and a full runbook), see [docs/deploy-production.md](docs/deploy-production.md).

## Credits

All match data comes from the excellent community-run
**[deadlock-api.com](https://deadlock-api.com)**; this project would not exist
without it. Please be considerate of their service if you self-host.

Statlock is a fan project. It is **not affiliated with Valve Corporation** or
with deadlock-api.com. Deadlock and its assets are trademarks and/or copyrights
of Valve Corporation.
