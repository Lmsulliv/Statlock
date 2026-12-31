//! `statlock stats` through the real binary: the layout, that the numbers are the API's,
//! and the scope line.

use std::process::{Command, Output};
use std::time::Duration;

use api::Ctx;
use api::cache::Caches;
use api::scope::{CompareTo, DateWindow, Scope};
use api::service::deaths::death_patterns;
use api::service::matchups::matchups;
use api::service::metrics::{MetricFields, MetricsRow, laning, performance};
use api::service::trends::trends;
use rusqlite::params;
use tracker::config::Config;
use tracker::testing::TestDb;
use tracker::time::{Clock, SystemClock, parse_instant, to_iso};

const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

const ME: i64 = 1;
const ENEMY: i64 = 900;
const FIELD: i64 = 901;
const UNTRACKED: i64 = 2;

const WRAITH: i64 = 7;
/// A hero only I play, so without a population.
const SOLO: i64 = 8;
const LASH: i64 = 9;
/// Its name is cut to fit the column.
const LONG_NAME: i64 = 10;

const OLD: i64 = 1;
const ERA_A: i64 = 2;
const ERA_B: i64 = 3;

/// Every report, with the arguments it can't do without.
const REPORTS: [&[&str]; 6] =
    [&["matchups"], &["performance"], &["laning"], &["trends"], &["deaths"], &["skill-order", "--hero", "7"]];

struct World {
    db: TestDb,
    /// When my newest game was; everything else is dated back from it.
    newest: String,
}

struct Game {
    days_ago: u32,
    account: i64,
    hero: i64,
    enemy: i64,
    badge: i64,
    won: bool,
    kills: i64,
}

impl World {
    /// Fifteen games of mine, nine of them in the last 30 days, and the field on Wraith in
    /// three rank brackets, each with its own kill count. My rank is 46, so the bracket
    /// above me is 50-59.
    fn new(newest: &str) -> Self {
        let world = World { db: TestDb::new(), newest: newest.to_string() };
        let tx = world.db.unchecked_transaction().unwrap();
        world.seed_reference();
        for (i, days_ago) in (0..).zip([0, 1, 2, 20, 21, 22, 40, 45, 50, 60, 70, 80]) {
            let enemy = if i % 3 == 0 { LONG_NAME } else { LASH };
            let game =
                Game { days_ago, account: ME, hero: WRAITH, enemy, badge: 45, won: i % 2 == 0, kills: 3 + i % 4 };
            world.play(100 + i, &game);
        }
        for (i, days_ago) in (0..).zip(3..6) {
            let game = Game { days_ago, account: ME, hero: SOLO, enemy: LASH, badge: 45, won: true, kills: 9 };
            world.play(200 + i, &game);
        }
        for (badge, games, kills) in [(45, 35, 20), (55, 30, 10), (65, 32, 30)] {
            for i in 0..games {
                let won = i % 2 == 0;
                let game = Game { days_ago: 50, account: FIELD, hero: WRAITH, enemy: LASH, badge, won, kills };
                world.play(badge * 100 + i, &game);
            }
        }
        tx.commit().unwrap();
        world
    }

    /// The same for every run, for the recorded reports.
    fn fixed() -> Self {
        World::new("2026-06-20T12:00:00+00:00")
    }

    /// Up to an hour ago, for the date windows: the command reads the real clock.
    fn recent() -> Self {
        World::new(&to_iso(SystemClock.now() - HOUR))
    }

    fn exec(&self, sql: &str, params: impl rusqlite::Params) {
        self.db.execute(sql, params).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    fn days_ago(&self, days: u32) -> String {
        to_iso(parse_instant(&self.newest).unwrap() - days * DAY)
    }

    fn seed_reference(&self) {
        let when = self.days_ago(0);
        for (id, name) in [(WRAITH, "Wraith"), (SOLO, "Solo"), (LASH, "Lash"), (LONG_NAME, "Señor Überlange Figur")] {
            self.exec("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, ?)", params![id, name, when]);
        }
        for (id, name) in [(10, "Splatter"), (20, "Card Trick"), (30, "Fixation"), (40, "Smoke Bomb")] {
            self.exec("INSERT INTO abilities(ability_id, name, fetched_at) VALUES (?, ?, ?)", params![id, name, when]);
        }
        self.exec("INSERT INTO tracked_accounts(account_id, is_self, added_at) VALUES (?, 1, ?)", params![ME, when]);
        self.exec(
            "INSERT INTO user_accounts(user_id, account_id, is_self, added_at) VALUES (1, ?, 1, ?)",
            params![ME, when],
        );
        self.rank(Some(46));

        self.exec("DELETE FROM patch_eras", []);
        for (id, started_at) in
            [(OLD, "2020-01-01T00:00:00+00:00"), (ERA_A, &self.days_ago(100)), (ERA_B, &self.days_ago(10))]
        {
            self.exec(
                "INSERT INTO patch_eras(era_id, label, started_at) VALUES (?, ?, ?)",
                params![id, id, started_at],
            );
        }
        // Each baseline has its own size, and its own win rate.
        self.exec("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, ?)", [&when]);
        let stored =
            [(0, 40, 49, 4000, 2100), (0, 50, 59, 500, 200), (ERA_A, 0, 116, 2000, 900), (ERA_B, 0, 116, 400, 300)];
        for (era, badge_min, badge_max, matches, wins) in stored {
            self.exec(
                "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id, badge_min, badge_max,
                                                    wins, matches, fetched_at)
                 VALUES (1, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![WRAITH, LASH, era, badge_min, badge_max, wins, matches, when],
            );
        }
    }

    /// Replace my rank history with one point in the current season, or none.
    fn rank(&self, badge: Option<i64>) {
        self.exec("DELETE FROM account_rank_history", []);
        if let Some(badge) = badge {
            self.exec(
                "INSERT INTO account_rank_history(account_id, match_id, badge, recorded_at)
                 VALUES (?, 1, ?, '2026-12-01T12:00:00+00:00')",
                [ME, badge],
            );
        }
    }

    /// One match with a row in every table a report reads.
    fn play(&self, id: i64, game: &Game) {
        let era = if game.days_ago <= 10 { ERA_B } else { ERA_A };
        let start = self.days_ago(game.days_ago);
        self.exec(
            "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, era_id,
                                 average_badge_team0, average_badge_team1, raw_json, ingested_at)
             VALUES (?, ?, 1800, '1', ?, ?, ?, ?, '{}', ?)",
            params![id, start, !game.won, era, game.badge, game.badge, start],
        );
        // The field is many people: a baseline from one player's games is thin.
        let account = if game.account == FIELD { FIELD * 1000 + id % 40 } else { game.account };
        let sides = [(1, account, game.hero, game.won), (2, ENEMY, game.enemy, !game.won)];
        for (slot, account, hero, won) in sides {
            self.exec(
                "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, lane, kills, deaths,
                                           net_worth, player_damage, won)
                 VALUES (?, ?, ?, ?, ?, 1, ?, 2, ?, ?, ?)",
                params![id, slot, account, hero, slot - 1, game.kills, 9000 + 137 * (id % 7), 20_000 + id, won],
            );
            self.exec(
                "INSERT INTO laning_stats(match_id, player_slot, net_worth, last_hits, denies, sampled_at_s)
                 VALUES (?, ?, ?, 30, ?, 540)",
                [id, slot, 4000 + 10 * (id % 9), id % 4],
            );
        }
        // Dies at 1:30 every time, and once more in some games.
        self.exec(
            "INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot) VALUES (?, 90, 1, 2)",
            [id],
        );
        if id % 3 == 0 {
            self.exec(
                "INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot) VALUES (?, 700, 1, 2)",
                [id],
            );
        }
        self.exec(
            "INSERT INTO damage_taken_sources(match_id, victim_slot, source_slot, damage_taken) VALUES (?, 1, 2, ?)",
            [id, 500 + id % 8],
        );
        // The first ability reaches level 4 first: another one in wins than in losses.
        let (first, second) = if game.won { (10, 20) } else { (20, 10) };
        for (point, ability) in (1..).zip([first, second, 30, 40, first, first, first]) {
            self.exec(
                "INSERT INTO ability_events(match_id, player_slot, account_id, hero_id, ability_id, point_number,
                                            game_time_s)
                 VALUES (?, 1, ?, ?, ?, ?, ?)",
                [id, game.account, game.hero, ability, point, point * 30],
            );
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_statlock"))
            .arg("stats")
            .args(args)
            .env_clear()
            .env("DEADLOCK_DB", &self.db.path)
            .output()
            .unwrap()
    }

    /// The report of a command that must succeed.
    fn report(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    }

    fn scope_line(&self, args: &[&str]) -> String {
        self.report(args).lines().next().unwrap().to_string()
    }

    /// Ask `service` what the command should have asked it.
    fn service<T>(&self, read: impl Fn(&Ctx<'_>) -> api::Result<T>) -> T {
        let (caches, config) = (Caches::default(), Config::default());
        let user_id = Some(ingest::accounts::DEFAULT_USER_ID);
        read(&Ctx { conn: &self.db.conn, now: SystemClock.now(), caches: &caches, config: &config, user_id }).unwrap()
    }
}

/// `report` with more arguments after its own.
fn with<'a>(report: &[&'a str], more: &[&'a str]) -> Vec<&'a str> {
    [report, more].concat()
}

/// A table line cut into columns of these widths, then the rest, without the padding.
fn cells(line: &str, widths: &[usize]) -> Vec<String> {
    let mut rest = line.chars();
    let mut cells: Vec<String> = widths.iter().map(|width| rest.by_ref().take(*width).collect()).collect();
    cells.push(rest.collect());
    cells.iter().map(|cell| cell.trim().to_string()).collect()
}

/// The lines below the one starting with `title`, up to the next blank line.
fn block<'a>(report: &'a str, title: &str) -> Vec<&'a str> {
    report.lines().skip_while(|line| !line.starts_with(title)).skip(1).take_while(|line| !line.is_empty()).collect()
}

fn percent(rate: Option<f64>) -> String {
    rate.map_or(String::new(), |rate| format!("{:.1}%", rate * 100.0))
}

fn number(value: Option<f64>) -> String {
    value.map_or(String::new(), |value| format!("{value:.2}"))
}

fn interval(fields: &MetricFields) -> String {
    fields.mean.map_or(String::new(), |_| format!("{}-{}", number(fields.ci_low), number(fields.ci_high)))
}

fn signed(delta: Option<f64>) -> String {
    delta.map_or(String::new(), |delta| format!("{delta:+.2}"))
}

// ── The layout ───────────────────────────────────────────────────────────────

/// Whole reports, byte for byte.
#[test]
fn reports_are_laid_out_as_recorded() {
    let world = World::fixed();
    let recorded: [(&[&str], &str); 7] = [
        (&["matchups"], include_str!("../golden/matchups.txt")),
        (&["performance"], include_str!("../golden/performance.txt")),
        (&["laning"], include_str!("../golden/laning.txt")),
        (&["trends", "--window-games", "4"], include_str!("../golden/trends_rolling.txt")),
        (&["trends", "--mode", "calendar", "--granularity", "month"], include_str!("../golden/trends_calendar.txt")),
        (&["deaths"], include_str!("../golden/deaths.txt")),
        (&["skill-order", "--hero", "7"], include_str!("../golden/skill_order.txt")),
    ];
    for (args, expected) in recorded {
        assert_eq!(world.report(args), expected, "{args:?}");
    }
}

#[test]
fn a_new_database_prints_only_the_empty_report() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("new/tracker.db");
    let world = World::fixed();
    let nouns =
        ["matchup data meets", "performance data meets", "laning data meets", "trend data meets", "deaths data meets"];
    for (report, noun) in REPORTS.iter().zip(nouns) {
        let out = world.report(&with(report, &["--db", path.to_str().unwrap()]));
        let lines: Vec<_> = out.lines().collect();
        assert_eq!(lines.len(), 3, "{out}");
        assert!(lines[2].starts_with(&format!("No {noun} this scope yet. Ingest more matches or ")), "{out}");
    }
    assert!(path.exists());
}

#[test]
fn skill_order_describes_without_a_verdict() {
    let out = World::fixed().report(&["skill-order", "--hero", "7"]);
    assert!(out.contains("Splatter") && out.contains("Opening (first 4)"));
    assert!(!out.contains("Verdict"));

    let unplayed = World::fixed().report(&["skill-order", "--hero", "9"]);
    assert!(unplayed.contains("(no games with a full opening)"));
    assert!(unplayed.contains("split hidden"));
}

#[test]
fn bad_arguments_are_refused() {
    let world = World::fixed();
    let cases: [(&[&str], i32, &str); 6] = [
        (&["matchups", "--date-window", "last-week"], 2, "invalid value 'last-week'"),
        (&["matchups", "--compare-to", "two-above"], 2, "invalid value 'two-above'"),
        (&["trends", "--mode", "sideways"], 2, "invalid value 'sideways'"),
        (&["skill-order"], 2, "--hero"),
        (&[], 2, "Usage"),
        (&["matchups", "--era", "1,x"], 1, "\"x\" is not an era id"),
    ];
    for (args, code, message) in cases {
        let output = world.run(args);
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(message), "{args:?}: {stderr}");
    }
}

// ── The numbers are the API's ────────────────────────────────────────────────

#[test]
fn matchups_match_the_api() {
    let world = World::fixed();
    let rows = world.service(|ctx| matchups(ctx, &Scope { min_games: 1, ..Scope::default() }, None));
    let out = world.report(&["matchups", "--min-games", "1"]);
    let lines = block(&out, "Enemy");
    assert_eq!((rows.len(), lines.len()), (2, 2));
    for (row, line) in rows.iter().zip(lines) {
        let stats = &row.stats;
        let expected = [
            row.enemy_hero_name.chars().take(15).collect::<String>(),
            row.games.to_string(),
            row.wins.to_string(),
            percent(stats.winrate),
            format!("{}-{}", percent(Some(stats.ci_low)), percent(Some(stats.ci_high))),
            percent(stats.global_rate),
            stats.delta.map_or(String::new(), |delta| format!("{:+.1}", delta * 100.0)),
        ];
        assert_eq!(cells(line, &[16, 4, 4, 8, 16, 9, 9])[..7], expected);
    }
}

fn assert_metric_tables(out: &str, rows: &[MetricsRow]) {
    assert_eq!(out.matches("\n== ").count(), rows.len());
    for row in rows {
        let title = row.hero.hero_name.as_deref().unwrap_or("Overall");
        let lines = block(out, &format!("== {title} ({} games", row.games));
        assert_eq!(lines.len(), row.metrics.len() + 1); // and the column names
        for (metric, line) in row.metrics.iter().zip(&lines[1..]) {
            let fields = &metric.fields;
            let expected = [
                metric.label.chars().take(21).collect::<String>(),
                fields.games.to_string(),
                number(fields.mean),
                interval(fields),
                number(fields.baseline_mean),
                signed(fields.delta),
            ];
            assert_eq!(cells(line, &[22, 4, 12, 22, 12, 10])[..6], expected);
        }
    }
}

#[test]
fn performance_matches_the_api() {
    let world = World::fixed();
    let rows = world.service(|ctx| performance(ctx, &Scope::default())).rows;
    assert_eq!(rows.len(), 3);
    assert_metric_tables(&world.report(&["performance"]), &rows);
}

#[test]
fn laning_matches_the_api() {
    let world = World::fixed();
    let rows = world.service(|ctx| laning(ctx, &Scope::default()));
    assert_eq!(rows.len(), 3);
    assert_metric_tables(&world.report(&["laning"]), &rows);
}

/// Two enemies in one match are two rows but one game.
#[test]
fn the_matchups_header_counts_matches_not_rows() {
    let world = World::fixed();
    world.exec(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, lane, kills, deaths, won)
         SELECT match_id, 3, 902, ?, 1, 3, 0, 0, 0 FROM matches WHERE match_id BETWEEN 100 AND 111",
        [LONG_NAME],
    );
    assert_eq!(world.scope_line(&["matchups"]), "Matchups - Normal, all eras, all ranks (15 games)");
    assert_eq!(
        world.scope_line(&["matchups", "--hero", "7"]),
        "Matchups - hero 7, Normal, all eras, all ranks (12 games)"
    );
}

#[test]
fn in_lane_matchups_match_the_api() {
    let world = World::fixed();
    // Against Lash in another lane in every game on this hero of mine.
    world.exec("UPDATE match_players SET lane = 5 WHERE player_slot = 2 AND match_id >= 200 AND match_id < 300", []);
    let rows = world.service(|ctx| matchups(ctx, &Scope { in_lane: true, ..Scope::default() }, None));
    let out = world.report(&["matchups", "--in-lane"]);
    assert!(out.starts_with("Matchups - in lane, Normal, all eras, all ranks (12 games)"), "{out}");
    let games: Vec<_> = block(&out, "Enemy").iter().map(|line| cells(line, &[16, 4])[1].clone()).collect();
    assert_eq!(games, rows.iter().map(|row| row.games.to_string()).collect::<Vec<_>>());
    assert_eq!(rows.iter().map(|row| row.games).sum::<i64>(), 12);
}

#[test]
fn trends_match_the_api() {
    let world = World::fixed();
    let result = world.service(|ctx| trends(ctx, &Scope::default(), "calendar", "week", 20, None));
    let out = world.report(&["trends", "--mode", "calendar", "--granularity", "week"]);
    assert!(out.starts_with("Trends (calendar/week) - "));
    assert_eq!(out.matches("\n== ").count(), result.metrics.len());
    for metric in &result.metrics {
        let show = if metric.key == "win_rate" { percent } else { number };
        let baseline = metric.baseline.map_or("no baseline".to_string(), |value| show(Some(value)));
        let lines = block(&out, &format!("== {} (baseline {baseline}", metric.label));
        assert_eq!(lines.len(), metric.points.len() + 1);
        for (point, line) in metric.points.iter().zip(&lines[1..]) {
            let flag = if point.enough_data { "" } else { "(thin)" };
            let label: String = point.label.chars().take(13).collect();
            assert_eq!(cells(line, &[14, 4, 10]), [&label, &point.n.to_string(), &show(point.value), flag]);
        }
    }
}

#[test]
fn deaths_match_the_api() {
    let world = World::fixed();
    let era = ERA_A.to_string();
    let result = world.service(|ctx| death_patterns(ctx, &Scope { era_ids: Some(vec![ERA_A]), ..Scope::default() }));
    let out = world.report(&["deaths", "--account", "1", "--era", &era]);
    assert!(out.lines().next().unwrap().ends_with(&format!("({} games)", result.games)));

    let name = |name: &str| name.chars().take(15).collect::<String>();
    let killers = &block(&out, "Deaths by enemy hero")[1..];
    assert_eq!(killers.len(), result.by_enemy_hero.len());
    for (row, line) in result.by_enemy_hero.iter().zip(killers) {
        let expected = [name(&row.enemy_hero_name), row.games_faced.to_string(), row.deaths.to_string()];
        assert_eq!(cells(line, &[16, 7, 8])[..3], expected);
    }
    let sources = &block(&out, "Damage taken by enemy hero")[1..];
    assert_eq!(sources.len(), result.by_damage_source.len());
    for (row, line) in result.by_damage_source.iter().zip(sources) {
        let expected = [name(&row.enemy_hero_name), row.games_faced.to_string(), number(Some(row.avg_per_game))];
        assert_eq!(cells(line, &[16, 7, 12])[..3], expected);
    }
    let bins = &block(&out, "Death timing vs the field")[1..];
    assert_eq!(bins.len(), result.timeline.len());
    for (bin, line) in result.timeline.iter().zip(bins) {
        let fields = &bin.fields;
        let expected = [
            bin.label.clone(),
            bin.deaths.to_string(),
            number(fields.mean),
            interval(fields),
            number(fields.baseline_mean),
            signed(fields.delta),
        ];
        assert_eq!(cells(line, &[10, 7, 9, 18, 10, 9])[..6], expected);
    }
}

// ── The date window ──────────────────────────────────────────────────────────

#[test]
fn every_report_prints_the_window_it_applied() {
    let world = World::recent();
    for report in REPORTS {
        let label = || {
            let now = SystemClock.now();
            format!(
                "all eras, last 30 days ({} to {} UTC, baselines cover eras {ERA_A},{ERA_B} in full)",
                (now - 30 * DAY).date_naive(),
                now.date_naive()
            )
        };
        let before = label();
        let line = world.scope_line(&with(report, &["--date-window", "last-30-days"]));
        // Midnight may pass while the command runs.
        assert!(line.contains(&before) || line.contains(&label()), "{line}");
        assert!(!world.scope_line(report).contains("days"));
    }
}

#[test]
fn numbers_in_a_window_match_the_api() {
    let world = World::recent();
    let scope = Scope { date_window: Some(DateWindow::Last30Days), ..Scope::default() };
    let rows = world.service(|ctx| matchups(ctx, &scope, None));
    let lash = rows.iter().find(|row| row.enemy_hero_id == LASH).unwrap();

    let out = world.report(&["matchups", "--date-window", "last-30-days"]);
    assert!(out.contains("(9 games)"));
    // Two games in era A (45%) and two in era B (75%), not the all-time baseline of 52.5%.
    assert_eq!((lash.games, lash.left_out_games), (4, 3));
    assert_eq!(percent(lash.stats.global_rate), "60.0%");
    assert!(block(&out, "Enemy")[0].contains("60.0%"));
    assert!(out.contains("without a baseline: Lash 3"));
    assert!(
        world
            .report(&["performance", "--date-window", "last-30-days"])
            .contains("== Overall (9 games, 3 without a baseline left out) ==")
    );
}

#[test]
fn since_return_says_why_it_filters_nothing() {
    let world = World::recent();
    let mine = world.scope_line(&["deaths", "--date-window", "since-return"]);
    assert!(mine.contains("since return (no break of 30+ days, all dates)"), "{mine}");
    let account = UNTRACKED.to_string();
    let untracked = world.scope_line(&["deaths", "--account", &account, "--date-window", "since-return"]);
    assert!(untracked.contains("since return (match history not tracked, all dates)"), "{untracked}");
}

#[test]
fn eras_outside_the_window_are_pointed_out() {
    let era = OLD.to_string();
    let line = World::recent().scope_line(&["deaths", "--era", &era, "--date-window", "last-30-days"]);
    assert!(line.contains("eras 1, last 30 days (") && line.contains("no selected era overlaps these dates"), "{line}");
}

// ── The comparison group ─────────────────────────────────────────────────────

#[test]
fn every_report_prints_the_group_it_compared_with() {
    let world = World::fixed();
    for report in REPORTS {
        let line = world.scope_line(&with(report, &["--compare-to", "bracket-above"]));
        assert!(line.contains("all ranks, vs badge 50-59 (one bracket above)"), "{line}");
        assert!(!world.scope_line(report).contains("bracket above"));
    }
}

#[test]
fn no_comparison_is_explained() {
    let world = World::fixed();
    let line = |args: &[&str]| world.scope_line(&with(args, &["--compare-to", "bracket-above"]));
    assert!(line(&["matchups", "--game-mode", "4"]).contains("no comparison (Street Brawl has no ranks)"));
    world.rank(Some(115));
    assert!(line(&["matchups"]).contains("no comparison (already in the top bracket)"));
    world.rank(None);
    assert!(line(&["matchups"]).contains("no comparison (no current rank known)"));
}

#[test]
fn numbers_against_the_bracket_above_match_the_api() {
    let world = World::fixed();
    let scope = Scope { compare_to: Some(CompareTo::BracketAbove), ..Scope::default() };
    let rows = world.service(|ctx| performance(ctx, &scope)).rows;
    let kills = rows[0].metrics.iter().find(|metric| metric.key == "kills").unwrap();
    assert_eq!(kills.fields.baseline_mean, Some(10.0)); // only the 50-59 games

    let out = world.report(&["performance", "--compare-to", "bracket-above"]);
    let line = out.lines().find(|line| line.starts_with("Kills")).unwrap();
    assert_eq!(cells(line, &[22, 4, 12, 22, 12, 10])[4], "10.00");
}

/// A range is moved out to whole brackets, and the scope line shows the one used.
#[test]
fn a_rank_range_is_printed_as_it_was_applied() {
    let line = World::fixed().scope_line(&["matchups", "--badge-min", "43", "--badge-max", "51"]);
    assert_eq!(line, "Matchups - Normal, all eras, badge 40-59 (15 games)");
}
