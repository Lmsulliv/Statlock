//! The item page: what an item does, who buys it, and the player's own use of it.

use serde_json::Value;

use crate::scope::Scope;
use crate::{Ctx, Result};

pub fn item_page(_ctx: &Ctx<'_>, _scope: &Scope, _item_id: i64) -> Result<Option<Value>> {
    todo!()
}

pub fn item_use(_ctx: &Ctx<'_>, _scope: &Scope, _item_id: i64) -> Result<Option<Value>> {
    todo!()
}
