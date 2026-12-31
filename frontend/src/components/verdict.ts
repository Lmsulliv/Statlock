import type { Verdict, VerdictReason } from '../api/types'
import { isFullRankRange, type Scope } from '../scope/useScope'
import { GLOSSARY } from './glossaryTerms'

// Display label, color tone, and a sort rank for each of the five verdict
// tiers. Tone drives CSS only (significance, never magnitude): "clear" tiers are
// vivid, "leaning" tiers are muted, "not enough data" is neutral gray.

export const VERDICT_LABEL: Record<Verdict, string> = {
  clear_strength: 'Strength',
  leaning_strength: 'Possible strength',
  not_enough_data: 'Too close to call',
  leaning_weakness: 'Possible weakness',
  clear_weakness: 'Weakness',
}

// Mirror of crates/stats/src/lib.rs VERDICT_FLOOR — used only to choose and word the
// neutral label (not to compute anything; the stat is decided server-side).
export const VERDICT_FLOOR = 5

// The neutral tier means four different things, so it reads four ways: a baseline
// that is itself too small a sample (the server's verdict_reason says so;
// thinBaselineNote says what helps), no baseline at all, a genuinely thin personal
// sample, or a real sample that just sits too close to the baseline to call. A
// baseline problem wins over a thin personal sample, because more games would not
// fix it. `gamesNeeded` is the server's games_needed, where a row has one: null
// means exactly that no number of games would help.
export function verdictLabel(
  verdict: Verdict,
  games: number,
  reason: VerdictReason = null,
  gamesNeeded?: number | null,
): string {
  if (reason === 'thin_baseline') return 'Too few baseline games'
  if (reason === 'few_players') return 'Too few other players'
  if (reason === 'always_bought') return 'Too few games without it'
  if (reason === 'no_hero_baseline') return 'No comparison yet'
  if (reason === 'no_comparison' || gamesNeeded === null) return 'No comparison'
  if (verdict === 'not_enough_data' && games < VERDICT_FLOOR)
    return `Not enough games yet: ${games} of ${VERDICT_FLOOR}`
  return VERDICT_LABEL[verdict]
}

// The reasons a wider scope or more games with it would not obviously fix.
export const REASON_TIP = {
  few_players:
    'Most of the baseline here comes from a handful of other players, so it says more about them than about the field.',
  always_bought:
    'To see what an item adds, we compare your games with it and without it. You have fewer than 5 without it at this scope.',
  no_hero_baseline:
    'We don’t have the other players’ overall record on this hero yet, so we can’t tell what the item adds for them.',
}

// For a row with no baseline games at all. When that is because there is no bracket
// above, the scope bar says why.
export const NO_COMPARISON_TIP =
  'The comparison group has no recorded games here, so there is nothing to compare with.'

// The plain-words explanation of a thin baseline, shared by the verdict tooltip
// and the Deaths timeline's note so the wording can't drift.
export function thinBaselineNote(baselineGames: number, scope: Scope): string {
  const n = baselineGames.toLocaleString()
  return `The baseline here is only ${n} games, too few for a reliable comparison. ${wideningAdvice(scope)}`
}

// What would grow the baseline, naming only controls that aren't already at their
// widest. Rank first: a narrow bracket is by far the most common cause. It doesn't
// apply when comparing with the bracket above, which ignores the rank range.
function wideningAdvice(scope: Scope): string {
  if (scope.compareTo === null && !isFullRankRange(scope)) return 'Try widening the rank range.'
  const steps = [
    scope.eraIds.length > 0 && 'including more eras',
    scope.dateWindow !== null && 'setting Dates to Any time',
  ].filter(Boolean)
  if (steps.length > 0) return `Try ${steps.join(' and ')}.`
  return scope.compareTo !== null
    ? 'Try setting Compare against to Same rank range.'
    : 'This scope is already at its widest, so it needs more recorded games.'
}

// Plain-language explainers for the shared info tooltips (no formulas). The bar
// tip describes what the interval means; the verdict tip explains why a given
// tier reads the way it does.
export const INTERVAL_TIP = `${GLOSSARY.interval.meaning} The dashed line marks the baseline.`

// `games` defaults to Infinity so a caller without a sample count still gets a
// sensible sentence and never claims "too few games". A thin or missing baseline is
// explained by thinBaselineNote or NO_COMPARISON_TIP instead. `gamesNeeded` is the
// server's count, for rows that have one, `amongMany` marks the digest, whose entries were
// picked from hundreds of comparisons, and `sample` says which games count ("on
// Haze", "against Lash").
export function verdictTip(
  verdict: Verdict,
  games: number = Infinity,
  gamesNeeded?: number | null,
  sample?: string,
  amongMany = false,
): string {
  switch (verdict) {
    case 'clear_strength':
    case 'clear_weakness':
      return 'The whole range sits on one side of the baseline, so luck alone is unlikely to explain the gap.'
    case 'leaning_strength':
    case 'leaning_weakness':
      if (amongMany)
        return 'Your number is off the baseline, but not by enough to rule out luck across everything this page compares: a hint, not a firm call.'
      return 'Your number is off the baseline, but the range still touches it: a hint, not a firm call.'
    default:
      if (games < VERDICT_FLOOR)
        return (
          `Too few games${sample ? ` ${sample}` : ''} to say anything honest yet. ` +
          `${gamesNeeded ? `After ${gamesNeeded} more` : `At ${VERDICT_FLOOR} games`}, ` +
          'a verdict becomes possible, but not certain.'
        )
      return 'Your range still includes the baseline, so we can’t call it either way.'
  }
}

export const VERDICT_TONE: Record<Verdict, string> = {
  clear_strength: 'pos',
  leaning_strength: 'pos-weak',
  not_enough_data: 'neutral',
  leaning_weakness: 'neg-weak',
  clear_weakness: 'neg',
}

// Ascending order from strongest weakness to strongest strength, so a plain
// ascending sort groups weaknesses first and clear calls at the extremes.
export const VERDICT_ORDER: Record<Verdict, number> = {
  clear_weakness: 0,
  leaning_weakness: 1,
  not_enough_data: 2,
  leaning_strength: 3,
  clear_strength: 4,
}
