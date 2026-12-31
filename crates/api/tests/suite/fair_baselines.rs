//! What a baseline is made of: the player's own mix of heroes and eras, enough different
//! players, and rows that are complete. And how the digest holds many comparisons at once
//! to one error.

use api::cache::Caches;
use api::scope::Scope;
use api::service::baseline_coverage::baseline_coverage;
use api::service::items::{ItemRow, items};
use api::service::matchups::{MatchupRow, matchups};
use api::service::metrics::{MetricFields, performance};
use rusqlite::params;
use serde_json::json as j;
use stats::{BASELINE_FLOOR, Verdict, VerdictReason};

use crate::habits::{ENEMY_HERO, HAZE, IVY, ME, SmallWorld, WHEN, often};
use crate::world::{World, add_hero_totals, json, set_eras};

const ITEM: i64 = 100;
const EVERY_RANK: (i64, i64) = (0, 116);

fn world() -> SmallWorld {
    let w = SmallWorld::new();
    w.exec("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, ?)", [WHEN]);
    set_eras(&w.world.db, &[("One", "2026-01-01T00:00:00Z"), ("Two", "2026-06-01T00:00:00Z")]).unwrap();
    w
}

/// The field on `hero` against `enemy`.
fn stored(w: &SmallWorld, (hero, enemy): (i64, i64), era: i64, badges: (i64, i64), wins: i64, games: i64) {
    w.exec(
        "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id, badge_min, badge_max,
                                            wins, matches, fetched_at)
         VALUES (1, ?, ?, ?, ?, ?, ?, ?, 't')",
        [hero, enemy, era, badges.0, badges.1, wins, games],
    );
}

fn play(w: &SmallWorld, hero: i64, era: i64, wins: i64, games: i64) {
    w.batch(|| {
        for i in 0..games {
            let id = w.game(hero, ME, &[("won", i64::from(i < wins))]);
            w.exec("UPDATE matches SET era_id = ? WHERE match_id = ?", [era, id]);
        }
    });
}

fn against_lash(w: &SmallWorld, scope: &Scope) -> MatchupRow {
    matchups(&w.world.ctx(), scope, None).unwrap().remove(0)
}

fn all_time() -> Scope {
    Scope::default()
}

// ── The player's own mix ─────────────────────────────────────────────────────

/// Three games on Haze (field: 60%) and one on Ivy (20%): 3/4 of 0.6 and 1/4 of 0.2.
#[test]
fn a_matchup_baseline_weighs_each_of_my_heroes_by_my_games_on_it() {
    let w = world();
    stored(&w, (HAZE, ENEMY_HERO), 0, EVERY_RANK, 600, 1000);
    stored(&w, (IVY, ENEMY_HERO), 0, EVERY_RANK, 2000, 10_000); // ten times the games
    play(&w, HAZE, 2, 1, 3);
    play(&w, IVY, 2, 1, 1);
    let row = against_lash(&w, &all_time());
    assert_eq!((row.games, row.wins, row.left_out_games), (4, 2, 0));
    assert_eq!(row.stats.global_rate, Some(0.5));
    // 1 / (9/16 / 1000 + 1/16 / 10,000)
    assert_eq!(row.stats.global_matches, 1758);
}

#[test]
fn a_pair_without_a_baseline_is_in_neither_record() {
    let w = world();
    stored(&w, (HAZE, ENEMY_HERO), 0, EVERY_RANK, 500, 1000);
    play(&w, HAZE, 2, 1, 6);
    play(&w, IVY, 2, 4, 4);
    let row = against_lash(&w, &all_time());
    assert_eq!((row.games, row.wins, row.left_out_games), (6, 1, 4));
    assert_eq!(row.stats.winrate, Some(0.1667));
}

/// Without any baseline there is nothing to match, so the record is whole.
#[test]
fn a_matchup_without_any_baseline_keeps_every_game() {
    let w = world();
    play(&w, HAZE, 2, 1, 6);
    play(&w, IVY, 2, 4, 4);
    let row = against_lash(&w, &all_time());
    assert_eq!((row.games, row.wins, row.left_out_games), (10, 5, 0));
    assert_eq!((row.stats.global_rate, row.stats.global_matches), (None, 0));
}

/// Eight of ten games in the era where the field wins 40%, two where it wins 60%.
#[test]
fn eras_are_weighted_by_my_games_in_them() {
    let w = world();
    stored(&w, (HAZE, ENEMY_HERO), 1, EVERY_RANK, 60_000, 100_000);
    stored(&w, (HAZE, ENEMY_HERO), 2, EVERY_RANK, 400, 1000);
    play(&w, HAZE, 1, 1, 2);
    play(&w, HAZE, 2, 4, 8);
    let both = Scope { era_ids: Some(vec![1, 2]), ..all_time() };
    assert_eq!(against_lash(&w, &both).stats.global_rate, Some(0.44));
}

// ── Enough different players ─────────────────────────────────────────────────

fn kills(w: &SmallWorld) -> MetricFields {
    let rows = performance(&w.world.ctx(), &all_time()).unwrap().rows;
    let metric = rows[1].metrics.iter().find(|metric| metric.key == "kills").unwrap();
    metric.fields.clone()
}

#[test]
fn one_other_player_is_not_a_field() {
    let mut w = SmallWorld::new();
    w.field(HAZE, &[("kills", 5)]);
    w.mine(HAZE, &[("kills", &often(&[1, 2, 1, 2, 1, 2]))]);
    assert_eq!((kills(&w).verdict, kills(&w).verdict_reason), (Verdict::ClearWeakness, None));

    // The same games, all by one person.
    w.exec("UPDATE match_players SET account_id = 77 WHERE account_id != ? AND hero_id = ?", [ME, HAZE]);
    w.world.caches = Caches::default(); // an edit in place is not an ingest
    let fields = kills(&w);
    assert_eq!((fields.verdict, fields.verdict_reason), (Verdict::NotEnoughData, Some(VerdictReason::FewPlayers)));
    assert_eq!((fields.baseline_games, fields.baseline_players), (BASELINE_FLOOR, Some(1)));
    assert_eq!(fields.games_needed, None);
}

// ── All-time, from rows that are complete ────────────────────────────────────

/// Archon failed for all-time but not for the eras. Era 9 was removed since, and its rows
/// are games that era 2 has now.
fn world_with_a_gap() -> SmallWorld {
    let w = world();
    let pair = (HAZE, ENEMY_HERO);
    stored(&w, pair, 0, (50, 59), 900, 1000);
    stored(&w, pair, 1, (50, 59), 100, 400);
    stored(&w, pair, 2, (50, 59), 200, 600);
    stored(&w, pair, 2, (60, 69), 700, 1000);
    stored(&w, pair, 9, (50, 59), 5000, 5000);
    for era in [0, 1, 2] {
        w.exec("INSERT INTO baseline_refresh_state VALUES (?, 't')", [era]);
    }
    w.exec("INSERT INTO baseline_fetch_failures VALUES (1, 'hero-counter-stats', 60, 0, 1, 't')", []);
    play(&w, HAZE, 2, 1, 5);
    w
}

#[test]
fn all_time_with_a_gap_is_the_sum_of_the_eras_and_never_both() {
    let w = world_with_a_gap();
    let baseline = |w: &SmallWorld| against_lash(w, &all_time()).stats;
    // All five games are in era 2: (200 + 700) / 1600.
    assert_eq!((baseline(&w).global_rate, baseline(&w).global_matches), (Some(0.5625), 1600));

    // The retry succeeded, so the all-time rows stand on their own: (900 + 100) / 2000.
    stored(&w, (HAZE, ENEMY_HERO), 0, (60, 69), 100, 1000);
    w.exec("UPDATE baseline_refresh_state SET last_refreshed_at = 'u'", []);
    assert_eq!((baseline(&w).global_rate, baseline(&w).global_matches), (Some(0.5), 2000));
}

#[test]
fn the_coverage_says_what_all_time_is_made_of() {
    let w = world_with_a_gap();
    let scope = Scope { badge_min: 50, badge_max: 69, ..all_time() };
    let coverage = |w: &SmallWorld| json(baseline_coverage(&w.world.ctx(), &scope).unwrap())["matchups"].clone();
    let body = coverage(&w);
    assert_eq!(j!([body["all_time_from_eras"], body["since"], body["eras"]]), j!([true, "2026-01-01T00:00:00Z", 2]));
    let missing = &body["missing"];
    assert_eq!(missing.as_array().unwrap().len(), 1);
    assert_eq!(j!([missing[0]["badge_min"], missing[0]["badge_max"], missing[0]["eras"]]), j!([60, 69, 1]));

    stored(&w, (HAZE, ENEMY_HERO), 0, (60, 69), 100, 1000);
    let body = coverage(&w);
    assert_eq!(
        j!([body["all_time_from_eras"], body["since"], body["eras"], body["missing"]]),
        j!([false, null, 1, []])
    );
}

#[test]
fn an_empty_database_has_nothing_to_disclose() {
    let coverage = baseline_coverage(&World::empty().ctx(), &all_time()).unwrap();
    assert_eq!(coverage, Default::default());
}

// ── Items: what the item adds, not how good the player is ────────────────────

/// `with` and `without` are my (wins, games).
fn item_world(with: (i64, i64), without: (i64, i64)) -> SmallWorld {
    let w = world();
    w.exec("INSERT INTO items(item_id, name, fetched_at) VALUES (?, 'Item', 't')", [ITEM]);
    w.exec(
        "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id, badge_min, badge_max, wins,
                                              matches, avg_purchase_s, fetched_at)
         VALUES (1, ?, ?, 0, 0, 116, 1000, 2000, 500, 't')",
        params![HAZE, ITEM],
    );
    play(&w, HAZE, 2, with.0, with.1);
    w.exec(
        "INSERT INTO match_item_purchases(match_id, player_slot, account_id, item_id, purchase_time_s)
         SELECT match_id, 1, account_id, ?, 600 FROM match_players WHERE account_id = ?",
        [ITEM, ME],
    );
    play(&w, HAZE, 2, without.0, without.1);
    w
}

fn item(w: &SmallWorld) -> ItemRow {
    items(&w.world.ctx(), &all_time(), HAZE).unwrap().remove(0)
}

/// The item is neutral for the field. I win 80% on the hero, with it and without it. That
/// is far above the item's 50%, but the item has no part in it.
#[test]
fn being_good_at_the_hero_does_not_make_an_item_a_strength() {
    let w = item_world((80, 100), (80, 100));
    add_hero_totals(&w.world, HAZE, 0, EVERY_RANK, 2000, 4000);
    let row = item(&w);
    assert_eq!((row.field_winrate, row.field_winrate_without, row.hero_winrate), (Some(0.5), Some(0.5), Some(0.8)));
    assert_eq!((row.stats.winrate, row.stats.global_rate), (Some(0.8), Some(0.8)));
    assert_eq!(row.stats.verdict, Verdict::NotEnoughData);
}

/// 80 of 100 with it and 50 of 100 without it, on a hero whose item is neutral.
#[test]
fn an_item_that_helps_me_more_than_the_field_is_a_strength() {
    let w = item_world((80, 100), (50, 100));
    add_hero_totals(&w.world, HAZE, 0, EVERY_RANK, 2000, 4000);
    let row = item(&w);
    assert_eq!((row.stats.global_rate, row.stats.verdict), (Some(0.65), Verdict::ClearStrength));
    assert!(row.stats.ci_low > 0.65);
}

#[test]
fn an_item_verdict_needs_games_without_the_item() {
    let w = item_world((20, 30), (1, 4));
    add_hero_totals(&w.world, HAZE, 0, EVERY_RANK, 2000, 4000);
    let row = item(&w);
    assert_eq!(
        (row.stats.verdict, row.stats.verdict_reason),
        (Verdict::NotEnoughData, Some(VerdictReason::AlwaysBought))
    );
    assert_eq!((row.stats.global_rate, row.stats.global_matches), (None, 2000));
}

#[test]
fn an_item_verdict_needs_the_fields_record_on_the_hero() {
    let row = item(&item_world((80, 100), (50, 100)));
    assert_eq!(
        (row.stats.verdict, row.stats.verdict_reason),
        (Verdict::NotEnoughData, Some(VerdictReason::NoHeroBaseline))
    );
    assert_eq!((row.stats.winrate, row.stats.global_rate), (Some(0.8), None));
}

// ── Many comparisons at once ─────────────────────────────────────────────────

/// 9 wins in 30 against an even baseline is 2.19 standard errors off: clear alone. Among
/// `rivals` + 1 matchups it has to pass a stricter mark.
fn one_clear_matchup_among(rivals: i64) -> SmallWorld {
    let w = world();
    stored(&w, (HAZE, ENEMY_HERO), 0, EVERY_RANK, 500, 1000);
    play(&w, HAZE, 2, 9, 30);
    for enemy in 0..rivals {
        let hero = 50 + enemy;
        crate::habits::add_hero(&w.world, hero, &format!("Rival {hero}"));
        stored(&w, (HAZE, hero), 0, EVERY_RANK, 500, 1000);
        play(&w, HAZE, 2, 4, 8);
        w.exec(
            "UPDATE match_players SET hero_id = ? WHERE hero_id = ? AND match_id IN
             (SELECT match_id FROM matches ORDER BY match_id DESC LIMIT 8)",
            [hero, ENEMY_HERO],
        );
    }
    w
}

#[test]
fn a_row_that_is_clear_alone_is_only_possible_among_many() {
    let w = one_clear_matchup_among(9);
    let table = matchups(&w.world.ctx(), &all_time(), None).unwrap();
    assert_eq!(table.len(), 10);
    assert_eq!(table[0].stats.verdict, Verdict::ClearWeakness);

    let digest = w.digest().digest;
    assert!(digest.lists.confirmed_weaknesses.is_empty());
    let watched = &digest.lists.watch_list;
    assert_eq!(watched.iter().map(|e| e.stats().verdict).collect::<Vec<_>>(), [Verdict::LeaningWeakness]);
    // Three rows in ten lean with nothing behind them.
    assert_eq!((digest.comparisons.total, digest.comparisons.watch_by_chance), (10, 3));
}
