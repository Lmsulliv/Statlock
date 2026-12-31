// TypeScript mirror of the API response shapes (crates/api/src/service/). These are the
// exact field names the backend emits; the frontend renders them and never
// recomputes a statistic. If a field changes server-side, change it here too.

// Five confidence tiers (see crates/stats/src/lib.rs). "clear" = the 95% interval
// excludes the baseline; "leaning" = a softer 70%-band signal; otherwise none.
export type Verdict =
  | 'clear_strength'
  | 'leaning_strength'
  | 'not_enough_data'
  | 'leaning_weakness'
  | 'clear_weakness'

// Why a row has no verdict when the cause isn't the player's own sample
// (slice 0.5). 'thin_baseline': the population baseline has more than zero but
// fewer than stats.BASELINE_FLOOR games. The API always sends the field (null
// when there is no such reason); it is optional here only so older mock payloads
// stay valid.
// 'no_comparison' (slice 1.3): comparing with the bracket above, which has no
// games for this row (or doesn't exist).
// Why a row has no verdict when more of the player's own games would not fix it:
// - few_players: one or two other players make up most of the baseline
// - no_hero_baseline: an item without the field's record on the hero to judge it by
// - always_bought: an item with too few games without it
export type VerdictReason =
  | 'thin_baseline'
  | 'few_players'
  | 'no_comparison'
  | 'no_hero_baseline'
  | 'always_bought'
  | null

// How many more games before a verdict is possible: 0 once there are enough, null when
// more games would not help (the baseline is missing or thin).
export type GamesNeeded = number | null

/** The shared statistics block on every matchup/item row (_stat_fields). */
export interface StatFields {
  winrate: number | null // wins/games, or null when games == 0
  ci_low: number // Wilson 95% lower bound
  ci_high: number // Wilson 95% upper bound
  global_matches: number // baseline sample size for this scope
  global_rate: number | null // baseline win rate, null when no baseline
  adjusted_rate: number | null // shrinkage estimate toward the baseline
  delta: number | null // adjusted_rate - global_rate (shrinkage-adjusted)
  raw_delta: number | null // winrate - global_rate (plain personal vs global)
  verdict: Verdict
  verdict_reason?: VerdictReason // always null on self-baselined rows
}

export interface MatchupRow extends StatFields {
  enemy_hero_id: number
  enemy_hero_name: string
  enemy_hero_image_url: string | null
  // The games that can be compared, and the wins in them. `left_out_games` more were on
  // heroes that have no baseline against this enemy.
  games: number
  wins: number
  left_out_games?: number
  // Raw kill counts vs this enemy hero across the games faced (not a rate, no
  // confidence interval). Totals over every game, left out or not.
  kills_by_them_on_you: number
  kills_by_you_on_them: number
}

// One game behind a matchup row (api/service.matchup_games).
export interface MatchupGame {
  match_id: number
  start_time: string
  won: boolean | null
  kills: number | null
  deaths: number | null
  assists: number | null
  duration_s: number | null
}

// ── Performance (api/service.performance) ────────────────────────────────────

// One continuous metric (net worth/min, kills, deaths, ...) for one scope row.
// `games` is the non-null sample size the stat rests on (sparse metrics like
// healing can be 0 even when the scope has matches). Means are on the metric's
// own scale, not 0..1; ci bounds are null when the sample is too thin for an
// interval. `verdict` is already direction-aware server-side: for a metric where
// lower is better (deaths), beating the baseline reads as a strength.
export interface MetricField {
  key: string
  label: string
  higher_is_better: boolean
  games: number
  mean: number | null
  ci_low: number | null // 95% t-interval lower bound
  ci_high: number | null
  baseline_mean: number | null // population mean, null when no baseline
// The baseline is weighted to the player's own heroes and eras, and this is what that is
  // worth in games.
  baseline_games: number
  baseline_players?: number | null // the same in equal players; null when not known
  left_out_games?: number // games on heroes nobody else played, in neither mean
  delta: number | null // mean - baseline_mean, in metric units
  verdict: Verdict
  verdict_reason?: VerdictReason
  // The server's sort key for the digest's habits; never a number to display.
  priority?: number | null
  games_needed?: GamesNeeded
}

// One scope row: the "overall" row (hero_id null) or one hero. The metrics list
// is in the canonical server order; `games` is the match count for the scope.
export interface PerformanceRow {
  scope: 'overall' | 'hero'
  hero_id: number | null
  hero_name: string | null
  hero_image_url: string | null
  games: number
  metrics: MetricField[]
}

// /api/performance wraps the rows in a provisional flag (true when any
// contributing match is still a discovery summary awaiting full metadata). The
// population baseline itself is always metadata-only.
export interface PerformanceResponse {
  provisional: boolean
  rows: PerformanceRow[]
}

// Early-game (laning) report rows are structurally identical to performance rows
// (a metrics list of MetricField), just a different metric set: net worth, last
// hits, and denies at the lane-end mark. Same renderer, same honesty machinery.
export type LaningRow = PerformanceRow

// ── Death patterns (api/service.death_patterns) ──────────────────────────────

// One enemy hero in the death ranking: raw deaths you suffered to it plus the
// games you faced it, across the scope. No verdict/interval — there is no stored
// per-matchup death baseline, so (like the match-detail kill trades) these are
// honest raw counts, never a fabricated comparison.
export interface DeathByEnemyHero {
  enemy_hero_id: number
  enemy_hero_name: string
  enemy_hero_image_url: string | null
  deaths: number
  games_faced: number
}

// One game-minute bin of the death timeline. `deaths` is the raw total in the
// bin; the rest are the continuous-metric block (_metric_fields): `mean` is your
// deaths per game in the bin, compared to the live population `baseline_mean`.
// `verdict` is direction-aware server-side — fewer deaths than the field reads as
// a strength — and is not_enough_data when there is no population to compare to.
export interface DeathTimelineBin {
  minute: number
  label: string
  deaths: number
  games: number
  mean: number | null
  ci_low: number | null
  ci_high: number | null
  baseline_mean: number | null
  baseline_games: number
  delta: number | null
  verdict: Verdict
  verdict_reason?: VerdictReason
}

// One enemy hero in the damage ranking: how much GROSS damage it dealt you,
// averaged per game you faced it. From damage_matrix (pre-mitigation), so it's a
// raw relative ranking with no verdict — there is no honest baseline because the
// gross total doesn't reconcile with net damage taken (see api-findings).
export interface DamageByEnemyHero {
  enemy_hero_id: number
  enemy_hero_name: string
  enemy_hero_image_url: string | null
  total_damage: number
  games_faced: number
  avg_per_game: number
}

export interface DeathPatternsResponse {
  by_enemy_hero: DeathByEnemyHero[]
  by_damage_source: DamageByEnemyHero[]
  timeline: DeathTimelineBin[]
  timeline_left_out_games?: number // games on heroes nobody else played, not in the timeline
  total_deaths: number // timed deaths placed on the timeline (untimed excluded)
  games: number
}

// ── Trends (api/service.trends) ──────────────────────────────────────────────

// One point of a metric's time series: a calendar bucket (week/month) or a
// rolling-window position. `value` is a win rate (0..1) for win_rate, else the
// metric's mean on its own scale; `n` is that point's sample size. `enough_data`
// is the honesty floor (n >= VERDICT_FLOOR): a thin window/bucket reads
// not-enough-data, and the frontend greys it and breaks the trend line.
export interface TrendPoint {
  label: string
  n: number
  value: number | null
  ci_low: number | null
  ci_high: number | null
  baseline?: number | null // what this point's own games are compared with
  enough_data: boolean
}

// One metric's whole series. `baseline` is the single reference line drawn under
// the sparkline: the account's overall win rate for win_rate, the live
// population mean for the continuous metrics (null when there is no baseline).
export interface TrendMetric {
  key: string
  label: string
  higher_is_better: boolean
  // False when the scope's game mode never measures this stat (Street Brawl's
  // denies): the card says "not tracked" instead of showing a number or a dash.
  tracked: boolean
  baseline: number | null // of the latest point that has a value
  baseline_games: number // the sample behind `baseline`
  left_out_games?: number // games on heroes nobody else played, which no point counts
  // The server's call on the latest point that has a value.
  verdict: Verdict
  verdict_reason: VerdictReason
  points: TrendPoint[]
}

export interface TrendsResponse {
  mode: 'rolling' | 'calendar'
  granularity: 'week' | 'month'
  window_games: number
  // True when any contributing match is still a discovery summary awaiting full
  // metadata; the UI badges the result as "will improve" and re-polls.
  provisional: boolean
  metrics: TrendMetric[]
}

// ── Tilt (api/service.tilt) ──────────────────────────────────────────────────

// One bucket of the tilt tables. Carries the same StatFields as a matchup row,
// but here `global_rate`/`global_matches` are the account's OWN overall in-scope
// rate (the "you vs your usual self" baseline), not a population baseline. Each
// row is exactly one of a session-index bucket (`index`) or a loss-streak bucket
// (`streak`); `label` is the server's display string ("1".."6+", "0 losses"..).
export interface TiltBucket extends StatFields {
  label: string
  games: number
  wins: number
  capped: boolean // true for the folded "6+" / "3+" tail bucket
  index?: number // session-index buckets only
  streak?: number // loss-streak buckets only
}

export interface TiltResponse {
  by_session_index: TiltBucket[]
  by_loss_streak: TiltBucket[]
  overall: { games: number; wins: number; winrate: number | null }
  sessions: number
  session_gap_hours: number
  // True when any contributing match is still a discovery summary awaiting full
  // metadata (tilt reads win/loss + match time, which a summary already carries).
  provisional: boolean
}

// ── Recurring players (api/service.recurring_players) ────────────────────────

// One other real player who keeps sharing your matches. Carries the same
// StatFields as a matchup/tilt row, but `global_rate`/`global_matches` are your
// OWN win rate over the same match set (overall, or on the filtered hero), the
// "you vs your usual self" baseline. `display_name` is resolved server-side
// (manual label > Steam persona > bare account id); the UI keeps a defensive
// fallback to the id in case it is ever absent.
export interface RecurringPlayer extends StatFields {
  account_id: number
  display_name: string | null
  games: number
  wins: number
}

export interface RecurringPlayersResponse {
  teammates: RecurringPlayer[] // win rate WITH them
  opponents: RecurringPlayer[] // win rate AGAINST them
  overall: { games: number; wins: number; winrate: number | null }
  min_co_occurrence: number // shared games needed to be listed at all
  hero_id: number | null // set when the baseline is hero-filtered
}

export interface PlayedHero {
  hero_id: number
  name: string
  image_url: string | null
}

// One hero's win/loss record (api/service.hero_records). Carries the same
// StatFields as a tilt/recurring row: `global_rate`/`global_matches` are the
// account's OWN overall in-scope rate, the "you vs your usual self" baseline.
// `provisional` is per-hero (true while any contributing match is still a
// discovery summary); the response's top-level flag is the OR across heroes.
export interface HeroRecord extends StatFields {
  hero_id: number
  hero_name: string
  hero_image_url: string | null
  games: number
  wins: number
  provisional: boolean
  games_needed?: GamesNeeded
}

export interface HeroRecordsResponse {
  provisional: boolean
  heroes: HeroRecord[]
}

// A rank's name at the eras or matches it describes. The ladder was renamed once, so a
// span that covers both sides also carries the older name and when it changed.
export interface RankName {
  name: string | null // null for badges 0-9: games with no recorded rank
  earlier_name: string | null // null unless this rank was renamed inside the span
  renamed_at: string | null
}

export interface Rank extends RankName {
  tier: number // 0 Obscurus .. 11 Eternus
  name: string
  color: string | null
  badge_url: string // derived server-side from the tier
}

// A tracked account, for the account switcher in the ScopeBar and the Accounts
// screen (where it's added via the importer and named via inline rename).
// display_name is resolved server-side (manual label > Steam persona > id), so
// the switcher shows the same name as the rest of the app.
export interface TrackedAccount {
  account_id: number
  display_name: string | null
  is_self: boolean
}

// The viewer's identity (GET /api/auth/me). `auth_enabled` reflects whether Steam
// login is configured at all (DEADLOCK_BASE_URL): when false the app is in local
// single-user mode and shows no login controls. `authenticated` is true only when
// a real session is present. When logged in, account_id is the user's self account
// and display_name its resolved name.
export interface Me {
  auth_enabled: boolean
  authenticated: boolean
  user_id: number | null
  account_id: number | null
  display_name: string | null
  // The viewer's own profile-privacy flag. null when they have no verified Steam
  // account (anonymous, or auth off) -- the privacy control then never renders.
  profile_private: boolean | null
  // The account id the logged-out landing highlights as a live demo, or null
  // when DEMO_ACCOUNT_ID isn't configured or that account is private (the demo
  // button then never renders).
  demo_account_id: number | null
  // Whether the viewer may change the eras, which all users share.
  is_admin: boolean
}

// PUT /api/accounts/{id}/privacy: the flag as stored.
export interface ProfilePrivacy {
  account_id: number
  private: boolean
}

// A public, label-free profile header (GET /api/players/{id}/profile) for the
// shareable /player/:accountId route. display_name resolves persona > bare id and
// never anyone's private label. has_data is false for an account we hold nothing
// for, so the route shows a friendly "not tracked here" page instead of empty
// screens.
export interface PlayerProfile {
  account_id: number
  display_name: string
  current_rank: CurrentRank | null
  // So the header can say which season current_rank is from.
  seasons: RankedSeason[]
  has_data: boolean
}

// The body returned by the rename writes (PUT/DELETE /api/accounts/{id}/name):
// the account and its now-effective resolved name (the label just set, or the
// Steam persona / id it reverted to after a clear).
export interface AccountName {
  account_id: number
  display_name: string
}

export interface ItemRow extends StatFields {
  item_id: number
  item_name: string
  item_image_url: string | null
  games: number
  wins: number
  avg_purchase_s: number | null
  global_avg_purchase_s: number | null
  purchase_timing_delta_s: number | null
  // What `global_rate` is worked out from. It is the win rate the player would have with the
  // item if it helped them exactly as much as it helps the field.
  hero_games?: number
  hero_winrate?: number | null
  field_winrate?: number | null
  field_winrate_without?: number | null
}

// The item page (api/service.item_page and item_use).
export interface ItemSection {
  type: 'innate' | 'passive' | 'active' | null
  text: string[] // plain text, never HTML
  stats: { label: string; value: string }[]
}

// One entry of the Items tab (/api/item-list).
export interface ItemListEntry {
  item_id: number
  name: string
  image_url: string | null
  tier: number | null
  slot_type: string | null
  is_disabled: boolean | null // true -> no longer in the shop
}

export interface ItemReference {
  item_id: number
  name: string
  image_url: string | null
  tier: number | null
  slot_type: string | null
  cost: number | null
  is_active: boolean | null
  is_disabled: boolean | null // true -> no longer in the shop
  details: ItemSection[]
  components: { item_id: number; name: string; image_url: string | null }[]
}

export interface CoverageBracket extends RankName {
  badge_min: number
  badge_max: number
}

export interface MissingBracket extends CoverageBracket {
  reason: 'fetch_failed' | 'not_fetched' | 'not_reported'
}

export interface CoverageEra {
  era_id: number | null // null -> the all-time span, which has no label or dates
  label: string | null
  started_at: string | null
  ended_at: string | null
  used: CoverageBracket[]
  missing: MissingBracket[]
}

// What the stored matchup and item baselines are made of (GET /api/baseline-coverage).
export interface StoredCoverage {
  all_time_from_eras: boolean // all-time has gaps of its own, so it is the sum of the eras
  since: string | null // where that sum starts
  eras: number // how many eras are added up
  missing: (CoverageBracket & { eras: number })[] // ranks, and in how many eras
}

export interface BaselineCoverage {
  matchups: StoredCoverage
  items: StoredCoverage
}

export interface PopulationCoverage {
  all_time: boolean
  games_used: number
  games_in_scope: number
  share: number | null
  eras: CoverageEra[]
}

export interface ItemBuyer {
  hero_id: number
  hero_name: string
  hero_image_url: string | null
  games: number
  buyers: number | null // null -> too few to be reported, which is not zero
  buy_rate: number | null // null unless ranked
  avg_purchase_s: number | null
  rank_status: 'ranked' | 'too_few_games' | 'few_purchases'
}

export interface ItemPopulation {
  reason: 'street_brawl' | 'no_comparison' | 'no_eras' | 'no_baseline' | 'no_purchases' | null
  comparison_reason: ComparisonReason | null
  not_applied: ('since-return' | 'bracket-above')[] // settings that need an account
  floor: number
  coverage: PopulationCoverage | null
  heroes: ItemBuyer[]
}

// Popular items on one hero that the player buys clearly less often
// (api/service.popular_items).
export interface PopularItem {
  item_id: number
  name: string
  image_url: string | null
  games: number
  buyers: number
  buy_rate: number
  ci_low: number
  ci_high: number
  population_buy_rate: number
  population_games: number
}

export interface PopularItems {
  reason:
    | 'street_brawl'
    | 'no_comparison'
    | 'no_eras'
    | 'no_baseline'
    | 'thin_baseline'
    | 'too_few_games'
    | 'nothing_popular'
    | 'none_below'
    | null
  comparison_reason: ComparisonReason | null
  games: number
  games_minimum: number
  games_needed: number | null // null -> the baseline is the problem, not the player's games
  popular_share: number
  popular_count: number | null
  population_games: number | null
  coverage: PopulationCoverage | null
  items: PopularItem[]
}

export interface HeroRef {
  hero_id: number
  hero_name: string
  hero_image_url: string | null
}

export interface BoughtAgainstSide {
  matches: number
  players: number
  buyers: number
}

export interface BoughtAgainstHero extends HeroRef {
  difference: number // shares: 0.05 is 5 points
  ci_low: number // corrected for every pair tested, not a plain 95% interval
  ci_high: number
  facing: BoughtAgainstSide
  not_facing: BoughtAgainstSide
}

export interface BoughtAgainst {
  reason:
    | 'street_brawl'
    | 'no_comparison'
    | 'no_eras'
    | 'too_few_matches'
    | 'too_few_purchases'
    | 'none_found'
    | null
  floor: number
  all_time: boolean
  eras: Omit<CoverageEra, 'used' | 'missing'>[]
  brackets: CoverageBracket[] | null // null -> all ranks
  matches: number | null // null -> the scope selects no population
  unranked_matches_left_out: number | null
  purchases: number | null
  heroes_tested: number | null
  pairs_tested: number | null
  heroes: BoughtAgainstHero[]
}

export interface ItemNote {
  text: string
  written_on: string
  enemy_hero: HeroRef | null
  era: { label: string | null; started_at: string }
  is_stale: boolean
}

export interface ItemPageResponse {
  item: ItemReference
  population: ItemPopulation
  bought_against: BoughtAgainst
  notes: ItemNote[]
}

interface BuyRateFields {
  buyers: number
  buy_rate: number | null
  ci_low: number
  ci_high: number
}

export interface ItemUseHero extends BuyRateFields {
  hero_id: number
  hero_name: string
  hero_image_url: string | null
  hero_games: number
  population_buy_rate: number | null
  population_games: number
  item: ItemRow | null // null -> never bought on this hero
}

export interface ItemUse extends BuyRateFields {
  reason: 'street_brawl' | null
  games: number
  heroes: ItemUseHero[]
}

// Skill order for one hero (api/service.hero_skill_order). Descriptive only:
// modal sequences with raw game counts, NO StatFields / verdict. The ability paths
// add what other players do, as a comparison and never a judgement. `considered` is how many games qualified for the fact
// (a game needs 4 points for an opening, a maxed ability for first-maxed).
export interface SkillAbility {
  ability_id: number
  ability_name: string
  ability_type: string | null
  image_url: string | null
}

export interface SkillOpening {
  sequence: SkillAbility[]
  games: number
  considered: number
}

export interface SkillFirstMaxed {
  ability: SkillAbility
  games: number
  considered: number
}

export interface SkillFacts {
  games: number
  opening: SkillOpening | null
  first_maxed: SkillFirstMaxed | null
}

export interface HeroSkillOrder extends SkillFacts {
  hero_id: number
  // Present only when each side clears the sample-size floor.
  split: { wins: SkillFacts; losses: SkillFacts } | null
  path: OwnAbilityPaths
  population: PopulationAbilityPaths | null // null only with no account at all
  timing: AbilityTiming[]
}

// A path is the first two abilities maxed, in order (crates/stats/src/ability_order.rs).
export interface AbilityPath {
  abilities: SkillAbility[]
  games: number
  players: number
  share: number // of the games with a path
  third: SkillFirstMaxed | null // the most common next max, over the games that got there
}

interface AbilityPathCounts {
  games: number
  qualifying: number // games with a path; the next two say why the others have none
  too_short: number
  order_unknown: number
}

export interface OwnAbilityPaths extends AbilityPathCounts {
  floor: number
  games_needed: number // above 0, paths is empty
  paths: AbilityPath[]
}

export interface PopulationAbilityPaths extends Record<keyof AbilityPathCounts, number | null> {
  reason: 'no_comparison' | 'no_eras' | 'too_few_players' | null // set -> paths is empty
  comparison_reason: ComparisonReason | null
  floor: number // different players
  common_share: number
  players: number | null // different players behind the qualifying games
  unidentified_games: number | null // by anonymized players, so `players` is a minimum
  ranked_games: number | null // of the qualifying ones
  unranked_games_left_out: number | null
  brackets: CoverageBracket[] // the ranks seen among the ranked games
  all_time: boolean
  eras: Omit<CoverageEra, 'used' | 'missing'>[]
  has_common: boolean | null
  paths: AbilityPath[]
}

// median_s is null below the side's floor; games is how many reached that point.
export interface TypicalTime {
  median_s: number | null
  games: number
}

export interface AbilityTiming {
  ability: SkillAbility
  you: { unlocked: TypicalTime; maxed: TypicalTime }
  population: { unlocked: TypicalTime; maxed: TypicalTime } | null
}

// The improvement digest (api/service.improvement). The server flattens matchup
// and item rows into one entry shape, tagging each with `kind` + a display
// `subject` (the enemy hero name or item name), then groups them into three
// lists. Kind-specific fields are optional here because an entry is one or the
// other. The frontend renders these groups verbatim — it never re-filters them,
// because the server already guarantees no unconfirmed delta lands outside the
// watch list (presentation-spec scenario 5).
export interface ImprovementEntry extends StatFields {
  kind: 'matchup' | 'item'
  subject: string
  games: number
  wins: number
  // matchup-only
  enemy_hero_id?: number
  enemy_hero_name?: string
  enemy_hero_image_url?: string | null
  // item-only
  item_id?: number
  item_name?: string
  item_image_url?: string | null
  hero_id?: number
  hero_name?: string // on the summary's items only
  avg_purchase_s?: number | null
  global_avg_purchase_s?: number | null
  purchase_timing_delta_s?: number | null
}

// "What wins your games": one side of a condition split -- the win rate and
// Wilson interval over the matches where the condition did (met) or did not
// (not_met) hold.
export interface WinConditionSide {
  n: number
  wins: number
  rate: number | null // wins/n, or null when n == 0
  ci_low: number // Wilson 95% lower bound
  ci_high: number // Wilson 95% upper bound
}

// A surfaced win condition: both sides cleared VERDICT_FLOOR and their win rates
// differ by more than chance explains. `gap` = met.rate - not_met.rate (the lever), with
// its own interval, which never includes 0. A negative gap goes with losing.
export interface WinCondition {
  key: string
  label: string
  description: string
  met: WinConditionSide
  not_met: WinConditionSide
  gap: number
  gap_low: number
  gap_high: number
}

// A per-hero metric that earned a verdict on Performance or Laning, as the digest
// carries it: that screen's metric entry plus its hero. `report` says which one,
// since both have a `denies` and a `last_hits`.
export interface HabitEntry extends MetricField {
  kind: 'habit'
  report: 'performance' | 'laning'
  hero_id: number
  hero_name: string
  hero_image_url: string | null
}

// One hero's habits, in the same three lists as the digest itself. Groups and
// entries arrive in the order to render them. `provisional`: some of the matches
// behind this group are not analyzed yet.
export interface HabitGroup {
  hero_id: number
  hero_name: string
  hero_image_url: string | null
  provisional: boolean
  confirmed_weaknesses: HabitEntry[]
  confirmed_strengths: HabitEntry[]
  watch_list: HabitEntry[]
}

export interface Improvement {
  confirmed_weaknesses: ImprovementEntry[]
  confirmed_strengths: ImprovementEntry[]
  watch_list: ImprovementEntry[]
  // How many comparisons the lists were picked from, and about how many of them chance
  // alone would put on the watch list.
  comparisons?: { total: number; watch_by_chance: number }
  win_conditions: WinCondition[]
  habits?: HabitGroup[] // absent from responses older than slice 2.1
  summary?: DigestSummary // absent from responses older than slice 2.2
  across_heroes?: AcrossHeroes | null // absent from responses older than slice 2.3
}

// The share of the player's games with a death before the lane-end mark. `games`
// counts only the games whose death times are known.
export interface EarlyDeaths {
  games: number
  games_with: number
  rate: number
  ci_low: number
  ci_high: number
  baseline_rate: number | null
  baseline_games: number
  baseline_players?: number | null
  left_out_games?: number
  verdict: Verdict
  verdict_reason: VerdictReason
  games_needed: GamesNeeded
}

// What the digest leads with when no hero has enough games to judge; null otherwise.
// Always covers every hero, whatever hero_id was asked for.
export interface AcrossHeroes {
  games: number
  heroes: number
  provisional: boolean
  metrics: MetricField[] // two entries of Performance's overall row
  early_deaths: EarlyDeaths | null // null = not known, never zero
}

// A digest entry as the summary carries it. `association` is the win condition
// about the same lane-end stat, when holding it goes with winning more of the
// player's own games; null for everything else.
export type SummaryEntry = (ImprovementEntry | (HabitEntry & { provisional: boolean })) & {
  association: WinCondition | null
}

// One side of the summary. `entries` are chosen and ordered by the server; the
// counts cover the whole digest in that direction, not only these entries.
export interface SummarySide {
  entries: SummaryEntry[]
  confirmed: number
  leaning: number
}

// The digest's short opening, rendered by both Improvement and Overview.
export interface DigestSummary {
  work_on: SummarySide // at most 3 entries
  strengths: SummarySide // at most 2 entries
}

export interface QueueCounts {
  pending?: number
  failed?: number
  fetched?: number
  unavailable?: number
  [status: string]: number | undefined
}

export interface SyncStatus {
  queue: QueueCounts
  queue_depth: number
  fetched: number
  unavailable: number
  last_discovery_at: string | null
  last_maintenance_at: string | null
  pending_era_candidates: number
  message?: string
}

export interface Era {
  era_id: number
  label: string
  started_at: string
}

// The scope's date window as the server resolved it. Dates are UTC days
// ("2026-11-23"). date_from is null when nothing is filtered: no preset, or
// "since I came back" with nothing to start from (reason says why).
export interface ScopeWindow {
  date_window: string | null
  date_from: string | null
  date_to: string | null
  reason: 'no_break' | 'untracked' | null
  gap_days: number
  baseline_all_time: boolean
  baseline_eras: BaselineEra[] // whole eras the population baselines cover
}

export type ComparisonReason = 'top_bracket' | 'no_rank' | 'street_brawl'

// Who the population baselines describe when comparing with the bracket above.
// `bracket` is null when there is none (reason says why). The local_* fields
// size and date the matches recorded here, which back the live baselines.
export interface ScopeComparison {
  compare_to: string | null
  reason: ComparisonReason | null
  current_rank: { name: string | null; badge: number } | null
  bracket: { tier: number; name: string; badge_min: number; badge_max: number } | null
  local_games: number | null
  local_newest_match_at: string | null
  local_bracket_name: string | null // the bracket's old name, if the newest match predates the ladder
}

export interface BaselineEra extends Era {
  ended_at: string | null // null -> the current era, still open
}

export interface EraCandidate {
  candidate_id: number
  post_url: string
  post_title: string | null
  posted_at: string
  change_lines: number | null
  score: number | null
  status: string
}

export interface ErasResponse {
  eras: Era[]
  pending_candidates: EraCandidate[]
  message?: string
}

// Two rank ladders share one badge encoding: badge 55 is Ritualist 5 on the
// legacy ladder and Mystic 5 on the seasonal one. The server always says which.
export type RankSystem = 'legacy' | 'seasonal'

// A badge resolved in ONE rank system: that system's tier name, color and art.
export interface ResolvedRank {
  badge: number // tier*10 + subtier, 0..116
  tier: number
  subtier: number
  name: string | null
  color: string | null
  badge_url: string
  rank_system: RankSystem
}

// One ranked match on the rank-over-time chart, resolved in its own season.
export interface MmrPoint extends ResolvedRank {
  match_id: number
  start_time: string
  season: string // a RankedSeason slug
}

// The account's current (most-recent) rank: the last point of the series.
export type CurrentRank = MmrPoint

// A ranked period that has started (newest first). The legacy period is one too,
// but only `seasonal` entries are selectable; peak is null for legacy and for a
// season with no ranked games yet.
export interface RankedSeason {
  slug: string
  label: string
  rank_system: RankSystem
  started_at: string
  is_current: boolean
  peak: MmrPoint | null
}

export interface RecentMatch {
  match_id: number
  hero_id: number
  hero_name: string
  image_url: string | null
  won: boolean
  kills: number
  deaths: number
  assists: number
  net_worth: number
  start_time: string
  game_mode: string
  // "summary" while only the discovery summary is held, "full" once metadata
  // lands — so a single recent-match row can be badged as still-deepening.
  source: 'full' | 'summary'
  // The row's real analysis state, named server-side from its own queue row:
  // 'analyzed' for a full row, else why it isn't analyzed yet.
  analysis_state: AnalysisState
}

export type AnalysisState =
  | 'analyzed'
  | 'queued'
  | 'waiting_upstream'
  | 'unavailable'
  | 'not_queued'

// How complete an account's data is (GET /api/players/{id}/coverage), for the
// coverage line under the printed scope. Account-wide (all modes and eras), not
// narrowed by the scope. The four unanalyzed states sum to known − analyzed;
// `complete` and `tracked` are decided server-side, so the line only renders.
export interface AccountCoverage {
  account_id: number
  tracked: boolean
  known: number
  analyzed: number
  queued: number
  waiting_upstream: number
  unavailable: number
  not_queued: number
  complete: boolean
  // When discovery last completed for this account (sync_state.last_synced_at).
  // null = never synced or untracked: never render it as a time.
  last_synced_at: string | null
  // A discovery request is waiting for the worker (a Refresh press or the
  // automatic nudge). The coverage query polls while it is true.
  discovery_requested: boolean
}

// POST /api/accounts/{id}/refresh (202). 'already_queued' = a request was
// already waiting, so nothing new was filed (requested_at is then null).
export interface RefreshResult {
  account_id: number
  status: 'queued' | 'already_queued'
  requested_at: string | null
}

export interface Overview {
  account_id: number | null
  mmr_series: MmrPoint[]
  current_rank: CurrentRank | null
  seasons: RankedSeason[]
  last_matches: RecentMatch[]
  sync: SyncStatus
  // True when any recent-match row is still a discovery summary awaiting full
  // metadata; the UI badges the overview as "will improve" and re-polls.
  provisional: boolean
  message?: string
}

// Onboarding progress counts for one account (GET /api/accounts/{id}/progress),
// polled while a fresh import ingests. `known` = discovery summaries held;
// `analyzed` = matches with full metadata (climbs toward `known` as the drain
// works); the pending tiers are remaining queue depth. Scope-free — these are raw
// counts, not statistics.
export interface AccountProgress {
  account_id: number
  known: number
  analyzed: number
  prioritized_pending: number
  backfill_pending: number
  deferred: number
  unavailable: number
}

// ── Match detail (api/service.match_detail) ──────────────────────────────────

// One of the 12 players in a match. `won` is derived against winning_team and
// `lane` is the raw assigned_lane integer (the API names no lanes). `is_you`
// marks the perspective account, set server-side from the account_id param.
export interface MatchDetailPlayer {
  player_slot: number
  account_id: number
  display_name: string // resolved server-side; "0" for anonymized players
  hero_id: number
  hero_name: string
  image_url: string | null
  team: number
  lane: number | null
  kills: number | null
  deaths: number | null
  assists: number | null
  net_worth: number | null
  last_hits: number | null
  denies: number | null
  won: boolean | null
  is_you: boolean
}

export interface MatchPurchase {
  item_id: number
  item_name: string
  item_image_url: string | null
  purchase_time_s: number | null
  sold_time_s: number // 0 = never sold
}

// One ability point in the perspective player's skill-up order for a match.
// point_number is the 1-based ordinal by game time (server-derived); game_time_s
// may be null. Descriptive only — no verdict, and compared with nothing here.
export interface AbilityLevelUp {
  ability_id: number
  ability_name: string
  ability_type: string | null // slot: signature / ultimate / innate / …
  image_url: string | null
  point_number: number
  game_time_s: number | null
}

// One death in the whole-match feed. Killer fields are null for a non-player
// (environment) kill. The *_is_you flags are relative to the perspective account.
export interface DeathEvent {
  game_time_s: number | null
  victim_slot: number
  victim_hero_id: number
  victim_hero_name: string
  victim_image_url: string | null
  victim_team: number
  victim_is_you: boolean
  killer_slot: number | null
  killer_hero_id: number | null
  killer_hero_name: string | null
  killer_image_url: string | null
  killer_team: number | null
  killer_is_you: boolean
}

// One enemy player's kill trade vs the perspective account in a single match.
// Raw counts in both directions, attributed by slot off kill_events, so an
// anonymized opponent (account_id 0, indistinguishable by id) still counts and
// is labeled by its hero. Enemy team only; teammates would always be 0/0.
export interface KillTrade {
  player_slot: number
  account_id: number // 0 for anonymized opponents
  display_name: string // resolved server-side; the UI shows it only when id != 0
  hero_id: number
  hero_name: string
  image_url: string | null
  team: number
  kills_by_them_on_you: number
  kills_by_you_on_them: number
}

export interface MatchDetail {
  match_id: number
  start_time: string
  duration_s: number
  game_mode: string
  winning_team: number
  average_badge_team0: number | null
  average_badge_team1: number | null
  account_id: number | null // the resolved "you" perspective
  players: MatchDetailPlayer[]
  purchases: MatchPurchase[]
  abilities: AbilityLevelUp[]
  deaths: DeathEvent[]
  trades: KillTrade[]
}
