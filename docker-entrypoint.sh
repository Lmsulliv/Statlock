#!/bin/sh
set -e

# Started as root: hand /data to the app's user, then start again as that user.
# Volumes written by older images are owned by root, and so are files that
# Litestream or a restore creates.
if [ "$(id -u)" = 0 ]; then
    # A failure is only a warning: files can vanish while the other services run, and
    # a volume that can't be written stops the migration below with a clear error.
    find /data ! -user statlock -exec chown statlock:statlock {} + ||
        echo "warning: could not change the owner of everything in /data" >&2
    exec setpriv --reuid=statlock --regid=statlock --init-groups "$0" "$@"
fi

# Apply any pending schema steps before serving. Migrating is
# idempotent and safe to run on every boot, so the API container works
# standalone (no separate migrate step) and the worker container's re-run is a
# harmless no-op. Both share the same DB file on the mounted volume.
statlock migrate "${DEADLOCK_DB:-/data/tracker.db}"

# Hand off (PID 1) to the container's command: `statlock serve` for the API, or
# the worker command from docker-compose.yml.
exec "$@"
