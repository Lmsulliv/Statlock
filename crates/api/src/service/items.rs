//! Items on one hero: the player's record and purchase timing.

use serde::Serialize;

use super::common::StatFields;
use crate::scope::Scope;
use crate::{Ctx, Result};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemRow {
    pub item_id: i64,
    pub item_name: String,
    pub item_image_url: Option<String>,
    pub games: i64,
    pub wins: i64,
    pub avg_purchase_s: Option<f64>,
    pub global_avg_purchase_s: Option<f64>,
    pub purchase_timing_delta_s: Option<f64>,
    #[serde(flatten)]
    pub stats: StatFields,
}

pub fn items(_ctx: &Ctx<'_>, _scope: &Scope, _hero_id: i64) -> Result<Vec<ItemRow>> {
    todo!()
}

pub fn popular_items(_ctx: &Ctx<'_>, _scope: &Scope, _hero_id: i64) -> Result<serde_json::Value> {
    todo!()
}

pub fn item_list(_ctx: &Ctx<'_>) -> Result<serde_json::Value> {
    todo!()
}
