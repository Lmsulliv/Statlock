import { act, screen } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { App } from '../App'
import { AccountProgressCard } from '../components/AccountProgressCard'
import { baseRoutes, sync } from '../test/fixtures'
import { mockFetch, renderWithProviders } from '../test/renderWithProviders'

const progress = (p = {}) => ({
  account_id: 1, known: 0, analyzed: 0,
  prioritized_pending: 0, backfill_pending: 0, deferred: 0, unavailable: 0,
  ...p,
})
const coverage = (p = {}) => ({
  account_id: 1, tracked: true, known: 12, analyzed: 11, queued: 1,
  waiting_upstream: 0, unavailable: 0, not_queued: 0, complete: false,
  last_synced_at: '2026-12-30T00:00:00Z', discovery_requested: false,
  ...p,
})
const overview = {
  account_id: 1, mmr_series: [], seasons: [], current_rank: null, last_matches: [], sync, provisional: true,
}

// A second at a time, because React renders only when an act() ends.
async function seconds(n: number) {
  for (let i = 0; i < n; i++) await act(() => vi.advanceTimersByTimeAsync(1000))
}
const count = (fn: ReturnType<typeof vi.fn>, path: string) =>
  fn.mock.calls.filter((c) => String(c[0]).startsWith(path)).length

beforeEach(() => vi.useFakeTimers())
afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

describe('Import progress polling', () => {
  it('keeps asking until the worker has found the first matches', async () => {
    let current = progress()
    mockFetch({ '/api/accounts/1/progress': () => current })
    renderWithProviders(<AccountProgressCard accountId={1} />)
    await seconds(60)
    current = progress({ known: 50, prioritized_pending: 50 })
    await seconds(16)
    expect(screen.getByText(/Analyzed 0 of 50 recent matches/)).toBeInTheDocument()
  })

  it.each([
    ['nothing is ever found', () => progress()],
    ['the worker is stopped', () => progress({ known: 9, backfill_pending: 9 })],
    ['every request fails', () => new Response('', { status: 500 })],
  ])('gives up after a while when %s', async (_, answer) => {
    const fn = mockFetch({ '/api/accounts/1/progress': answer })
    renderWithProviders(<AccountProgressCard accountId={1} />)
    await seconds(15 * 60)
    const asked = count(fn, '/api/accounts/1/progress')
    expect(asked).toBeLessThan(130)
    await seconds(15 * 60)
    expect(count(fn, '/api/accounts/1/progress')).toBe(asked)
  })
})

describe('New data', () => {
  const open = (routes: Record<string, unknown>) => {
    const fn = mockFetch({
      ...baseRoutes,
      '/api/accounts': [{ account_id: 1, display_name: 'me', is_self: true }],
      '/api/accounts/1/progress': progress({ known: 12, analyzed: 12 }),
      '/api/overview': overview,
      ...routes,
    })
    renderWithProviders(<App />, { route: '/' })
    return fn
  }

  it('refetches the open screen when the last queued match is analyzed', async () => {
    let current = coverage()
    const fn = open({ '/api/players/1/coverage': () => current })
    await seconds(5)
    expect(count(fn, '/api/overview')).toBe(1)
    current = coverage({ analyzed: 12, queued: 0, complete: true })
    await seconds(16)
    expect(count(fn, '/api/overview')).toBe(2)
    await seconds(120)
    expect(count(fn, '/api/overview')).toBe(2)
  })

  it('refetches at most once a minute while a long import runs', async () => {
    let analyzed = 0
    const fn = open({
      '/api/players/1/coverage': () => coverage({ known: 600, analyzed: analyzed++, queued: 600 }),
    })
    await seconds(5 * 60)
    const asked = count(fn, '/api/overview')
    expect(asked).toBeGreaterThan(3)
    expect(asked).toBeLessThanOrEqual(6)
  })

  it('keeps the header pill current, slowly, and rechecks coverage after a discovery', async () => {
    let status = sync as object
    const fn = open({
      '/api/sync-status': () => status,
      '/api/players/1/coverage': coverage({ analyzed: 12, queued: 0 }),
    })
    await seconds(5)
    const before = count(fn, '/api/players/1/coverage')
    status = { ...sync, queue_depth: 4, last_discovery_at: '2026-12-30T01:00:00Z' }
    await seconds(61)
    expect(screen.getByText('4 queued')).toBeInTheDocument()
    expect(count(fn, '/api/sync-status')).toBe(2)
    expect(count(fn, '/api/players/1/coverage')).toBe(before + 1)
  })
})
