"""Profile privacy: the one decision every account-scoped read passes through.

A verified owner (the user whose Steam login IS the account) may make their
profile private. While it is, everyone else gets the same not-available result
for every read scoped to that account. The callers that reach `is_hidden`:

- api.app.get_scope              -- every endpoint that takes the scope params
- api.app.get_visible_account_id -- the account-path endpoints (profile,
                                    coverage, progress, refresh)
- api.app.get_population_scope   -- the public item page and /api/ranks: a hidden account is
                                    dropped, not refused, so the answer equals "no account"
- api.meta._player_block         -- /player/{id} link-preview tags
- api.app.auth_me                -- hides a private DEMO_ACCOUNT_ID

tests/test_profile_privacy.py walks the routes to prove no account-taking GET
skips the first three.
"""
import sqlite3

from api import queries
from api.config import auth_enabled

# The one body every hidden read returns (as a 404 detail). The frontend matches
# on it, so it is a contract: keep frontend/src/api/client.ts in step.
NOT_AVAILABLE = "This profile isn't available."


def is_hidden(conn: sqlite3.Connection, account_id: int | None,
              viewer_user_id: int | None) -> bool:
    """True when account_id is private and the viewer is not its verified owner.

    Always False with auth off: single-user mode has no login, so there is no
    owner to verify and nothing to hide from the single operator."""
    if account_id is None or not auth_enabled():
        return False
    owner = queries.private_owner_user_id(conn, account_id)
    return owner is not None and owner != viewer_user_id
