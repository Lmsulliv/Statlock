import type { Verdict, VerdictReason } from '../api/types'
import { isFullRankRange, type Scope } from '../scope/useScope'

// Display label, color tone, and a sort rank for each of the five verdict
// tiers. Tone drives CSS only (significance, never magnitude): "clear" tiers are
// vivid, "leaning" tiers are muted, "not enough data" is neutral gray.

export const VERDICT_LABEL: Record<Verdict, string> = {
  clear_strength: 'Strength',
  leaning_strength: 'Leaning strength',
  not_enough_data: 'Neutral',
  leaning_weakness: 'Leaning weakness',
  clear_weakness: 'Weakness',
}

// Mirror of stats/__init__.py VERDICT_FLOOR — used only to choose the neutral
// label (not to compute anything; the stat is decided server-side).
export const VERDICT_FLOOR = 5

// The neutral tier means three different things, so it reads three ways: a
// baseline that is itself too small a sample (the server's verdict_reason says
// so; thinBaselineNote says what helps), a genuinely thin personal sample ("need
// more games"), or a real sample whose rate just sits too close to the baseline
// to call ("inconclusive"). The thin baseline wins when both apply, since a wider
// scope grows both samples.
export function verdictLabel(
  verdict: Verdict,
  games: number,
  reason: VerdictReason = null,
): string {
  if (reason === 'thin_baseline') return 'Thin baseline'
  if (reason === 'no_comparison') return 'No comparison'
  if (verdict === 'not_enough_data') {
    return games < VERDICT_FLOOR ? 'Need more games' : 'Neutral'
  }
  return VERDICT_LABEL[verdict]
}

// The scope bar says why when there is no bracket above at all.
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
export const INTERVAL_TIP =
  "The bar shows the range we're 95% confident your true rate falls in. " +
  'The tick marks the typical rate for comparable players — where your range ' +
  'sits relative to it is what earns a verdict.'

// `games` defaults to Infinity so a caller without a sample count (the
// IntervalBar) still gets a sensible sentence and never claims "too few games".
// A thin baseline is explained by thinBaselineNote instead.
export function verdictTip(
  verdict: Verdict,
  games: number = Infinity,
): string {
  switch (verdict) {
    case 'clear_strength':
    case 'clear_weakness':
      return 'Clear: the whole range sits on one side of the baseline, so the difference is real, not noise.'
    case 'leaning_strength':
    case 'leaning_weakness':
      return 'Leaning: your rate is off the baseline, but the range still touches it — a hint, not a firm call.'
    default:
      return games < VERDICT_FLOOR
        ? 'Not enough data: too few games, so the range is too wide to say anything honest yet.'
        : 'Not enough data: your range still includes the baseline, so we can’t call it either way.'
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
