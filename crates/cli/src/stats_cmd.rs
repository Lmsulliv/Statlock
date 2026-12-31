//! `statlock stats`: the statistics screens as plain tables.
//!
//! Every number comes from `api::service`, the code behind the web pages, so the two
//! can't disagree. The tables are ASCII, for any terminal, and each one starts with the
//! scope it was computed for.

use std::io::Write;
use std::path::PathBuf;

use api::cache::Caches;
use api::scope::{
    CompareTo, DEFAULT_MIN_GAMES, DateWindow, FULL_BADGE_MAX, FULL_BADGE_MIN, GAME_MODE_NORMAL, NoComparison, NoWindow,
    Scope, parse_era_ids,
};
use api::service::deaths::{DeathPatterns, death_patterns};
use api::service::matchups::{MatchupRow, matchup_matches, matchups};
use api::service::metrics::{MetricFields, MetricsRow, RowScope, laning, performance};
use api::service::scoping::resolve_scope;
use api::service::skill_order::{SkillFacts, SkillOrder, hero_skill_order};
use api::service::trends::{TrendMetric, TrendMode, Trends, trends};
use api::{Ctx, Result};
use clap::{Args, Subcommand};
use ingest::accounts::DEFAULT_USER_ID;
use stats::Verdict;
use stats::sessions::RETURN_GAP_S;
use stats::trends::TRENDS_WINDOW_DEFAULT;
use tracker::config::Config;
use tracker::time::Clock;

use crate::CliResult;
use crate::db_cmd::open_migrated;

#[derive(Args)]
pub struct StatsArgs {
    #[command(subcommand)]
    command: StatsCommand,
}

#[derive(Subcommand)]
enum StatsCommand {
    /// Your record against each enemy hero
    Matchups {
        /// Only games on this hero of yours
        #[arg(long, allow_negative_numbers = true)]
        hero: Option<i64>,
        /// Only enemies you laned against
        #[arg(long)]
        in_lane: bool,
        #[command(flatten)]
        scope: ScopeArgs,
    },
    /// Your average numbers per game, by hero
    Performance {
        #[command(flatten)]
        scope: ScopeArgs,
    },
    /// Your numbers at the end of the laning phase, by hero
    Laning {
        #[command(flatten)]
        scope: ScopeArgs,
    },
    /// Performance over time
    Trends {
        /// Rolling average or calendar buckets
        #[arg(long, value_parser = ["rolling", "calendar"], default_value = "rolling")]
        mode: String,
        /// Calendar bucket size (with --mode calendar)
        #[arg(long, value_parser = ["week", "month"], default_value = "week")]
        granularity: String,
        /// Games in each rolling average (with --mode rolling)
        #[arg(long, default_value_t = TRENDS_WINDOW_DEFAULT, allow_negative_numbers = true)]
        window_games: i64,
        /// Only games on this hero of yours
        #[arg(long, allow_negative_numbers = true)]
        hero: Option<i64>,
        #[command(flatten)]
        scope: ScopeArgs,
    },
    /// Who kills you, and when in the game
    Deaths {
        #[command(flatten)]
        scope: ScopeArgs,
    },
    /// Your usual ability order on a hero
    SkillOrder {
        /// The hero to summarize
        #[arg(long, allow_negative_numbers = true)]
        hero: i64,
        #[command(flatten)]
        scope: ScopeArgs,
    },
}

/// What every report takes: the command-line form of the API's scope parameters.
#[derive(Args)]
struct ScopeArgs {
    /// Path to the SQLite database [default: $DEADLOCK_DB, else data/tracker.db]
    #[arg(long)]
    db: Option<PathBuf>,
    /// Account ID [default: your own]
    #[arg(long, allow_negative_numbers = true)]
    account: Option<i64>,
    /// Comma-separated era IDs, or 'all'
    #[arg(long)]
    era: Option<String>,
    /// Only matches in this window [default: any time]
    #[arg(long, value_parser = DateWindow::NAMES)]
    date_window: Option<String>,
    /// Who the baselines describe [default: the same rank range]
    #[arg(long, value_parser = CompareTo::NAMES)]
    compare_to: Option<String>,
    #[arg(long, default_value_t = FULL_BADGE_MIN, allow_negative_numbers = true)]
    badge_min: i64,
    #[arg(long, default_value_t = FULL_BADGE_MAX, allow_negative_numbers = true)]
    badge_max: i64,
    #[arg(long, default_value_t = DEFAULT_MIN_GAMES, allow_negative_numbers = true)]
    min_games: i64,
    /// '1' for Normal, '4' for Street Brawl
    #[arg(long, default_value = GAME_MODE_NORMAL)]
    game_mode: String,
}

impl ScopeArgs {
    fn scope(self) -> Result<Scope> {
        let scope = Scope {
            account_id: self.account,
            era_ids: parse_era_ids(self.era.as_deref())?,
            badge_min: self.badge_min,
            badge_max: self.badge_max,
            min_games: self.min_games,
            game_mode: self.game_mode,
            date_window: self.date_window.as_deref().and_then(DateWindow::parse),
            compare_to: self.compare_to.as_deref().and_then(CompareTo::parse),
            ..Scope::default()
        };
        scope.validated()
    }
}

pub fn run(out: &mut dyn Write, args: StatsArgs, config: &Config, clock: &dyn Clock) -> CliResult {
    let mut report = |args: ScopeArgs, render: &dyn Fn(&Ctx<'_>, &Scope) -> Result<String>| {
        print_report(out, args, config, clock, render)
    };
    match args.command {
        StatsCommand::Matchups { hero, in_lane, scope } => report(scope, &|ctx, scope| {
            let scope = &Scope { in_lane, ..scope.clone() };
            let header = hero_scope_label("Matchups", scope, hero, matchup_matches(ctx, scope, hero)?);
            Ok(render_matchups(&matchups(ctx, scope, hero)?, header))
        }),
        StatsCommand::Performance { scope } => report(scope, &|ctx, scope| {
            Ok(render_metrics(&performance(ctx, scope)?.rows, scope, "Performance", "performance data"))
        }),
        StatsCommand::Laning { scope } => {
            report(scope, &|ctx, scope| Ok(render_metrics(&laning(ctx, scope)?, scope, "Laning", "laning data")))
        }
        StatsCommand::Trends { mode, granularity, window_games, hero, scope } => report(scope, &|ctx, scope| {
            Ok(render_trends(&trends(ctx, scope, &mode, &granularity, window_games, hero)?, scope))
        }),
        StatsCommand::Deaths { scope } => {
            report(scope, &|ctx, scope| Ok(render_deaths(&death_patterns(ctx, scope)?, scope)))
        }
        StatsCommand::SkillOrder { hero, scope } => {
            report(scope, &|ctx, scope| Ok(render_skill_order(&hero_skill_order(ctx, scope, hero)?, scope)))
        }
    }
}

/// Print one report. The scope's dates and comparison group are worked out first, so the
/// header names the ones the numbers use.
fn print_report(
    out: &mut dyn Write,
    args: ScopeArgs,
    config: &Config,
    clock: &dyn Clock,
    render: &dyn Fn(&Ctx<'_>, &Scope) -> Result<String>,
) -> CliResult {
    // The report is the only output, so what the migration did is not printed.
    let conn = open_migrated(&mut std::io::sink(), args.db.as_deref().unwrap_or(&config.db_path))?;
    let caches = Caches::default();
    let ctx = Ctx { conn: &conn, now: clock.now(), caches: &caches, config, user_id: Some(DEFAULT_USER_ID) };
    let scope = resolve_scope(&ctx, &args.scope()?)?;
    writeln!(out, "{}", render(&ctx, &scope)?)?;
    Ok(())
}

// ── The scope line ───────────────────────────────────────────────────────────

/// The game mode, dates and ranks, as every report names them.
fn scope_label(scope: &Scope) -> String {
    let mode = match scope.game_mode.as_str() {
        "1" => "Normal".to_string(),
        "4" => "Street Brawl".to_string(),
        other => format!("mode {other}"),
    };
    format!("{mode}, {}, {}", when_label(scope), badge_label(scope))
}

/// The scope line of the reports that count games by hero.
fn hero_scope_label(report: &str, scope: &Scope, hero_id: Option<i64>, games: i64) -> String {
    let hero = hero_id.map(|id| format!("hero {id}, ")).unwrap_or_default();
    let lane = if scope.in_lane { "in lane, " } else { "" };
    format!("{report} - {hero}{lane}{} ({games} games)", scope_label(scope))
}

/// The selected eras and the date window, with the dates it stands for today.
fn when_label(scope: &Scope) -> String {
    let era = scope.era_ids.as_ref().map_or("all eras".to_string(), |ids| format!("eras {}", id_list(ids)));
    let (Some(preset), Some(window)) = (scope.date_window, &scope.resolved_window) else { return era };
    let detail = match window.date_from {
        Ok(from) => format!("{from} to {} UTC, {}", window.date_to, baseline_label(scope)),
        Err(NoWindow::NoBreak) => format!("no break of {}+ days, all dates", RETURN_GAP_S / (24 * 60 * 60)),
        Err(NoWindow::Untracked) => "match history not tracked, all dates".to_string(),
    };
    format!("{era}, {} ({detail})", preset.as_str().replace('-', " "))
}

/// The eras the baselines cover: whole ones, so more than the window.
fn baseline_label(scope: &Scope) -> String {
    match scope.baseline_era_ids() {
        None => "baselines cover all time".to_string(),
        Some([]) => "no selected era overlaps these dates".to_string(),
        Some(ids) => format!("baselines cover eras {} in full", id_list(ids)),
    }
}

/// The rank range, and whom the baselines describe when that is someone else.
fn badge_label(scope: &Scope) -> String {
    let badge = if scope.is_full_badge_range() {
        "all ranks".to_string()
    } else {
        format!("badge {}-{}", scope.badge_min, scope.badge_max)
    };
    match scope.resolved_comparison.map(|comparison| comparison.badges) {
        None => badge,
        Some(Ok((min, max))) => format!("{badge}, vs badge {min}-{max} (one bracket above)"),
        Some(Err(reason)) => format!("{badge}, no comparison ({})", no_comparison_label(reason)),
    }
}

fn no_comparison_label(reason: NoComparison) -> &'static str {
    match reason {
        NoComparison::TopBracket => "already in the top bracket",
        NoComparison::NoRank => "no current rank known",
        NoComparison::StreetBrawl => "Street Brawl has no ranks",
    }
}

fn id_list(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

// ── Table cells ──────────────────────────────────────────────────────────────

fn verdict_label(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::ClearStrength => "STRENGTH",
        Verdict::LeaningStrength => "strength?",
        Verdict::NotEnoughData => "-",
        Verdict::LeaningWeakness => "weakness?",
        Verdict::ClearWeakness => "WEAKNESS",
    }
}

fn percent(rate: Option<f64>) -> String {
    rate.map(|rate| format!("{:.1}%", rate * 100.0)).unwrap_or_default()
}

fn number(value: Option<f64>) -> String {
    value.map(|value| format!("{value:.2}")).unwrap_or_default()
}

fn signed(delta: Option<f64>) -> String {
    delta.map(|delta| format!("{delta:+.2}")).unwrap_or_default()
}

/// A mean's interval; empty when there is no mean.
fn interval(fields: &MetricFields) -> String {
    if fields.mean.is_none() {
        return String::new();
    }
    format!("{}-{}", number(fields.ci_low), number(fields.ci_high))
}

/// Cut a name so that a space is left before the next column.
fn clip(name: &str, chars: usize) -> String {
    name.chars().take(chars).collect()
}

/// The report for a scope with nothing in it.
fn empty_report(header: &str, noun: &str) -> String {
    format!("{header}\n\nNo {noun} meets this scope yet. Ingest more matches or widen the scope.")
}

// ── The reports ──────────────────────────────────────────────────────────────

fn render_matchups(rows: &[MatchupRow], header: String) -> String {
    if rows.is_empty() {
        return empty_report(&header, "matchup data");
    }
    let columns = format!(
        "{:<16}{:>4}{:>4}{:>8}{:>16}{:>9}{:>9}  Verdict",
        "Enemy", "G", "W", "Win%", "95% CI", "Global", "Delta"
    );
    let mut lines = vec![header, String::new(), columns];
    lines.extend(rows.iter().map(|row| {
        let stats = &row.stats;
        format!(
            "{:<16}{:>4}{:>4}{:>8}{:>16}{:>9}{:>9}  {}",
            clip(&row.enemy_hero_name, 15),
            row.games,
            row.wins,
            percent(stats.winrate),
            format!("{}-{}", percent(Some(stats.ci_low)), percent(Some(stats.ci_high))),
            percent(stats.global_rate),
            stats.delta.map(|delta| format!("{:+.1}", delta * 100.0)).unwrap_or_default(),
            verdict_label(stats.verdict),
        )
    }));
    let short: Vec<String> = rows
        .iter()
        .filter(|row| row.left_out_games > 0)
        .map(|row| format!("{} {}", row.enemy_hero_name, row.left_out_games))
        .collect();
    if !short.is_empty() {
        lines.extend([String::new(), format!("Games left out, on heroes without a baseline: {}", short.join(", "))]);
    }
    lines.join("\n")
}

/// ", 3 without a baseline left out", for games on heroes without a baseline.
fn left_out_label(games: i64) -> String {
    if games > 0 { format!(", {games} without a baseline left out") } else { String::new() }
}

/// Performance and Laning: a table per hero, all heroes together first.
fn render_metrics(rows: &[MetricsRow], scope: &Scope, screen: &str, noun: &str) -> String {
    let header = format!("{screen} - {}", scope_label(scope));
    if rows.is_empty() {
        return empty_report(&header, noun);
    }
    let mut lines = vec![header];
    for row in rows {
        let title = match row.scope {
            RowScope::Overall => "Overall",
            RowScope::Hero => row.hero.hero_name.as_deref().unwrap_or_default(),
        };
        lines.push(String::new());
        let left_out = row.metrics.iter().map(|metric| metric.fields.left_out_games).max().unwrap_or(0);
        lines.push(format!("== {title} ({} games{}) ==", row.games, left_out_label(left_out)));
        lines.push(format!(
            "{:<22}{:>4}{:>12}{:>22}{:>12}{:>10}  Verdict",
            "Metric", "n", "Mean", "95% CI", "Baseline", "Delta"
        ));
        lines.extend(row.metrics.iter().map(|metric| {
            let fields = &metric.fields;
            format!(
                "{:<22}{:>4}{:>12}{:>22}{:>12}{:>10}  {}",
                clip(metric.label, 21),
                fields.games,
                number(fields.mean),
                interval(fields),
                number(fields.baseline_mean),
                signed(fields.delta),
                verdict_label(fields.verdict),
            )
        }));
    }
    lines.join("\n")
}

fn render_trends(result: &Trends, scope: &Scope) -> String {
    let shape = match result.mode {
        TrendMode::Calendar => format!("calendar/{}", result.granularity),
        TrendMode::Rolling => format!("rolling/{}", result.window_games),
    };
    let header = format!("Trends ({shape}) - {}", scope_label(scope));
    if result.metrics.is_empty() {
        return empty_report(&header, "trend data");
    }
    let mut lines = vec![header];
    for metric in &result.metrics {
        lines.push(String::new());
        lines.extend(trend_lines(metric));
    }
    lines.join("\n")
}

fn trend_lines(metric: &TrendMetric) -> Vec<String> {
    let show = if metric.key == "win_rate" { percent } else { number };
    let baseline = if metric.baseline.is_some() { show(metric.baseline) } else { "no baseline".to_string() };
    let mut lines = vec![
        format!("== {} (baseline {baseline}{}) ==", metric.label, left_out_label(metric.left_out_games)),
        format!("{:<14}{:>4}{:>10}", "Bucket", "n", "Value"),
    ];
    lines.extend(metric.points.iter().map(|point| {
        let flag = if point.enough_data { "" } else { "  (thin)" };
        format!("{:<14}{:>4}{:>10}{flag}", clip(&point.label, 13), point.n, show(point.value))
    }));
    lines
}

/// Two rankings of raw counts, which carry no verdict, then the timing against the field.
fn render_deaths(result: &DeathPatterns, scope: &Scope) -> String {
    let header = format!("Deaths - {} ({} games)", scope_label(scope), result.games);
    if result.by_enemy_hero.is_empty() && result.timeline.is_empty() {
        return empty_report(&header, "deaths data");
    }
    let mut lines = vec![header, String::new(), "Deaths by enemy hero (raw counts, no verdict):".to_string()];
    lines.push(format!("{:<16}{:>7}{:>8}", "Enemy", "Faced", "Deaths"));
    lines.extend(
        result
            .by_enemy_hero
            .iter()
            .map(|row| format!("{:<16}{:>7}{:>8}", clip(&row.enemy_hero_name, 15), row.games_faced, row.deaths)),
    );

    lines.push(String::new());
    lines.push("Damage taken by enemy hero (gross avg/game, no verdict):".to_string());
    lines.push(format!("{:<16}{:>7}{:>12}", "Enemy", "Faced", "Avg/game"));
    lines.extend(result.by_damage_source.iter().map(|row| {
        let average = number(Some(row.avg_per_game));
        format!("{:<16}{:>7}{average:>12}", clip(&row.enemy_hero_name, 15), row.games_faced)
    }));

    lines.push(String::new());
    let left_out = left_out_label(result.timeline_left_out_games);
    lines.push(format!("Death timing vs the field (deaths per game by game-minute{left_out}):"));
    lines.push(format!(
        "{:<10}{:>7}{:>9}{:>18}{:>10}{:>9}  Verdict",
        "Bin", "Deaths", "Mean", "95% CI", "Baseline", "Delta"
    ));
    lines.extend(result.timeline.iter().map(|bin| {
        let fields = &bin.fields;
        format!(
            "{:<10}{:>7}{:>9}{:>18}{:>10}{:>9}  {}",
            bin.label,
            bin.deaths,
            number(fields.mean),
            interval(fields),
            number(fields.baseline_mean),
            signed(fields.delta),
            verdict_label(fields.verdict),
        )
    }));
    lines.join("\n")
}

fn render_skill_order(result: &SkillOrder, scope: &Scope) -> String {
    let mut lines = vec![
        hero_scope_label("Skill order", scope, Some(result.hero_id), result.overall.games),
        String::new(),
        "Skill order (descriptive -- what you did, not a verdict):".to_string(),
    ];
    lines.extend(skill_lines(&result.overall, ""));
    lines.push(String::new());
    match &result.split {
        None => lines.push("(Wins-vs-losses split hidden: needs enough games on each side.)".to_string()),
        Some(split) => {
            for (side, facts) in [("wins", &split.wins), ("losses", &split.losses)] {
                lines.push(format!("In {side} ({} games):", facts.games));
                lines.extend(skill_lines(facts, "  "));
            }
        }
    }
    lines.join("\n")
}

fn skill_lines(facts: &SkillFacts, indent: &str) -> [String; 2] {
    let opening = facts.opening.as_ref().map_or("(no games with a full opening)".to_string(), |opening| {
        let names: Vec<_> = opening.sequence.iter().map(|ability| ability.ability_name.as_str()).collect();
        format!("{}  ({}/{} games)", names.join(" -> "), opening.games, opening.considered)
    });
    let maxed = facts.first_maxed.as_ref().map_or("(no ability reached level 4)".to_string(), |maxed| {
        format!("{}  ({}/{} games)", maxed.ability.ability_name, maxed.games, maxed.considered)
    });
    [format!("{indent}Opening (first 4): {opening}"), format!("{indent}First maxed: {maxed}")]
}
