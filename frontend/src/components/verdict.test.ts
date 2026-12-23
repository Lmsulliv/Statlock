import { describe, expect, it } from 'vitest'
import { thinBaselineNote, verdictLabel, verdictTip } from './verdict'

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

  it('names the baseline game count and suggests widening the rank range', () => {
    expect(verdictTip('not_enough_data', 200, 'thin_baseline', 12)).toBe(
      'The baseline here is only 12 games, too few for a reliable comparison. ' +
        'Try widening the rank range.',
    )
    expect(thinBaselineNote(12)).toBe(verdictTip('not_enough_data', 200, 'thin_baseline', 12))
  })

  it('leaves the existing wording alone without a reason', () => {
    expect(verdictLabel('not_enough_data', 2)).toBe('Need more games')
    expect(verdictLabel('not_enough_data', 200, null)).toBe('Neutral')
    expect(verdictLabel('clear_strength', 200, null)).toBe('Strength')
  })
})
