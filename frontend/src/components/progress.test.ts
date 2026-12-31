import { describe, expect, it } from 'vitest'
import type { AccountProgress } from '../api/types'
import { progressCounts } from './progress'

const counts = (p: Partial<AccountProgress>): AccountProgress => ({
  account_id: 1, known: 678, analyzed: 552,
  prioritized_pending: 0, backfill_pending: 0, deferred: 0, unavailable: 0,
  ...p,
})

describe('progressCounts', () => {
  it('is done once nothing is pending, even with matches nothing will analyze', () => {
    expect(progressCounts(counts({ unavailable: 48 })).phase).toBe('done')
  })

  it('is loading while the backfill has work left', () => {
    expect(progressCounts(counts({ backfill_pending: 1 })).phase).toBe('backfill')
  })
})
