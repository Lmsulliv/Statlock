//! Reading one match's archived metadata: the roster and the kill feed.
//!
//! These come from the archive because deaths name players by slot. Every field may be
//! missing, so a sparse payload gives empty lists and unknown values, never an error.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::Value;
use tracker::modes::reports;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RosterPlayer {
    pub player_slot: Option<i64>,
    pub account_id: Option<i64>,
    pub hero_id: Option<i64>,
    pub team: Option<i64>,
    /// The payload's number. The API gives no lane names, so there are none here.
    pub lane: Option<i64>,
    pub kills: Option<i64>,
    pub deaths: Option<i64>,
    pub assists: Option<i64>,
    pub net_worth: Option<i64>,
    pub last_hits: Option<i64>,
    /// None when the match's mode doesn't report denies.
    pub denies: Option<i64>,
    pub won: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Death {
    pub game_time_s: Option<i64>,
    pub victim_slot: Option<i64>,
    pub victim_hero_id: Option<i64>,
    pub victim_team: Option<i64>,
    /// A slot no player has means a tower or creep kill; the hero is then unknown.
    pub killer_slot: Option<i64>,
    pub killer_hero_id: Option<i64>,
    pub killer_team: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Detail {
    pub players: Vec<RosterPlayer>,
    pub deaths: Vec<Death>,
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn raw_players(meta: &Value) -> &[Value] {
    list(&meta["match_info"]["players"])
}

/// The stored form of a mode, which the API sends as a number.
fn mode_text(mode: &Value) -> Option<String> {
    match mode {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

pub fn parse_players(meta: &Value) -> Vec<RosterPlayer> {
    let info = &meta["match_info"];
    let winning_team = info["winning_team"].as_i64();
    let denies_reported = reports(mode_text(&info["game_mode"]).as_deref(), "denies");
    raw_players(meta)
        .iter()
        .map(|player| {
            let field = |name: &str| player[name].as_i64();
            let team = field("team");
            RosterPlayer {
                player_slot: field("player_slot"),
                account_id: field("account_id"),
                hero_id: field("hero_id"),
                team,
                lane: field("assigned_lane"),
                kills: field("kills"),
                deaths: field("deaths"),
                assists: field("assists"),
                net_worth: field("net_worth"),
                last_hits: field("last_hits"),
                denies: field("denies").filter(|_| denies_reported),
                won: team.map(|team| Some(team) == winning_team),
            }
        })
        .collect()
}

/// Every death of the match in game order; one without a time comes last. A player's
/// `death_details` lists that player's own deaths.
pub fn parse_deaths(meta: &Value) -> Vec<Death> {
    let players = raw_players(meta);
    let by_slot: HashMap<i64, &Value> =
        players.iter().filter_map(|player| Some((player["player_slot"].as_i64()?, player))).collect();
    let mut deaths: Vec<Death> = players
        .iter()
        .flat_map(|victim| list(&victim["death_details"]).iter().map(move |death| (victim, death)))
        .map(|(victim, death)| {
            let killer_slot = death["killer_player_slot"].as_i64();
            let killer = killer_slot.and_then(|slot| by_slot.get(&slot));
            Death {
                game_time_s: death["game_time_s"].as_i64(),
                victim_slot: victim["player_slot"].as_i64(),
                victim_hero_id: victim["hero_id"].as_i64(),
                victim_team: victim["team"].as_i64(),
                killer_slot,
                killer_hero_id: killer.and_then(|player| player["hero_id"].as_i64()),
                killer_team: killer.and_then(|player| player["team"].as_i64()),
            }
        })
        .collect();
    deaths.sort_by_key(|death| (death.game_time_s.is_none(), death.game_time_s));
    deaths
}

pub fn parse_detail(meta: &Value) -> Detail {
    Detail { players: parse_players(meta), deaths: parse_deaths(meta) }
}
