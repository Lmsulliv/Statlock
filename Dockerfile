# syntax=docker/dockerfile:1

# --- Stage 1: build the React/Vite frontend -------------------------------
FROM node:22-alpine AS frontend
WORKDIR /app/frontend

# Management UI is a build-time flag (nav convenience only; the real gate is the
# API's Steam login under DEADLOCK_BASE_URL). Off by default; enable with
# `docker build --build-arg VITE_OWNER=true ...`.
ARG VITE_OWNER=""
ENV VITE_OWNER=$VITE_OWNER

# Install from the lockfile first so this layer caches when only source changes.
# `npm ci` is reproducible and needs the committed package-lock.json.
COPY frontend/package.json frontend/package-lock.json ./
RUN npm ci

COPY frontend/ ./
RUN npm run build   # tsc && vite build -> /app/frontend/dist

# --- Stage 2: build the Rust binary ----------------------------------------
FROM rust:1-slim-trixie AS backend
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY crates/ ./crates/
# The schema and migrations are compiled into the binary.
COPY db/ ./db/
# The cache mounts keep downloaded crates and compiled dependencies between builds,
# so a source change recompiles only this workspace. A mount is not part of the
# image, hence the copy out of it.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/app/target \
    cargo build --release --locked -p statlock \
    && cp target/release/statlock /usr/local/bin/statlock

# --- Stage 3: runtime with the binary + the built SPA ----------------------
# No ca-certificates package: the trusted roots are compiled into the binary
# (webpki-roots), so updating them means rebuilding the image.
FROM debian:trixie-slim
# The app runs as this user. /data is created with its ownership so that a new
# volume starts out writable.
RUN useradd --system --user-group --uid 10001 --home-dir /app statlock \
    && mkdir /data && chown statlock:statlock /data
WORKDIR /app
# Default DB path; the entrypoint migrates this on boot and a volume mounted at
# /data persists it. Overridable at run time (see docs/deploy.md).
ENV DEADLOCK_DB=/data/tracker.db

COPY --from=backend /usr/local/bin/statlock /usr/local/bin/statlock
# The server reads these two relative to the working directory.
COPY db/seeds/item_notes.json ./db/seeds/item_notes.json
COPY --from=frontend /app/frontend/dist ./frontend/dist

COPY docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
RUN chmod +x /usr/local/bin/docker-entrypoint.sh

EXPOSE 8000
# The entrypoint drops from root to the statlock user, migrates the DB, then execs
# whatever command is given. Default is the API; the worker overrides the command
# (see docker-compose.yml). There is no USER line: the entrypoint needs root first,
# to take over volumes written by older images, which ran as root.
ENTRYPOINT ["docker-entrypoint.sh"]
CMD ["statlock", "serve", "--host", "0.0.0.0", "--port", "8000"]
