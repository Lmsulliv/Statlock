//! Win rate by position in a session and by loss streak.

use serde_json::Value;

use crate::scope::Scope;
use crate::{Ctx, Result};

pub fn tilt(_ctx: &Ctx<'_>, _scope: &Scope) -> Result<Value> {
    todo!()
}
