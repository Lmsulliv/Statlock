//! The heroes an account plays, and its record on each.

use serde_json::Value;

use crate::scope::Scope;
use crate::{Ctx, Result};

pub fn played_heroes(_ctx: &Ctx<'_>, _scope: &Scope) -> Result<Value> {
    todo!()
}

pub fn hero_records(_ctx: &Ctx<'_>, _scope: &Scope) -> Result<Value> {
    todo!()
}
