//! One match, ready to display.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::Value;

use crate::match_detail::{Death, Detail, RosterPlayer, parse_detail};
use crate::queries::overview::{self as rows, AbilityEventRow, MatchCore, PurchaseRow};
use crate::{Ctx, Error, Result, queries};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MatchPlayer {
    #[serde(flatten)]
    pub player: RosterPlayer,
    pub hero_name: String,
    pub image_url: Option<String>,
    pub display_name: String,
    pub is_you: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MatchDeath {
    #[serde(flatten)]
    pub death: Death,
    pub killer_hero_name: Option<String>,
    pub killer_image_url: Option<String>,
    pub victim_hero_name: String,
    pub victim_image_url: Option<String>,
    pub killer_is_you: bool,
    pub victim_is_you: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Purchase {
    #[serde(flatten)]
    pub row: PurchaseRow,
    pub item_name: String,
    pub item_image_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AbilityPoint {
    #[serde(flatten)]
    pub row: AbilityEventRow,
    pub ability_name: String,
    pub ability_type: Option<String>,
    pub image_url: Option<String>,
}

/// Kills between you and one enemy. Raw counts: there is no baseline, so no verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Trade {
    pub player_slot: Option<i64>,
    pub account_id: Option<i64>,
    pub display_name: String,
    pub hero_id: Option<i64>,
    pub hero_name: String,
    pub image_url: Option<String>,
    pub team: Option<i64>,
    pub kills_by_them_on_you: i64,
    pub kills_by_you_on_them: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MatchDetail {
    #[serde(flatten)]
    pub core: MatchCore,
    /// Whose side the match is shown from.
    pub account_id: Option<i64>,
    pub players: Vec<MatchPlayer>,
    pub purchases: Vec<Purchase>,
    pub abilities: Vec<AbilityPoint>,
    pub deaths: Vec<MatchDeath>,
    pub trades: Vec<Trade>,
}

/// A hero's name, its id when the assets don't have it, or "Unknown" without an id.
pub fn hero_name(names: &HashMap<i64, String>, hero_id: Option<i64>) -> String {
    hero_id.map_or_else(|| "Unknown".into(), |id| queries::name_or_id(names, id))
}

/// Hero names and images, looked up together.
struct Heroes {
    names: HashMap<i64, String>,
    images: HashMap<i64, Option<String>>,
}

impl Heroes {
    fn image(&self, hero_id: Option<i64>) -> Option<String> {
        self.images.get(&hero_id?).cloned().flatten()
    }
}

/// One match, or None if we don't have it. `account_id` picks whose side it is shown
/// from, by default the viewer's own account. Names resolve for the viewer (`user_id`),
/// so a visitor who isn't logged in never sees anyone's private labels.
pub fn match_detail(
    ctx: &Ctx<'_>,
    match_id: i64,
    account_id: Option<i64>,
    user_id: Option<i64>,
) -> Result<Option<MatchDetail>> {
    let Some((core, raw_json)) = rows::match_core(ctx.conn, match_id)? else { return Ok(None) };
    let meta = match raw_json.filter(|text| !text.is_empty()) {
        Some(text) => serde_json::from_str(&text)
            .map_err(|e| Error::Internal(format!("match {match_id}: raw_json is not JSON: {e}")))?,
        None => Value::Null,
    };
    let Detail { players: roster, deaths } = parse_detail(&meta);
    let you = match (account_id, user_id) {
        (Some(account_id), _) => Some(account_id),
        (None, Some(user_id)) => queries::resolve_self_account_id(ctx.conn, user_id)?,
        (None, None) => None,
    };
    let your_slot = roster.iter().find(|p| is_you(p.account_id, you)).and_then(|p| p.player_slot);

    let heroes = Heroes { names: queries::hero_names(ctx.conn)?, images: queries::hero_images(ctx.conn)? };
    let deaths = deaths.into_iter().map(|death| describe_death(death, &roster, &heroes, you)).collect();
    let players = describe_players(ctx, roster, &heroes, you, user_id)?;
    let (purchases, abilities, trades) = match your_slot {
        Some(slot) => (
            purchases(ctx, match_id, slot)?,
            ability_points(ctx, match_id, slot)?,
            trades(ctx, match_id, slot, &players)?,
        ),
        None => Default::default(),
    };
    Ok(Some(MatchDetail { core, account_id: you, players, purchases, abilities, deaths, trades }))
}

/// An unknown account is never you, also when we don't know who you are.
fn is_you(account_id: Option<i64>, you: Option<i64>) -> bool {
    account_id.is_some() && account_id == you
}

fn describe_players(
    ctx: &Ctx<'_>,
    roster: Vec<RosterPlayer>,
    heroes: &Heroes,
    you: Option<i64>,
    user_id: Option<i64>,
) -> Result<Vec<MatchPlayer>> {
    let ids: Vec<i64> = roster.iter().filter_map(|player| player.account_id).collect();
    let names = queries::resolve_names(ctx.conn, &ids, user_id)?;
    Ok(roster
        .into_iter()
        .map(|player| MatchPlayer {
            hero_name: hero_name(&heroes.names, player.hero_id),
            image_url: heroes.image(player.hero_id),
            display_name: player.account_id.map_or_else(|| "Unknown".into(), |id| queries::name_or_id(&names, id)),
            is_you: is_you(player.account_id, you),
            player,
        })
        .collect())
}

fn describe_death(death: Death, roster: &[RosterPlayer], heroes: &Heroes, you: Option<i64>) -> MatchDeath {
    let slot_is_you = |slot: Option<i64>| {
        let player = roster.iter().find(|player| slot.is_some() && player.player_slot == slot);
        is_you(player.and_then(|player| player.account_id), you)
    };
    MatchDeath {
        killer_hero_name: death.killer_hero_id.and_then(|id| heroes.names.get(&id).cloned()),
        killer_image_url: heroes.image(death.killer_hero_id),
        victim_hero_name: hero_name(&heroes.names, death.victim_hero_id),
        victim_image_url: heroes.image(death.victim_hero_id),
        killer_is_you: slot_is_you(death.killer_slot),
        victim_is_you: slot_is_you(death.victim_slot),
        death,
    }
}

fn purchases(ctx: &Ctx<'_>, match_id: i64, slot: i64) -> Result<Vec<Purchase>> {
    let names = queries::item_names(ctx.conn)?;
    let images = queries::item_images(ctx.conn)?;
    Ok(rows::match_purchases(ctx.conn, match_id, slot)?
        .into_iter()
        .map(|row| Purchase {
            item_name: queries::name_or_id(&names, row.item_id),
            item_image_url: images.get(&row.item_id).cloned().flatten(),
            row,
        })
        .collect())
}

/// Your skill order as it happened. The Heroes tab is where it is compared.
fn ability_points(ctx: &Ctx<'_>, match_id: i64, slot: i64) -> Result<Vec<AbilityPoint>> {
    let mut assets = queries::ability_assets(ctx.conn)?;
    Ok(rows::match_ability_events(ctx.conn, match_id, slot)?
        .into_iter()
        .map(|row| {
            // Several points go into one ability, so its asset is copied, not taken.
            let asset = assets.entry(row.ability_id).or_default().clone();
            AbilityPoint {
                ability_name: asset.name.filter(|name| !name.is_empty()).unwrap_or_else(|| row.ability_id.to_string()),
                ability_type: asset.ability_type,
                image_url: asset.image_url,
                row,
            }
        })
        .collect())
}

/// Counted by slot, so an anonymized opponent still has their own row. Only enemies:
/// teammates can't kill each other.
fn trades(ctx: &Ctx<'_>, match_id: i64, your_slot: i64, players: &[MatchPlayer]) -> Result<Vec<Trade>> {
    let kills = rows::match_kill_trades(ctx.conn, match_id)?;
    let count = |killer: Option<i64>, victim: Option<i64>| {
        victim.and_then(|victim| kills.get(&(killer, victim))).copied().unwrap_or(0)
    };
    let you = Some(your_slot);
    let your_team = players.iter().find(|p| p.player.player_slot == you).and_then(|p| p.player.team);
    let mut trades: Vec<Trade> = players
        .iter()
        .filter(|p| p.player.team != your_team)
        .map(|p| {
            let slot = p.player.player_slot;
            Trade {
                player_slot: slot,
                account_id: p.player.account_id,
                display_name: p.display_name.clone(),
                hero_id: p.player.hero_id,
                hero_name: p.hero_name.clone(),
                image_url: p.image_url.clone(),
                team: p.player.team,
                kills_by_them_on_you: slot.map_or(0, |_| count(slot, you)),
                kills_by_you_on_them: count(you, slot),
            }
        })
        .collect();
    trades.sort_by_key(|trade| trade.player_slot);
    Ok(trades)
}
