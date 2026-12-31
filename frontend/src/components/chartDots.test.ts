import { describe, expect, it } from 'vitest'
import { MAX_DOTS, dotIndexes } from './chartDots'

const none = () => false

describe('dotIndexes', () => {
  it('draws every point of a short series', () => {
    expect(dotIndexes(5, none)).toEqual([0, 1, 2, 3, 4])
  })

  it('thins a long one, keeping the first and the latest', () => {
    const dots = dotIndexes(500, none)
    expect(dots.length).toBeLessThanOrEqual(MAX_DOTS + 1)
    expect(dots[0]).toBe(0)
    expect(dots[dots.length - 1]).toBe(499)
  })

  it('always keeps a point that no line would show', () => {
    expect(dotIndexes(500, (i) => i === 123)).toContain(123)
  })
})
