import { describe, expect, it } from 'vitest'
import { scopeFromParams } from '../scope/useScope'
import { thinBaselineNote, verdictLabel } from './verdict'

// Slice 0.5 (presentation-spec scenario 30): a row whose baseline is itself a
// small sample reads as a thin baseline, never as "need more games". The server
// decides thinness; these helpers only word the flag it sends.
describe('verdict wording for a thin baseline', () => {
  it('labels a thin-baseline row "Thin baseline", even on a big personal sample', () => {
    expect(verdictLabel('not_enough_data', 200, 'thin_baseline')).toBe('Thin baseline')
  })

  it('prefers the thin-baseline label over "Need more games" when both apply', () => {
    expect(verdictLabel('not_enough_data', 2, 'thin_baseline')).toBe('Thin baseline')
  })

  // The advice never names a control that is already at its widest.
  it.each([
    ['badge_min=50&badge_max=59', 'Try widening the rank range.'],
    ['badge_min=50&era_ids=3&date_window=last-30-days', 'Try widening the rank range.'],
    ['era_ids=3', 'Try including more eras.'],
    ['date_window=last-30-days', 'Try setting Dates to Any time.'],
    [
      'era_ids=3&date_window=last-30-days',
      'Try including more eras and setting Dates to Any time.',
    ],
    ['', 'This scope is already at its widest, so it needs more recorded games.'],
    // The bracket above ignores the rank range, so widening it can't help there.
    [
      'compare_to=bracket-above&badge_min=50',
      'Try setting Compare against to Same rank range.',
    ],
    ['compare_to=bracket-above&badge_min=50&era_ids=3', 'Try including more eras.'],
  ])('names the game count and what can still be widened: "%s"', (query, advice) => {
    expect(thinBaselineNote(12, scopeFromParams(new URLSearchParams(query)))).toBe(
      `The baseline here is only 12 games, too few for a reliable comparison. ${advice}`,
    )
  })

  it('labels a row whose comparison group is empty "No comparison"', () => {
    expect(verdictLabel('not_enough_data', 200, 'no_comparison')).toBe('No comparison')
    expect(verdictLabel('not_enough_data', 2, 'no_comparison')).toBe('No comparison')
  })

  it('leaves the existing wording alone without a reason', () => {
    expect(verdictLabel('not_enough_data', 2)).toBe('Need more games')
    expect(verdictLabel('not_enough_data', 200, null)).toBe('Neutral')
    expect(verdictLabel('clear_strength', 200, null)).toBe('Strength')
  })
})
