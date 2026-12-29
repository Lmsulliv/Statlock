import { fireEvent, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ScopeWindow } from '../api/types'
import { App } from '../App'
import {
  baseRoutes,
  emptyDeaths,
  emptyPerformance,
  emptyRecurring,
  emptyTilt,
  emptyTrends,
  playerProfile,
  sync,
} from '../test/fixtures'
import { mockFetch, renderWithProviders } from '../test/renderWithProviders'

// Acceptance scenario 37 (and the printed half of 34-36, docs/presentation-spec.md):
// the Dates control writes a relative preset to the URL, and the scope prints the
// dates the server resolved it to. The browser never works out a date itself.

const eraA = {
  era_id: 2, label: 'Era A',
  started_at: '2026-06-01T00:00:00Z', ended_at: '2026-12-01T00:00:00Z',
}
const eraB = {
  era_id: 3, label: 'Era B', started_at: '2026-12-01T00:00:00Z', ended_at: null,
}

function scopeWindow(overrides: Partial<ScopeWindow> = {}): ScopeWindow {
  return {
    date_window: 'last-30-days', date_from: '2026-11-23', date_to: '2026-12-23',
    reason: null, gap_days: 30, baseline_all_time: false, baseline_eras: [eraA, eraB],
    ...overrides,
  }
}

const overview = {
  account_id: 1, mmr_series: [], current_rank: null, seasons: [],
  last_matches: [], sync, provisional: false,
}

function stub(window: unknown = scopeWindow()) {
  return mockFetch({
    ...baseRoutes,
    '/api/overview': overview,
    '/api/matchups': [],
    '/api/items': [],
    '/api/laning': [],
    '/api/performance': emptyPerformance,
    '/api/trends': emptyTrends,
    '/api/death-patterns': emptyDeaths,
    '/api/tilt': emptyTilt,
    '/api/recurring-players': emptyRecurring,
    '/api/improvement': {
      confirmed_weaknesses: [], confirmed_strengths: [], watch_list: [], win_conditions: [],
    },
    '/api/players/': playerProfile(1),
    '/api/players/1/coverage': () => new Response('{}', { status: 404 }),
    '/api/scope-window': window,
  })
}

const printed = (container: HTMLElement) =>
  container.querySelector('.scope-active')?.textContent ?? ''

const requested = (fetch: ReturnType<typeof mockFetch>, path: string) =>
  fetch.mock.calls.map(([url]) => String(url)).filter((u) => u.split('?')[0] === path)

const RESOLVED = 'Last 30 days (Nov 23 to Dec 23, 2026)'

describe('ScopeBar date window', () => {
  afterEach(() => vi.unstubAllGlobals())

  it.each(['/', '/heroes', '/performance', '/insights', '/improvement', '/player/1'])(
    'prints the preset and its resolved dates on %s',
    async (path) => {
      stub()
      const { container } = renderWithProviders(<App />, {
        route: `${path}?date_window=last-30-days`,
      })
      await waitFor(() => expect(printed(container)).toContain(RESOLVED))
      expect(await screen.findByLabelText('Dates')).toHaveValue('last-30-days')
    },
  )

  it('sends a chosen preset, and keeps it across tabs and other scope changes', async () => {
    const fetch = stub()
    renderWithProviders(<App />, { route: '/' })
    fireEvent.change(await screen.findByLabelText('Dates'), {
      target: { value: 'last-30-days' },
    })
    await waitFor(() =>
      expect(requested(fetch, '/api/hero-records').slice(-1)[0]).toContain('date_window=last-30-days'),
    )

    fireEvent.change(screen.getByText('Street Brawl').closest('select')!, {
      target: { value: '4' },
    })
    fireEvent.click(screen.getByRole('link', { name: 'Insights' }))
    await waitFor(() => expect(requested(fetch, '/api/tilt')).not.toHaveLength(0))
    const tilt = requested(fetch, '/api/tilt').slice(-1)[0]
    expect(tilt).toContain('date_window=last-30-days')
    expect(tilt).toContain('game_mode=4')
    expect(screen.getByRole('link', { name: 'Heroes' }).getAttribute('href')).toContain(
      'date_window=last-30-days',
    )
  })

  it('adds nothing to the URL, the requests or the label when no window is set', async () => {
    const fetch = stub()
    const { container } = renderWithProviders(<App />, { route: '/performance' })
    await waitFor(() => expect(requested(fetch, '/api/performance')).not.toHaveLength(0))
    expect(fetch.mock.calls.some(([url]) => String(url).includes('date_window'))).toBe(false)
    expect(requested(fetch, '/api/scope-window')).toHaveLength(0)
    expect(printed(container)).not.toMatch(/days|came back/)
    expect(screen.queryByText(/Global baselines/)).not.toBeInTheDocument()
  })

  it('ignores an unknown preset', async () => {
    const fetch = stub()
    renderWithProviders(<App />, { route: '/performance?date_window=last-week' })
    expect(await screen.findByLabelText('Dates')).toHaveValue('')
    await waitFor(() => expect(requested(fetch, '/api/performance')).not.toHaveLength(0))
    expect(requested(fetch, '/api/performance')[0]).not.toContain('date_window')
  })

  it('names the whole eras the global baselines cover, with their dates', async () => {
    stub()
    renderWithProviders(<App />, { route: '/performance?date_window=last-30-days' })
    expect(
      await screen.findByText(
        'Global baselines cover whole eras: Era A to Era B (Jun 1, 2026 to now).',
      ),
    ).toBeInTheDocument()
  })

  it('lists eras apart when the selection skips one between them', async () => {
    const early = {
      era_id: 1, label: 'Old',
      started_at: '2025-11-01T00:00:00Z', ended_at: '2026-06-01T00:00:00Z',
    }
    stub(scopeWindow({ baseline_eras: [early, eraB] }))
    renderWithProviders(<App />, { route: '/performance?date_window=last-30-days' })
    expect(
      await screen.findByText(
        'Global baselines cover whole eras: Old (Nov 1, 2025 to Jun 1, 2026), Era B (Dec 1, 2026 to now).',
      ),
    ).toBeInTheDocument()
  })

  it('prints both years when a return window spans New Year', async () => {
    stub(scopeWindow({ date_window: 'since-return', date_from: '2025-12-30' }))
    const { container } = renderWithProviders(<App />, {
      route: '/performance?date_window=since-return',
    })
    await waitFor(() =>
      expect(printed(container)).toContain('Since I came back (Dec 30, 2025 to Dec 23, 2026)'),
    )
  })

  it.each([
    ['no_break', 'Since I came back (no break of 30+ days found, showing all dates)'],
    ['untracked', "Since I came back (this account's match history isn't tracked, showing all dates)"],
  ] as const)('says why nothing is filtered: %s', async (reason, text) => {
    stub(scopeWindow({
      date_window: 'since-return', date_from: null, reason,
      baseline_all_time: true, baseline_eras: [],
    }))
    const { container } = renderWithProviders(<App />, {
      route: '/performance?date_window=since-return',
    })
    await waitFor(() => expect(printed(container)).toContain(text))
    expect(screen.queryByText(/Global baselines/)).not.toBeInTheDocument()
  })

  it('says so when the selected eras and the dates do not overlap', async () => {
    stub(scopeWindow({ baseline_eras: [] }))
    renderWithProviders(<App />, {
      route: '/performance?date_window=last-30-days&era_ids=1',
    })
    expect(
      await screen.findByText(
        "The selected eras and dates don't overlap, so no games match this scope.",
      ),
    ).toBeInTheDocument()
  })

  it('prints only the preset name until the dates are known', async () => {
    stub(() => new Response('{}', { status: 500 }))
    const { container } = renderWithProviders(<App />, {
      route: '/performance?date_window=last-30-days',
    })
    await waitFor(() => expect(printed(container)).toContain('Last 30 days'))
    expect(printed(container)).not.toContain('Last 30 days (')
  })
})

// Scenarios 92 and 93: which names apply is the server's answer (crates/api/tests/suite/rank_names.rs);
// the bar asks it for the selected eras and prints what comes back.
describe('ScopeBar rank names', () => {
  afterEach(() => vi.unstubAllGlobals())

  const tier5 = (name: string, earlier: string | null = null) => ({
    tier: 5, name, earlier_name: earlier, renamed_at: earlier && '2026-07-30T17:00:00+00:00',
    color: null, badge_url: 'https://cdn.test/5.png',
  })
  const open = (ranks: unknown, route: string) => {
    const fetch = mockFetch({ ...baseRoutes, '/api/overview': overview, '/api/ranks': ranks })
    return { fetch, ...renderWithProviders(<App />, { route }) }
  }

  it('asks for the names at the selected eras and prints them (92)', async () => {
    const { fetch, container } = open(
      [tier5('Ritualist')], '/?badge_min=50&badge_max=59&era_ids=3&min_games=9')
    await waitFor(() => expect(printed(container)).toContain(' · Ritualist · '))
    expect(requested(fetch, '/api/ranks')).toEqual(['/api/ranks?era_ids=3'])
  })

  it('prints both names when the eras cover the rename, in the open selector too (93)', async () => {
    const { container } = open([tier5('Mystic', 'Ritualist')], '/?badge_min=50&badge_max=59')
    const both = 'Mystic (Ritualist before Jul 30, 2026)'
    await waitFor(() => expect(printed(container)).toContain(` · ${both} · `))
    fireEvent.click(container.querySelector('.rankrange-button')!)
    expect(container.querySelector('.rankrange-readout')).toHaveTextContent(both)
  })
})
