import { describe, expect, it } from 'vitest'
import { fmtMatchDay, parseId } from './format'

describe('fmtMatchDay', () => {
  it('names the day in the viewer’s own timezone', () => {
    // 23:30 local time is another day in UTC almost everywhere.
    const late = new Date(2026, 10, 27, 23, 30).toISOString()
    expect(fmtMatchDay(late)).toBe('Nov 27, 2026')
    const early = new Date(2026, 10, 28, 0, 30).toISOString()
    expect(fmtMatchDay(early)).toBe('Nov 28, 2026')
  })
})

describe('parseId', () => {
  it('takes digits only', () => {
    expect(parseId('144898775')).toBe(144898775)
    for (const bad of ['', 'abc', '1e3', '1.5', '-1', '99999999999999999999', undefined])
      expect(parseId(bad)).toBeNaN()
  })
})
