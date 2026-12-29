# Deadlock Stat Tracker

A personal Deadlock statistics web app: ingests match data from
deadlock-api.com into SQLite, computes statistically honest performance
analytics (Wilson intervals, Bayesian shrinkage vs. global baselines),
and serves them through a Rust backend (axum) and React frontend.

## Authoritative documents

The full design lives in three spec docs. Read the relevant one before
working on its layer; when code and spec disagree, flag it instead of
silently picking one:

- docs/data-model.md         (schema, views, statistics formulas)
- docs/ingestion-spec.md     (worker loops, rate limiting, failure handling)
- docs/presentation-spec.md  (screens, API contracts, presentation rules)
- docs/api-findings.md       (verified facts about the live API; trumps
  assumptions in the other docs)

## Stack

- Rust (edition 2024) for everything outside frontend/: axum for HTTP, rusqlite
  for SQLite (plain SQL; no ORM). New backend code, scripts and spikes are Rust.
- One Cargo workspace in crates/, each crate depending only on those before it:
  - `tracker`: database, migrations, config, rate-limited HTTP client, assets
  - `stats`: pure statistics; no database, no network
  - `ingest`: the worker (discovery, drain, maintenance)
  - `api`: `queries` (SQL) -> `service` (assembly) -> `app` (HTTP)
  - `cli`: the `statlock` binary (`serve`, `ingest`, `stats`, `migrate`,
    `refresh-assets`)
- `cargo test --workspace` for all backend tests. Each crate has one test binary,
  crates/*/tests/suite/. `cargo fmt` and `cargo clippy --workspace --all-targets`
  must be clean.
- Database migrations stay plain SQL in db/, compiled into the binary; add new
  ones to `STEPS` in crates/tracker/src/migrate.rs.
- React + Vite frontend in frontend/ (Phase 5 only)
- New crates (runtime dependencies) require asking first. Dev-only dependencies
  (testing, linting, type checking) may be proposed freely but still
  need approval before installing.

## Hard rules

1. Statistics math (Wilson, shrinkage, verdicts) lives ONLY in
   crates/stats and is imported everywhere else. The frontend never computes
   statistics; it renders what the API returns.
2. All API responses from deadlock-api get archived raw before any
   parsing, into `raw_api_responses`. ONE deliberate exception (see
   docs/ingestion-spec.md): a successful (200) match-metadata response is
   archived by `matches.raw_json` alone — that column IS its raw archive,
   stored zlib-compressed via `tracker::rawstore`, so the body isn't
   duplicated. A metadata 200 that fails to parse (never reaches `matches`)
   and every non-200 / every other endpoint still archive into
   `raw_api_responses`. Read `matches.raw_json` only through
   `tracker::rawstore` (it transparently decompresses legacy uncompressed
   rows too).
3. Never exceed 1 request per 5 seconds to deadlock-api, including
   during development and tests. Tests must mock HTTP (`tracker::testing::FakeClient`);
   no test may hit the live API.
4. One match = one database transaction. Never `unwrap` or `panic!` in code that
   serves a request or drains a match; return the crate's `Error`.
5. Distinguish failure kinds per the ingestion spec: 429s and network
   errors never increment a match's attempt counter.
6. Don't invent fields. If a deadlock-api response field isn't recorded
   in docs/api-findings.md, verify it and record it there first.

## Working style

- I'm a software engineering student learning alongside this project.
  After each meaningful chunk, add a short "why it's built this way"
  note in the PR-style summary. Flag any concept a student might not
  have seen (e.g. token bucket, idempotency) with a one-line definition.
- Test-first: each phase's acceptance scenarios (listed in the specs)
  become Rust tests before implementation.
- Prefer boring, readable code over clever code. Small functions,
  descriptive names, comments only where the why isn't obvious.
- Stop at phase boundaries. Never start the next phase's work without
  being asked.