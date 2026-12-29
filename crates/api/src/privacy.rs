//! Profile privacy: the one decision every read about an account passes through.
//!
//! The user whose Steam login IS an account may make it private. Everyone else then gets
//! the same answer from every read about it. `app` calls this for each route that takes an
//! account and `meta` for link previews; a test walks the routes to prove none skips it.

use crate::queries::accounts::private_owner_user_id;
use crate::{Ctx, Result};

/// What every refused read says. The web app compares against this exact text
/// (frontend/src/api/client.ts), so change both together.
pub const NOT_AVAILABLE: &str = "This profile isn't available.";

/// Whether the account is private and the viewer is not its verified owner. Never with
/// login off: there is then no owner to verify, and only one person to hide it from.
pub fn is_hidden(ctx: &Ctx<'_>, account_id: Option<i64>, viewer_user_id: Option<i64>) -> Result<bool> {
    let Some(account_id) = account_id.filter(|_| ctx.config.auth_enabled()) else { return Ok(false) };
    let owner = private_owner_user_id(ctx.conn, account_id)?;
    Ok(owner.is_some() && owner != viewer_user_id)
}
