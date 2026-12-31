# Deploying behind a single origin

> **Going to a public VPS with HTTPS + backups?** This page covers the app's
> single-origin model and the dev Docker Compose stack. For the production setup
> — Caddy/TLS, Litestream backups, firewall, and a full VPS runbook — see
> [deploy-production.md](deploy-production.md).

In production one binary, `statlock`, does everything. `statlock serve` serves
**both** the JSON API (under `/api/*`) and the built React SPA (everything else)
from one origin. There is no separate frontend server and no CORS — the browser
sees a single host. The ingestion worker (`statlock ingest ... run-daemon`) runs
alongside it as a second process sharing the same SQLite file.

> Authentication is **Steam OpenID**, opt-in via `DEADLOCK_BASE_URL`. Set it to the
> app's public origin to require login (and CSRF) on every write.
>
> **Writes fail closed.** If you don't set `DEADLOCK_BASE_URL`, writes return `403`
> until you explicitly set `DEADLOCK_OPEN_WRITES=1` — the private single-user escape
> hatch that runs every write as one local user with no login. This means a deploy
> that forgets to configure auth rejects writes instead of silently exposing a
> shared admin panel. Set exactly one of the two; reads are always open.

## Environment variables

| Variable            | Used by | Required | Meaning |
|---------------------|---------|----------|---------|
| `DEADLOCK_DB`       | Both    | No (image defaults to `/data/tracker.db`) | Path to the SQLite database. The worker's `--db` flag, when given, wins (see below). |
| `DEADLOCK_BASE_URL` | API     | No (unset → auth off) | The app's public origin (e.g. `https://stats.example.com`). When set, Steam login is required: writes need a session (401 without one) and are CSRF-protected. Steam redirects back to `<base>/api/auth/callback`. Use `https://` in production so the login cookies are `Secure`. |
| `DEADLOCK_OPEN_WRITES` | API  | No (unset → writes closed unless `DEADLOCK_BASE_URL` is set) | Set to `1` for a private single-user deploy: writes are open with **no login**, running as one local user. Ignored when `DEADLOCK_BASE_URL` is set (Steam login wins). With **neither** variable set, writes fail closed — every write returns `403` while reads stay open — so a deploy that forgets to configure auth can't expose a shared admin panel. |
| `STEAM_API_KEY`     | Worker  | No (clean no-op when unset) | Steam Web API key for persona (display-name) enrichment during worker maintenance. Without it, accounts fall back to bare ids. (Not needed for login — Steam OpenID doesn't use it.) |
| `DEMO_ACCOUNT_ID`   | API     | No (unset → no demo button) | Account id highlighted as a live demo to signed-out visitors. When set, the empty landing shows a "View a live demo profile" button linking to `/player/<id>` (a public, read-only profile), and link previews for `/player/<id>` pages are personalized. Any tracked account (or any account we hold match data for) works. |
| `ADMIN_ACCOUNT_ID`  | API     | No (unset → nobody) | The one Steam account (as an account id) that may confirm or dismiss era candidates when Steam login is on, because every user shares the eras. Ignored without Steam login. |
| `DEADLOCK_API_KEY`  | Worker  | No | deadlock-api key, sent as `X-API-Key` to deadlock-api only. |
| `DEADLOCK_REQUESTS_PER_SECOND` | Worker | No (0.2: one request per 5 s) | Request ceiling. Raise it only with the deadlock-api maintainers' blessing. An invalid value stops the worker at startup. |
| `DEADLOCK_STATE_DIR` | Both   | No (`data`; `/data` in Compose) | Folder of the rate-limit stamps and the worker's heartbeat. Every process that calls deadlock-api must use the same one, or they don't share the limit. |

All are read from the environment once, when the process starts
(`crates/tracker/src/config.rs`), so changing one means restarting the service,
not rebuilding it.

### Public profiles & link previews

Reads are open, so any account the app holds data for is viewable at
`/player/<account_id>` — a read-only view with every management and write control
hidden. This is the link you share; `DEMO_ACCOUNT_ID` just points the landing
button at one such profile.

The API injects Open Graph / Twitter card tags into the SPA shell per request
(`crates/api/src/meta.rs`), so a pasted link unfurls with a real title instead of a generic
one. A `/player/<id>` link is personalized with the account's public display name
(Steam persona or bare id — never anyone's private label) and current rank;
everything else gets generic site tags, as does any lookup that misses or errors.
`DEADLOCK_BASE_URL` supplies the `og:url`; when it's unset the tag is omitted
rather than guessed.

## Run with Docker Compose (recommended)

The image is multi-stage: a Node stage builds `frontend/dist`, a Rust stage
compiles the `statlock` binary, and a slim Debian stage holds only the results. The
first build compiles every dependency and is slow; later ones reuse them from
BuildKit's cache. (BuildKit is Docker's build engine, the default since Docker 23.)
[docker-compose.yml](../docker-compose.yml) defines two services — `api` and
`worker` — sharing one named volume (`deadlock-data`) for the database. The port
is published on `127.0.0.1` only: this stack is for one machine. To serve other
people, use [the production stack](deploy-production.md), or put your own HTTPS
proxy on the same host in front of port 8000.

1. Create a `.env` next to `docker-compose.yml` for config/secrets:

   ```dotenv
   DEADLOCK_BASE_URL=https://stats.example.com   # set to require Steam login (public deploy)
   # DEADLOCK_OPEN_WRITES=1                       # instead, for a private single-user deploy (no login)
   STEAM_API_KEY=your-steam-web-api-key          # optional
   ```

   Set exactly one of `DEADLOCK_BASE_URL` or `DEADLOCK_OPEN_WRITES`. With neither,
   writes fail closed (`403`) while reads keep working.

2. Build and start both services:

   ```sh
   docker compose up --build
   ```

The app is now at `http://localhost:8000` — the SPA at `/`, the API at `/api/*`.
The worker starts once the API reports healthy.

### User, limits and logs

The processes run as the unprivileged user `statlock` (uid 10001). The entrypoint
starts as root only to give that user everything in `/data`, so a volume written
by an older image, which ran as root, needs nothing done by hand. A host folder
mounted at `/data` instead of the named volume becomes owned by uid 10001.

`docker compose run` goes through the entrypoint. `docker compose exec` does not,
and runs as root: use it to look, and `run` for commands that write files.

Each service has a memory limit (`mem_limit`), and Docker keeps at most three
10 MB log files per service.

### Database migration & persistence

The container entrypoint runs `statlock migrate "$DEADLOCK_DB"` on every
boot before starting its process. Migration is idempotent (running it again
changes nothing), and two processes may run it at once: each step is one
transaction. So:

- the **API** container creates and migrates the DB on first boot (it works
  standalone, even before the worker runs);
- the **worker** also migrates on startup (a harmless no-op re-run).

On first boot you'll see `Migrated to schema version N ...` in the logs; on later
boots, `Already at schema version N, nothing to do.` `statlock serve` itself never
migrates: it refuses to start on a database of another version. The DB lives on the
`deadlock-data` volume, so it survives `docker compose down` / `up`.

### Updating

Stop both services before the new version touches the database. A worker of the
old version must not keep writing to a migrated database, and `serve` refuses a
schema it doesn't know.

```sh
git pull
docker compose build
docker compose stop
docker compose run --rm --no-deps api statlock migrate /data/tracker.db
docker compose up -d
```

(The entrypoint migrates before the command you give it, so the command itself
reports `Already at schema version N`.) Going back to an older version after a
migration needs a copy of the database from before it.

Schema version 28 rebuilds the baseline tables. It held the database's write lock
for about 11 seconds on the development database.

### Housekeeping: compressing and reclaiming disk

Databases from older versions hold match-metadata bodies (1.2–1.6 MB each) twice,
in `matches.raw_json` and in `raw_api_responses`, and hold archived responses as
plain text. All of this is optional, and best done in the stop window above:

```sh
docker compose stop
# Compress legacy uncompressed raw_json rows (resumable).
docker compose run --rm --no-deps worker statlock ingest --db /data/tracker.db compress-raw-json
# Delete the duplicate metadata bodies from raw_api_responses.
docker compose run --rm --no-deps worker statlock ingest --db /data/tracker.db prune-archive
# Compress the archived responses that are left (resumable, deletes nothing).
docker compose run --rm --no-deps worker statlock ingest --db /data/tracker.db compress-archive
# Give the freed space back to the disk.
docker compose run --rm --no-deps worker statlock vacuum /data/tracker.db
docker compose up -d
```

`--no-deps` matters: without it, `run` would start the api first. The first three
also work on a running stack (they write in small commits), but **deleting rows
does not shrink the SQLite file**: freed pages are only reused. `vacuum` rewrites
the whole file, so it needs every other user of the database stopped, and up to
**~2× the database size** in free space while it runs.

Bare metal: stop the server and the worker daemon, then

```sh
statlock ingest --db data/tracker.db compress-raw-json
statlock ingest --db data/tracker.db prune-archive
statlock ingest --db data/tracker.db compress-archive
statlock vacuum data/tracker.db
```

Once done, there is nothing left for them to do: new data is stored compressed
and only once.

### Running the worker alongside the API

The `worker` service runs the ingestion daemon continuously:

```
statlock ingest --db /data/tracker.db run-daemon
```

It points at the **same** `/data/tracker.db` on the shared volume via `--db`
(the worker's CLI contract — it does not read `DEADLOCK_DB`). To register your
account so there's something to ingest, run a one-off against the running stack:

```sh
docker compose run --rm worker statlock ingest --db /data/tracker.db \
  add-account <account-id-or-SteamID64-or-profile-url> --self
```

### Management UI (optional)

The management screens (Accounts importer, Era manager) are hidden in the frontend
unless it's **built** with `VITE_OWNER=true` — a nav convenience. The runtime gate is
Steam login (`DEADLOCK_BASE_URL`): with auth on, the writes those screens make
require a logged-in session, and the Era manager also needs the account in
`ADMIN_ACCOUNT_ID`; with auth off they're open only when
`DEADLOCK_OPEN_WRITES=1` (otherwise every write is `403`).

With Steam login on, the app shows the screens to signed-in users and ignores the
flag.

```sh
docker compose build --build-arg VITE_OWNER=true
docker compose up -d
```

See [frontend/.env.example](../frontend/.env.example) for the frontend-side flag.

## Run without Docker (bare metal)

```sh
# 1. Build the frontend (the server reads frontend/dist/).
npm --prefix frontend ci
npm --prefix frontend run build

# 2. Build the binary, put it on the PATH, and migrate the DB.
cargo install --locked --path crates/cli
statlock migrate data/tracker.db                   # DEADLOCK_DB default is data/tracker.db

# 3. Serve the API + SPA on one origin, from the repository folder: frontend/dist
#    and db/seeds/item_notes.json are found relative to it. Set DEADLOCK_BASE_URL or
#    DEADLOCK_OPEN_WRITES=1 in this process's environment first, or every
#    write returns 403 (see the table above).
statlock serve --host 127.0.0.1 --port 8000      # 0.0.0.0 only with Steam login on

# 4. In a second process, run the worker against the same DB.
statlock ingest --db data/tracker.db run-daemon
```

To update: stop both, `git pull`, repeat steps 1 and 2, start both.
