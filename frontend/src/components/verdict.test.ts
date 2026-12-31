import { describe, expect, it } from 'vitest'
import { scopeFromParams } from '../scope/useScope'
import { thinBaselineNote, verdictLabel, verdictTip } from './verdict'

// Slice 0.5 (presentation-spec scenario 30): a row whose baseline is itself a
// small sample reads as a thin baseline, never as "not enough games yet". The server
// decides thinness; these helpers only word the flag it sends.
describe('verdict wording for a thin baseline', () => {
  it('blames the baseline on a thin-baseline row, even on a big personal sample', () => {
    expect(verdictLabel('not_enough_data', 200, 'thin_baseline')).toBe('Too few baseline games')
  })

  it('prefers the thin-baseline label over "Not enough games yet" when both apply', () => {
    expect(verdictLabel('not_enough_data', 2, 'thin_baseline')).toBe('Too few baseline games')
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

  it.each([
    ['few_players', 'Too few other players'],
    ['always_bought', 'Too few games without it'],
    ['no_hero_baseline', 'No comparison yet'],
  ] as const)('words %s as "%s", whatever my sample', (reason, label) => {
    expect(verdictLabel('not_enough_data', 200, reason, null)).toBe(label)
  })

  // A digest entry's own interval can miss the baseline and still not be confirmed.
  it('does not claim that a digest hint touches the baseline', () => {
    expect(verdictTip('leaning_weakness', 40)).toContain('the range still touches it')
    expect(verdictTip('leaning_weakness', 40, 0, undefined, true)).not.toContain('touches')
  })

})

// Slice 2.4 (presentation-spec scenario 63).
describe('everyday verdict labels', () => {
  it.each([
    ['clear_strength', 'Strength'],
    ['leaning_strength', 'Possible strength'],
    ['not_enough_data', 'Too close to call'],
    ['leaning_weakness', 'Possible weakness'],
    ['clear_weakness', 'Weakness'],
  ] as const)('words %s as "%s"', (verdict, label) => {
    expect(verdictLabel(verdict, 200)).toBe(label)
  })

  it('says how many games there are and how many are needed', () => {
    expect(verdictLabel('not_enough_data', 2)).toBe('Not enough games yet: 2 of 5')
    expect(verdictLabel('not_enough_data', 4)).toBe('Not enough games yet: 4 of 5')
    expect(verdictLabel('not_enough_data', 5)).toBe('Too close to call')
  })
})

// Slice 2.3 (presentation-spec scenario 61): the server's count of missing games
// replaces the bare low-sample label.
describe('verdict wording for a thin personal sample', () => {
  it('says how many games there are and how many are needed', () => {
    expect(verdictLabel('not_enough_data', 2, null, 3)).toBe('Not enough games yet: 2 of 5')
    expect(verdictLabel('not_enough_data', 4, null, 1)).toBe('Not enough games yet: 4 of 5')
  })

  it('explains whose games, and promises a possible verdict rather than a certain one', () => {
    expect(verdictTip('not_enough_data', 2, 3, 'on Haze')).toBe(
      'Too few games on Haze to say anything honest yet. After 3 more, a verdict ' +
        'becomes possible, but not certain.',
    )
  })

  it('names no number when more games would not help', () => {
    expect(verdictLabel('not_enough_data', 2, null, null)).toBe('No comparison')
    expect(verdictLabel('not_enough_data', 2, 'thin_baseline', null)).toBe('Too few baseline games')
  })

  it('leaves a big enough sample alone', () => {
    expect(verdictLabel('not_enough_data', 20, null, 0)).toBe('Too close to call')
    expect(verdictLabel('clear_strength', 20, null, 0)).toBe('Strength')
  })
})
