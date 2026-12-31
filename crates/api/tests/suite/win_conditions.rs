//! "What wins your games": lane-end conditions that split my matches, against the live
//! field baseline.

use api::scope::Scope;
use api::service::improvement::{WinCondition, improvement, win_conditions};
use stats::num::round_to;
use stats::{Z_CLEAR, wilson_interval};

use crate::habits::{FIELD, HAZE as HERO, IVY as HERO_B, ME, SmallWorld};
use crate::world::json;

// The field's values, and one on each side of them.
const BASE_NW: i64 = 4000;
const BASE_LH: i64 = 50;
const HI_NW: i64 = 5000;
const LO_NW: i64 = 3000;
const HI_LH: i64 = 60;
const LO_LH: i64 = 40;

/// `games` of mine, the first `wins` of them won, each with a field game beside it.
fn add_games(w: &SmallWorld, hero: i64, games: i64, wins: i64, net_worth: i64, last_hits: i64) {
    w.batch(|| {
        for i in 0..games {
            let mine = [("won", i64::from(i < wins)), ("lane_net_worth", net_worth), ("lane_last_hits", last_hits)];
            w.game(hero, ME, &mine);
            w.game(hero, FIELD, &[("lane_net_worth", BASE_NW), ("lane_last_hits", BASE_LH)]);
        }
    });
}

/// Net worth and last hits vary independently, 15 games in each of the four cells:
/// - won_lane: 24 of 30 won when met, 6 of 30 when not, so a gap of 0.6
/// - last_hit_lead: 21 of 30 against 9 of 30, so a gap of 0.4
fn two_levers() -> SmallWorld {
    let w = SmallWorld::new();
    for (net_worth, last_hits, wins) in [(HI_NW, HI_LH, 15), (HI_NW, LO_LH, 9), (LO_NW, HI_LH, 6), (LO_NW, LO_LH, 0)] {
        add_games(&w, HERO, 15, wins, net_worth, last_hits);
    }
    w
}

fn mine() -> Scope {
    Scope { account_id: Some(ME), ..Scope::default() }
}

fn conditions(w: &SmallWorld, hero_id: Option<i64>) -> Vec<WinCondition> {
    win_conditions(&w.world.ctx(), &mine(), hero_id).unwrap()
}

fn keys(conditions: &[WinCondition]) -> Vec<&str> {
    conditions.iter().map(|condition| condition.key).collect()
}

#[test]
fn a_real_split_surfaces_with_its_rates_and_intervals() {
    let conditions = conditions(&two_levers(), None);
    let won_lane = conditions.iter().find(|c| c.key == "won_lane").unwrap();
    assert_eq!((won_lane.met.n, won_lane.met.wins, won_lane.met.rate), (30, 24, Some(0.8)));
    assert_eq!((won_lane.not_met.n, won_lane.not_met.wins, won_lane.not_met.rate), (30, 6, Some(0.2)));
    assert_eq!(won_lane.gap, 0.6);
    let (low, high) = wilson_interval(24, 30, Z_CLEAR);
    assert_eq!((won_lane.met.ci_low, won_lane.met.ci_high), (round_to(low, 4), round_to(high, 4)));
}

#[test]
fn a_condition_has_exactly_the_documented_fields() {
    let body = json(conditions(&two_levers(), None));
    let mut fields: Vec<_> = body[0].as_object().unwrap().keys().cloned().collect();
    fields.sort_unstable();
    assert_eq!(fields, ["description", "gap", "gap_high", "gap_low", "key", "label", "met", "not_met"]);
}

#[test]
fn win_conditions_reach_the_improvement_response() {
    let w = two_levers();
    let digest = improvement(&w.world.ctx(), &mine(), None).unwrap();
    assert_eq!(digest.win_conditions, conditions(&w, None));
    assert!(keys(&digest.win_conditions).contains(&"won_lane"));
}

#[test]
fn conditions_sort_by_gap() {
    let conditions = conditions(&two_levers(), None);
    assert_eq!(keys(&conditions)[..2], ["won_lane", "last_hit_lead"]);
    assert!(conditions[0].gap >= conditions[1].gap);
}

#[test]
fn a_condition_is_hidden_when_a_side_is_below_the_floor() {
    let w = SmallWorld::new();
    add_games(&w, HERO, 20, 16, HI_NW, HI_LH);
    add_games(&w, HERO, 4, 0, LO_NW, HI_LH); // one below the floor
    assert!(!keys(&conditions(&w, None)).contains(&"won_lane"));
}

#[test]
fn a_hero_narrows_the_splits_to_its_own_games() {
    let w = SmallWorld::new();
    add_games(&w, HERO, 20, 16, HI_NW, HI_LH);
    add_games(&w, HERO, 20, 4, LO_NW, HI_LH);
    // On this hero the result doesn't depend on net worth.
    add_games(&w, HERO_B, 20, 10, HI_NW, HI_LH);
    add_games(&w, HERO_B, 20, 10, LO_NW, HI_LH);

    let on_hero = conditions(&w, Some(HERO));
    assert_eq!(keys(&on_hero), ["won_lane"]);
    assert_eq!(on_hero[0].met.n, 20); // only this hero's games, not all 40
    assert_eq!(conditions(&w, Some(HERO_B)), []);
}

/// An unknown lane-end value is left out of the split instead of counting as not met.
#[test]
fn a_match_without_the_stat_is_on_neither_side() {
    let w = two_levers();
    for _ in 0..10 {
        w.game(HERO, ME, &[("won", 1), ("lane_denies", 5)]);
    }
    let conditions = conditions(&w, None);
    let won_lane = conditions.iter().find(|c| c.key == "won_lane").unwrap();
    assert_eq!((won_lane.met.n, won_lane.not_met.n), (30, 30));
}

/// 29 games of the field are too few to say what winning lane means on the hero.
#[test]
fn a_thin_field_draws_no_dividing_line() {
    let w = SmallWorld::new();
    add_games(&w, HERO, 14, 14, HI_NW, HI_LH);
    add_games(&w, HERO, 15, 0, LO_NW, HI_LH);
    assert!(!keys(&conditions(&w, None)).contains(&"won_lane"));
    w.game(HERO, FIELD, &[("lane_net_worth", BASE_NW)]);
    assert!(keys(&conditions(&w, None)).contains(&"won_lane"));
}

/// The gap's interval, not the overlap of the two rates' own, decides.
#[test]
fn the_gap_has_an_interval_that_leaves_out_zero() {
    let won_lane = &conditions(&two_levers(), None)[0];
    assert!(0.0 < won_lane.gap_low && won_lane.gap_low < 0.6 && 0.6 < won_lane.gap_high, "{won_lane:?}");
}
