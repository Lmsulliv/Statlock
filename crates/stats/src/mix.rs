//! Baselines matched to the player's own mix (docs/data-model.md, "Matching the player's
//! mix"). A plain average over the field weighs heroes by how often the FIELD plays them,
//! so a player who mostly plays one hero is compared with other people's hero choice.
//! Here each of the player's games is compared with the same kind of game instead.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Serialize;

use crate::num::fsum;
use crate::{BASELINE_FLOOR, VerdictReason};

/// The fewest equal players a baseline may be worth. Between a sixth and a third of the
/// spread in these metrics lies between players, not between one player's games. At a
/// third, 10 players leave the baseline about as uncertain as 30 unrelated games, which is
/// what `BASELINE_FLOOR` asks for. It also means that no single player can hold more than
/// 32% of it, nor two of them more than 22% each.
pub const PLAYER_FLOOR: i64 = 10;

/// The API's account id for players who hide who they are. It says nothing about which of
/// their games belong together, so each counts as a player of its own.
const ANONYMOUS: i64 = 0;

/// Float rounding must not push a size that is exactly a whole number below it.
const ROUNDING: f64 = 1e-6;

/// A kind of game: a hero, or a hero against an enemy hero, in one era. An era of None is a
/// match from before the first one, and 0 is a stored all-time row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Cell<G> {
    pub group: G,
    pub era_id: Option<i64>,
}

/// The size of a population baseline.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct BaselineSize {
    pub games: i64,
    /// How many equal players it is worth, or None when the source doesn't say.
    pub players: Option<i64>,
}

impl From<i64> for BaselineSize {
    fn from(games: i64) -> Self {
        BaselineSize { games, players: None }
    }
}

impl BaselineSize {
    /// Why this baseline is too small to judge anyone by. None as well without any games:
    /// that is no baseline, not a thin one.
    pub fn thin_reason(self) -> Option<VerdictReason> {
        if self.games <= 0 {
            None
        } else if self.games < BASELINE_FLOOR {
            Some(VerdictReason::ThinBaseline)
        } else {
            self.players.filter(|players| *players < PLAYER_FLOOR).map(|_| VerdictReason::FewPlayers)
        }
    }

    pub fn is_solid(self) -> bool {
        self.games > 0 && self.thin_reason().is_none()
    }
}

/// The field's games in one cell.
#[derive(Debug, Clone, Copy)]
pub struct FieldGames<'a> {
    pub games: i64,
    /// Who played them, as (account, games).
    pub players: Option<&'a [(i64, i64)]>,
}

impl FieldGames<'_> {
    fn is_solid(&self) -> bool {
        let players = self.players.map(|players| equal_players([(players, 1.0)]));
        BaselineSize { games: self.games, players }.is_solid()
    }
}

/// The weight each cell of the field gets, so that together they mirror the player's games.
#[derive(Debug, Clone, PartialEq)]
pub struct Mix<G> {
    /// Adding up to 1.
    weights: Vec<(Cell<G>, f64)>,
    pub size: BaselineSize,
}

impl<G: Copy + Ord> Mix<G> {
    /// `mine` is how many of the player's games fall in each cell.
    ///
    /// - A game is compared with the field's games of its own cell when those are solid
    ///   (`BaselineSize::is_solid`), and otherwise with its group's games in every era.
    /// - A group the field never played has nothing to compare with. It takes no part, and
    ///   the caller must leave its games out of the player's side too (`covers`).
    ///
    /// None when that leaves nothing.
    pub fn new(mine: &BTreeMap<Cell<G>, i64>, field: &BTreeMap<Cell<G>, FieldGames<'_>>) -> Option<Self> {
        let mut weights: BTreeMap<Cell<G>, f64> = BTreeMap::new();
        for group in mine.keys().map(|cell| cell.group).collect::<BTreeSet<_>>() {
            let in_group: Vec<_> = of_group(field, group).filter(|(_, field)| field.games > 0).collect();
            let field_games: i64 = in_group.iter().map(|(_, field)| field.games).sum();
            let mut unmatched = 0;
            for (cell, games) in of_group(mine, group).filter(|_| field_games > 0) {
                if field.get(cell).is_some_and(FieldGames::is_solid) {
                    *weights.entry(*cell).or_default() += *games as f64;
                } else {
                    unmatched += games;
                }
            }
            for (cell, field) in in_group.into_iter().filter(|_| unmatched > 0) {
                *weights.entry(*cell).or_default() += unmatched as f64 * field.games as f64 / field_games as f64;
            }
        }
        let total = fsum(weights.values().copied());
        if total <= 0.0 {
            return None;
        }
        let weights: Vec<_> = weights.into_iter().map(|(cell, weight)| (cell, weight / total)).collect();
        let size = size(&weights, field);
        Some(Mix { weights, size })
    }

    /// Whether the group has a baseline, and so belongs in the comparison.
    pub fn covers(&self, group: G) -> bool {
        self.weights.iter().any(|(cell, _)| cell.group == group)
    }

    /// The baseline: the field's average in each cell, by weight.
    pub fn mean(&self, average_in: impl Fn(&Cell<G>) -> f64) -> f64 {
        fsum(self.weights.iter().map(|(cell, weight)| weight * average_in(cell)))
    }
}

fn of_group<G: Copy + Ord, T>(cells: &BTreeMap<Cell<G>, T>, group: G) -> impl Iterator<Item = (&Cell<G>, &T)> {
    cells.range(Cell { group, era_id: None }..).take_while(move |(cell, _)| cell.group == group)
}

/// What a weighted baseline is worth: the number of equally weighted games (Kish's
/// effective sample size), and of equal players, that would leave it as uncertain.
///
/// An average over cells has variance spread² * sum(weight² / games). A plain average over
/// n games has spread² / n, so n = 1 / sum(weight² / games). It equals the plain count when
/// the player's mix is the field's, and falls when much weight rests on few games.
fn size<G: Copy + Ord>(weights: &[(Cell<G>, f64)], field: &BTreeMap<Cell<G>, FieldGames<'_>>) -> BaselineSize {
    let variance = fsum(weights.iter().map(|(cell, weight)| weight * weight / field[cell].games as f64));
    let players: Option<Vec<_>> = weights.iter().map(|(cell, weight)| Some((field[cell].players?, *weight))).collect();
    BaselineSize { games: (1.0 / variance + ROUNDING) as i64, players: players.map(equal_players) }
}

/// The same for players: 1 / sum(share²), over each player's share of the weight.
fn equal_players<'a>(cells: impl IntoIterator<Item = (&'a [(i64, i64)], f64)>) -> i64 {
    let mut shares: HashMap<i64, f64> = HashMap::new();
    let mut anonymous = 0.0;
    for (players, weight) in cells {
        let games: i64 = players.iter().map(|(_, games)| games).sum();
        for (account, played) in players {
            let per_game = weight / games as f64;
            if *account == ANONYMOUS {
                anonymous += *played as f64 * per_game * per_game;
            } else {
                *shares.entry(*account).or_default() += *played as f64 * per_game;
            }
        }
    }
    let concentration = anonymous + fsum(shares.values().map(|share| share * share));
    if concentration > 0.0 { (1.0 / concentration + ROUNDING) as i64 } else { 0 }
}
