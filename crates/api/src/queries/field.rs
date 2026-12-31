//! The population side of a comparison, cell by cell, so that `stats::mix` can weigh it by
//! the player's own games.

use std::collections::BTreeMap;

use stats::mix::{BaselineSize, Cell, FieldGames, Mix};

/// A hero in one era.
pub type HeroCell = Cell<i64>;

/// The field's games on one hero in one era.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FieldCell<T> {
    /// Who played them, as (account, games).
    pub players: Vec<(i64, i64)>,
    pub data: T,
}

impl<T> FieldCell<T> {
    pub fn games(&self) -> i64 {
        self.players.iter().map(|(_, games)| games).sum()
    }
}

/// How many games fall in each cell.
pub fn count_cells<G: Copy + Ord>(cells: impl IntoIterator<Item = Cell<G>>) -> BTreeMap<Cell<G>, i64> {
    let mut counts = BTreeMap::new();
    for cell in cells {
        *counts.entry(cell).or_default() += 1;
    }
    counts
}

/// A sum over the player-games where a value is known.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MetricSum {
    pub total: f64,
    pub games: i64,
}

impl MetricSum {
    /// None when nobody has the value.
    pub fn mean(self) -> Option<f64> {
        (self.games > 0).then_some(self.total / self.games as f64)
    }
}

/// A baseline worked out for exactly the player's games.
#[derive(Debug, Clone, PartialEq)]
pub struct Matched {
    pub mean: f64,
    pub size: BaselineSize,
    mix: Mix<i64>,
}

impl Matched {
    /// Whether the hero has a baseline. A game on any other must be left out of the player's
    /// side as well.
    pub fn covers(&self, hero_id: i64) -> bool {
        self.mix.covers(hero_id)
    }
}

/// Everyone else's sums per hero and era, for every hero they played. Which games to compare
/// with is the reader's choice, so one loaded baseline serves every selection.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MetricBaseline {
    /// Each cell's sums are in the order of the metric table.
    pub cells: BTreeMap<HeroCell, FieldCell<Vec<MetricSum>>>,
}

impl MetricBaseline {
    /// One metric, by its place in the table.
    pub fn metric(&self, metric: usize) -> MetricField<'_> {
        let games = self.cells.iter().map(|(cell, field)| {
            (*cell, FieldGames { games: field.data[metric].games, players: Some(&field.players) })
        });
        MetricField { baseline: self, metric, games: games.collect() }
    }
}

pub struct MetricField<'a> {
    baseline: &'a MetricBaseline,
    metric: usize,
    games: BTreeMap<HeroCell, FieldGames<'a>>,
}

impl MetricField<'_> {
    /// The baseline for a player with these games. None when the field has none of their
    /// heroes.
    pub fn matched(&self, mine: &BTreeMap<HeroCell, i64>) -> Option<Matched> {
        let mix = Mix::new(mine, &self.games)?;
        let mean = mix.mean(|cell| {
            let sum = self.baseline.cells[cell].data[self.metric];
            sum.total / sum.games as f64
        });
        Some(Matched { mean, size: mix.size, mix })
    }
}
