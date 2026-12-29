//! Recurring players: from co-occurrence counts, keep the players you've shared
//! enough matches with and split them into teammates and opponents.

/// A player must share at least this many of your matches to be listed. Deliberately
/// below the verdict floor: a 3-4 game co-player IS listed but still reads "not enough
/// data", so who is recurring and who earns a verdict stay separate questions.
pub const MIN_CO_OCCURRENCE: i64 = 3;

/// Games shared with one other player on one side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoPlayer {
    pub account_id: i64,
    /// True for games you played WITH them, false for games AGAINST them.
    pub same_team: bool,
    pub games: i64,
    /// YOUR wins in those games.
    pub wins: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recurring {
    pub teammates: Vec<CoPlayer>,
    pub opponents: Vec<CoPlayer>,
}

/// Split co-occurrence counts, most shared games first (ties by account id). The same
/// account can be on both sides, and is judged separately on each.
pub fn split_recurring(rows: Vec<CoPlayer>, min_co_occurrence: i64) -> Recurring {
    let mut kept: Vec<CoPlayer> = rows.into_iter().filter(|r| r.games >= min_co_occurrence).collect();
    kept.sort_by_key(|r| (-r.games, r.account_id));
    let (teammates, opponents) = kept.into_iter().partition(|r| r.same_team);
    Recurring { teammates, opponents }
}
