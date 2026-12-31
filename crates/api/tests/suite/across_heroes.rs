//! The across-all-your-heroes block and `games_needed` (presentation-spec acceptance
//! scenarios 56-62). A game here is described by its death times, so `deaths` and the
//! kill events agree unless a test breaks that on purpose.

use api::scope::{DateWindow, Scope};
use api::service::heroes::hero_records;
use api::service::improvement::{AcrossHeroes, EarlyDeathShare};
use api::service::metrics::{MetricEntry, MetricsRow, laning, performance};
use rusqlite::params;
use stats::laning::LANE_END_S;
use stats::num::round_to;
use stats::{BASELINE_FLOOR, VERDICT_FLOOR, Verdict, VerdictReason, Z_CLEAR, wilson_interval};
use tracker::time::to_iso;

use crate::habits::{ENEMY_HERO, FIELD, HAZE, IVY, ME, SmallWorld, above_me, add_hero};

const WRAITH: i64 = 10;
const ABRAMS: i64 = 11;
const EARLY: i64 = 300;
const LATE: i64 = 900;

/// One analyzed game.
struct Game<'a> {
    account: i64,
    /// When I died; None is a death without a time.
    times: &'a [Option<i64>],
    /// The recorded total, when it should disagree with `times`.
    deaths: Option<i64>,
    duration: i64,
}

impl Default for Game<'_> {
    fn default() -> Self {
        Game { account: ME, times: &[], deaths: None, duration: 1800 }
    }
}

/// The shared world with the two more heroes a four-hero player needs.
fn four_hero_world() -> SmallWorld {
    let w = SmallWorld::new();
    add_hero(&w.world, WRAITH, "Wraith");
    add_hero(&w.world, ABRAMS, "Abrams");
    w
}

fn play_game(w: &SmallWorld, hero: i64, game: &Game<'_>) -> i64 {
    let deaths = game.deaths.unwrap_or(game.times.len() as i64);
    let id = w.game(hero, game.account, &[("net_worth", 30_000), ("deaths", deaths)]);
    w.exec("UPDATE matches SET duration_s = ? WHERE match_id = ?", [game.duration, id]);
    for time in game.times {
        w.exec(
            "INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot) VALUES (?, ?, 1, 2)",
            params![id, time],
        );
    }
    id
}

/// One game of mine with a death at each of `times`.
fn play(w: &SmallWorld, hero: i64, times: &[i64]) -> i64 {
    let times: Vec<Option<i64>> = times.iter().copied().map(Some).collect();
    play_game(w, hero, &Game { times: &times, ..Game::default() })
}

fn field_games(w: &SmallWorld, hero: i64, early: i64, late: i64) {
    w.batch(|| {
        for i in 0..early + late {
            let time = [Some(if i < early { EARLY } else { LATE })];
            play_game(w, hero, &Game { account: FIELD, times: &time, ..Game::default() });
        }
    });
}

/// The field on the two heroes I play besides Haze and Ivy: always dead early on Wraith and
/// never on Abrams, ten games each.
fn field_on_wraith_and_abrams(w: &SmallWorld) {
    field_games(w, WRAITH, 10, 0);
    field_games(w, ABRAMS, 0, 10);
}

fn unanalyzed_game(w: &SmallWorld, id: i64, hero: i64) {
    w.summary_game(id, hero, Some(4), Some(30_000), 1800);
}

/// 3 + 1 + 1 + 1 games; 4 of the 6 have an early death.
fn six_games_on_four_heroes(w: &SmallWorld) {
    play(w, HAZE, &[EARLY]);
    play(w, HAZE, &[EARLY, 400, LATE]);
    play(w, HAZE, &[LATE]);
    play(w, IVY, &[EARLY]);
    play(w, WRAITH, &[EARLY]);
    play(w, ABRAMS, &[]);
    w.exec("UPDATE match_players SET net_worth = net_worth + 100 * (match_id % 3) WHERE account_id = ?", [ME]);
}

const SIX_GAMES: [i64; 6] = [HAZE, HAZE, HAZE, IVY, WRAITH, ABRAMS];

fn block(w: &SmallWorld) -> Option<AcrossHeroes> {
    w.digest().across_heroes
}

fn early(w: &SmallWorld) -> EarlyDeathShare {
    early_in(w, &Scope::default())
}

fn early_in(w: &SmallWorld, scope: &Scope) -> EarlyDeathShare {
    w.digest_for(scope, None).across_heroes.unwrap().early_deaths.unwrap()
}

fn performance_rows(w: &SmallWorld) -> Vec<MetricsRow> {
    performance(&w.world.ctx(), &Scope::default()).unwrap().rows
}

fn metric<'a>(rows: &'a [MetricsRow], hero: Option<i64>, key: &str) -> &'a MetricEntry {
    let row = rows.iter().find(|row| row.hero.hero_id == hero).unwrap();
    row.metrics.iter().find(|metric| metric.key == key).unwrap()
}

// ── Scenario 56: a few games on many heroes ──────────────────────────────────

#[test]
fn six_games_on_four_heroes_are_pooled() {
    let w = four_hero_world();
    field_games(&w, HAZE, 20, 10);
    field_games(&w, IVY, 10, 10);
    field_on_wraith_and_abrams(&w);
    six_games_on_four_heroes(&w);

    let got = block(&w).unwrap();
    assert_eq!((got.games, got.heroes, got.provisional), (6, 4, false));

    let rows = performance_rows(&w);
    let expected = ["deaths", "net_worth_per_min"].map(|key| metric(&rows, None, key).clone());
    assert_eq!(got.metrics, expected);
    // Haze is half of my games and the others a sixth each, so the field's 30, 20, 10 and 10
    // games are worth 1 / (1/4/30 + 1/36/20 + 1/36/10 + 1/36/10) = 65.
    for metric in &got.metrics {
        assert_eq!((metric.fields.games, metric.fields.baseline_games), (6, 65));
        assert!(metric.fields.ci_low.is_some() && metric.fields.ci_high.is_some());
    }

    let (low, high) = wilson_interval(4, 6, Z_CLEAR);
    let share = got.early_deaths.unwrap();
    assert_eq!((share.games, share.games_with), (6, 4));
    assert_eq!(share.rate, Some(round_to(4.0 / 6.0, 4)));
    assert_eq!((share.ci_low, share.ci_high), (round_to(low, 4), round_to(high, 4)));
    assert_eq!((share.baseline_rate, share.baseline_games), (Some(0.5833), 65)); // 3/6 of 2/3, 1/6 each of 1/2, 1 and 0
    assert_eq!((share.left_out_games, share.games_needed), (0, Some(0)));
}

/// Nobody else plays Wraith or Abrams here, so those two games are in neither the share nor
/// the averages, and the count says so.
#[test]
fn a_hero_nobody_else_plays_is_left_out_of_both_sides() {
    let w = four_hero_world();
    field_games(&w, HAZE, 20, 10);
    field_games(&w, IVY, 10, 10);
    six_games_on_four_heroes(&w);
    let got = block(&w).unwrap();
    assert_eq!(got.games, 6);
    let share = got.early_deaths.unwrap();
    assert_eq!((share.games, share.games_with, share.left_out_games), (4, 3, 2));
    for metric in &got.metrics {
        assert_eq!((metric.fields.games, metric.fields.left_out_games), (4, 2));
    }
}

#[test]
fn a_player_with_no_games_has_no_block() {
    let w = four_hero_world();
    field_games(&w, HAZE, 1, 0);
    assert_eq!(block(&w), None);
}

#[test]
fn no_account_has_no_block() {
    let w = four_hero_world();
    w.forget_accounts();
    assert_eq!(block(&w), None);
}

// ── Scenario 57: what the share counts, and against whom ─────────────────────

#[test]
fn a_game_counts_once_and_the_mark_itself_counts() {
    let w = four_hero_world();
    play(&w, HAZE, &[100, 200, 300]);
    play(&w, IVY, &[LANE_END_S]);
    play(&w, WRAITH, &[LANE_END_S + 1]);
    assert_eq!((early(&w).games_with, early(&w).games), (2, 3));
}

#[test]
fn someone_elses_early_death_is_not_mine() {
    let w = four_hero_world();
    let id = play(&w, HAZE, &[]);
    w.exec("INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot) VALUES (?, ?, 2, 1)", [id, EARLY]);
    assert_eq!(early(&w).games_with, 0);
}

#[test]
fn the_baseline_is_the_field_on_the_same_heroes_at_the_same_scope() {
    let w = four_hero_world();
    field_games(&w, HAZE, 10, 30);
    field_games(&w, ENEMY_HERO, 40, 0); // a hero I never played
    for _ in 0..10 {
        let id = play_game(&w, HAZE, &Game { account: FIELD, times: &[Some(EARLY)], ..Game::default() });
        w.exec("UPDATE matches SET average_badge_team0 = 90, average_badge_team1 = 90 WHERE match_id = ?", [id]);
    }
    play(&w, HAZE, &[EARLY]);

    let narrow = early_in(&w, &Scope { badge_min: 50, badge_max: 59, ..Scope::default() });
    assert_eq!((narrow.baseline_rate, narrow.baseline_games), (Some(0.25), 40));
    let full = early(&w);
    assert_eq!((full.baseline_rate, full.baseline_games), (Some(0.4), 50));
}

#[test]
fn fewer_early_deaths_than_the_field_is_the_strength() {
    // I never die early and the field nearly always does, then the reverse.
    for (my_death, field_early, verdict) in [(LATE, 27, Verdict::ClearStrength), (EARLY, 3, Verdict::ClearWeakness)] {
        let w = four_hero_world();
        for hero in [HAZE, IVY, WRAITH, ABRAMS] {
            field_games(&w, hero, field_early, BASELINE_FLOOR - field_early);
        }
        for hero in SIX_GAMES {
            play(&w, hero, &[my_death]);
        }
        let share = early(&w);
        assert_eq!((share.verdict, share.verdict_reason), (verdict, None));
    }
}

#[test]
fn a_thin_baseline_gives_no_verdict() {
    let w = four_hero_world();
    field_games(&w, HAZE, BASELINE_FLOOR - 1, 0);
    for hero in SIX_GAMES {
        play(&w, hero, &[LATE]);
    }
    let share = early(&w);
    assert_eq!(share.verdict, Verdict::NotEnoughData);
    assert_eq!(share.verdict_reason, Some(VerdictReason::ThinBaseline));
    assert_eq!((share.baseline_rate, share.baseline_games), (Some(1.0), BASELINE_FLOOR - 1));
}

// ── Scenario 58: provisional summaries have no death times ───────────────────

#[test]
fn all_provisional_games_leave_the_share_absent_not_zero() {
    let w = four_hero_world();
    field_games(&w, HAZE, 20, 10);
    field_games(&w, IVY, 10, 10);
    field_on_wraith_and_abrams(&w);
    for (id, hero) in (1..).zip(SIX_GAMES) {
        unanalyzed_game(&w, id, hero);
    }
    let got = block(&w).unwrap();
    assert_eq!((got.games, got.heroes, got.provisional), (6, 4, true));
    assert_eq!(got.early_deaths, None);
    let deaths = &got.metrics[0];
    assert_eq!((deaths.key, deaths.fields.games, deaths.fields.mean), ("deaths", 6, Some(4.0)));
}

#[test]
fn a_partly_analyzed_history_uses_only_its_analyzed_games() {
    let w = four_hero_world();
    play(&w, HAZE, &[EARLY]);
    play(&w, IVY, &[LATE]);
    for id in 1..=3 {
        unanalyzed_game(&w, id, WRAITH);
    }
    let got = block(&w).unwrap();
    assert_eq!((got.games, got.provisional), (5, true));
    let share = got.early_deaths.unwrap();
    assert_eq!((share.games, share.games_with), (2, 1));
}

// ── Scenario 59: games that can't be judged ──────────────────────────────────

#[test]
fn an_unknown_game_is_left_out_on_both_sides() {
    let unknown = [
        // Deaths recorded, none of them listed.
        Game { deaths: Some(2), ..Game::default() },
        // One is missing: it may have been early.
        Game { times: &[Some(LATE)], deaths: Some(2), ..Game::default() },
        // One has no time.
        Game { times: &[None, Some(LATE)], ..Game::default() },
        // The match ended before the mark.
        Game { times: &[Some(EARLY)], duration: LANE_END_S - 1, ..Game::default() },
        Game { duration: LANE_END_S - 1, ..Game::default() },
    ];
    for (case, game) in unknown.into_iter().enumerate() {
        let w = four_hero_world();
        play(&w, HAZE, &[LATE]);
        play_game(&w, HAZE, &game);
        field_games(&w, HAZE, 1, 1);
        play_game(&w, HAZE, &Game { account: FIELD, ..game });
        let share = early(&w);
        assert_eq!((share.games, share.games_with), (1, 0), "case {case}");
        assert_eq!((share.baseline_games, share.baseline_rate), (2, Some(0.5)), "case {case}");
    }
}

#[test]
fn a_known_early_death_counts_even_when_other_records_are_missing() {
    let w = four_hero_world();
    play_game(&w, HAZE, &Game { times: &[Some(EARLY)], deaths: Some(5), ..Game::default() });
    assert_eq!((early(&w).games, early(&w).games_with), (1, 1));
}

// ── Scenario 60: enough games on a hero ──────────────────────────────────────

#[test]
fn the_block_steps_aside_once_a_hero_reaches_the_floor() {
    let w = four_hero_world();
    for _ in 0..VERDICT_FLOOR - 1 {
        play(&w, HAZE, &[EARLY]);
    }
    play(&w, IVY, &[EARLY]);
    assert_eq!(block(&w).unwrap().games, VERDICT_FLOOR);
    play(&w, HAZE, &[EARLY]);
    assert_eq!(block(&w), None);
}

#[test]
fn provisional_games_count_toward_the_floor() {
    let w = four_hero_world();
    for id in 1..=VERDICT_FLOOR {
        unanalyzed_game(&w, id, HAZE);
    }
    assert_eq!(block(&w), None);
}

#[test]
fn plenty_of_data_leaves_the_rest_of_the_digest_in_place() {
    let w = four_hero_world();
    field_games(&w, HAZE, 5, BASELINE_FLOOR - 5);
    for n in 0..12 {
        play(&w, HAZE, &vec![EARLY; 6 + n % 2]);
    }
    let body = w.digest();
    assert_eq!(body.across_heroes, None);
    let entries = crate::world::json(&body.summary.work_on.entries);
    let keys: Vec<_> = entries.as_array().unwrap().iter().map(|entry| entry["key"].clone()).collect();
    assert_eq!(keys, ["deaths"]);
    assert_eq!(body.digest.habits.iter().map(|g| g.hero.hero_id).collect::<Vec<_>>(), [Some(HAZE)]);
}

// ── Scenario 61: how many more games ─────────────────────────────────────────

#[test]
fn thin_hero_rows_say_how_many_games_are_missing() {
    let w = four_hero_world();
    field_games(&w, HAZE, BASELINE_FLOOR, 0); // enough to compare with
    field_games(&w, IVY, BASELINE_FLOOR - 1, 0); // thin; Wraith has none
    for hero in [HAZE, HAZE, IVY, IVY, WRAITH, WRAITH] {
        play(&w, hero, &[EARLY]);
    }
    let rows = performance_rows(&w);
    let needed = |hero| metric(&rows, hero, "deaths").fields.games_needed;
    assert_eq!(needed(Some(HAZE)), Some(VERDICT_FLOOR - 2));
    assert_eq!(needed(Some(IVY)), None);
    assert_eq!(needed(Some(WRAITH)), None);
    assert_eq!(needed(None), Some(VERDICT_FLOOR - 4)); // Wraith has nothing to be compared with

    let records = hero_records(&w.world.ctx(), &Scope::default()).unwrap().heroes;
    let mut missing: Vec<_> = records.iter().map(|hero| (hero.hero_id, hero.games_needed)).collect();
    missing.sort_unstable();
    assert_eq!(missing, [HAZE, IVY, WRAITH].map(|hero| (hero, VERDICT_FLOOR - 2)));
}

#[test]
fn the_count_is_each_metrics_own_sample() {
    // A summary knows its deaths but not its damage, so the two need different counts.
    let w = four_hero_world();
    w.field(HAZE, &[("deaths", 5), ("player_damage", 100)]);
    w.mine(HAZE, &[("deaths", &[1]), ("player_damage", &[90])]);
    unanalyzed_game(&w, 1, HAZE);
    let rows = performance_rows(&w);
    assert_eq!(metric(&rows, Some(HAZE), "deaths").fields.games_needed, Some(VERDICT_FLOOR - 2));
    assert_eq!(metric(&rows, Some(HAZE), "player_damage").fields.games_needed, Some(VERDICT_FLOOR - 1));
}

#[test]
fn laning_rows_carry_the_count_too() {
    let w = four_hero_world();
    w.field(HAZE, &[("lane_denies", 5)]);
    w.mine(HAZE, &[("lane_denies", &[1, 2])]);
    let rows = laning(&w.world.ctx(), &Scope::default()).unwrap();
    assert_eq!(metric(&rows, Some(HAZE), "denies").fields.games_needed, Some(VERDICT_FLOOR - 2));
}

// ── Scenario 62: the filters around it ───────────────────────────────────────

#[test]
fn selecting_a_hero_leaves_the_block_unchanged() {
    let w = four_hero_world();
    field_games(&w, HAZE, 20, 10);
    field_games(&w, IVY, 10, 10);
    field_on_wraith_and_abrams(&w);
    six_games_on_four_heroes(&w);
    let narrowed = w.digest_for(&Scope::default(), Some(IVY)).across_heroes;
    assert!(narrowed.is_some());
    assert_eq!(narrowed, block(&w));
}

#[test]
fn no_bracket_above_shows_personal_numbers_without_a_baseline() {
    let w = four_hero_world();
    field_games(&w, HAZE, 20, 10);
    field_games(&w, IVY, 10, 10);
    field_on_wraith_and_abrams(&w);
    six_games_on_four_heroes(&w);
    let (plain, above) = (block(&w).unwrap(), w.digest_for(&above_me(), None).across_heroes.unwrap());

    let personal = |share: &EarlyDeathShare| (share.games, share.games_with, share.rate, share.ci_low, share.ci_high);
    let share = above.early_deaths.unwrap();
    assert_eq!(personal(&share), personal(&plain.early_deaths.unwrap()));
    assert_eq!((share.baseline_rate, share.baseline_games), (None, 0));
    assert_eq!(share.verdict_reason, Some(VerdictReason::NoComparison));
    assert_eq!(share.games_needed, None);
    let means = |metrics: &[MetricEntry]| metrics.iter().map(|m| m.fields.mean).collect::<Vec<_>>();
    assert_eq!(means(&above.metrics), means(&plain.metrics));
}

#[test]
fn the_date_window_applies_to_the_share() {
    let w = four_hero_world();
    play(&w, HAZE, &[EARLY]);
    let old = play(&w, IVY, &[EARLY]);
    w.exec("UPDATE matches SET start_time = ?", [to_iso(w.world.now)]);
    w.exec("UPDATE matches SET start_time = '2020-01-01T00:00:00+00:00' WHERE match_id = ?", [old]);
    assert_eq!(early(&w).games, 2);
    let recent = Scope { date_window: Some(DateWindow::Last30Days), ..Scope::default() };
    assert_eq!(early_in(&w, &recent).games, 1);
}
