import { fireEvent, screen, waitFor, within } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ScopeComparison } from '../api/types'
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

// Acceptance scenarios 43 and 44, and the printed half of 39-41
// (docs/presentation-spec.md): the Compare against control writes the setting to
// the URL, and the scope prints the group the server resolved it to. The browser
// never works out a bracket itself.

function group(overrides: Partial<ScopeComparison> = {}): ScopeComparison {
  return {
    compare_to: 'bracket-above',
    reason: null,
    current_rank: { name: 'Sentinel', badge: 46 },
    bracket: { tier: 5, name: 'Mystic', badge_min: 50, badge_max: 59 },
    local_games: 1540,
    local_newest_match_at: '2026-07-10T19:36:19+00:00',
    local_bracket_name: 'Ritualist',
    ...overrides,
  }
}

const noGroup = (reason: ScopeComparison['reason']) =>
  group({
    reason, bracket: null,
    local_games: null, local_newest_match_at: null, local_bracket_name: null,
  })

const interval = { ci_low: 0.1, ci_high: 0.4, verdict: 'clear_weakness' }
const matchupRow = {
  enemy_hero_id: 9, enemy_hero_name: 'Lash', enemy_hero_image_url: null,
  games: 20, wins: 4, kills_by_them_on_you: 3, kills_by_you_on_them: 2,
  winrate: 0.2, ...interval, global_matches: 500, global_rate: 0.55,
  adjusted_rate: 0.3, delta: -0.25, raw_delta: -0.35, verdict_reason: null,
}
const uncompared = {
  global_matches: 0, global_rate: null, adjusted_rate: null, delta: null, raw_delta: null,
  verdict: 'not_enough_data', verdict_reason: 'no_comparison',
}
const winCondition = {
  key: 'won_lane', label: 'Won the lane', description: 'Net worth above the field baseline',
  met: { n: 10, wins: 8, rate: 0.8, ci_low: 0.5, ci_high: 0.9 },
  not_met: { n: 10, wins: 2, rate: 0.2, ci_low: 0.1, ci_high: 0.5 },
  gap: 0.6, gap_low: 0.05, gap_high: 0.9,
}
const digestEntry = { ...matchupRow, kind: 'matchup', subject: 'Lash' }
const digest = {
  confirmed_weaknesses: [digestEntry],
  confirmed_strengths: [], watch_list: [], win_conditions: [winCondition],
}
const summary = {
  work_on: { entries: [{ ...digestEntry, association: null }], confirmed: 1, leaning: 0 },
  strengths: { entries: [], confirmed: 0, leaning: 0 },
}
const trends = {
  ...emptyTrends,
  metrics: ['win_rate', 'kills'].map((key) => ({
    key, label: key === 'kills' ? 'Kills' : 'Win rate', higher_is_better: true, tracked: true,
    baseline: key === 'kills' ? 6.5 : 0.5, baseline_games: key === 'kills' ? 1540 : 20,
    points: [{ label: 'a', n: 20, value: key === 'kills' ? 7 : 0.5, ci_low: null, ci_high: null, enough_data: true }],
  })),
}
const deathBin = {
  minute: 0, label: '0m', deaths: 4, games: 20, mean: 0.2, ci_low: 0.1, ci_high: 0.3,
  baseline_mean: 0.1, baseline_games: 1540, delta: 0.1,
  verdict: 'not_enough_data', verdict_reason: null,
}
const performanceRow = {
  scope: 'overall', hero_id: null, hero_name: null, hero_image_url: null, games: 20,
  metrics: [{
    key: 'kills', label: 'Kills', higher_is_better: true, games: 20, mean: 7, ci_low: 6,
    ci_high: 8, baseline_mean: 6.5, baseline_games: 770, delta: 0.5,
    verdict: 'not_enough_data', verdict_reason: null,
  }],
}

function stub(comparison: unknown = group(), routes: Record<string, unknown> = {}) {
  return mockFetch({
    ...baseRoutes,
    '/api/overview': {
      account_id: 1, mmr_series: [], current_rank: null, seasons: [],
      last_matches: [], sync, provisional: false,
    },
    '/api/matchups': [matchupRow],
    '/api/items': [],
    '/api/laning': [],
    '/api/performance': { ...emptyPerformance, rows: [performanceRow] },
    '/api/trends': trends,
    '/api/death-patterns': { ...emptyDeaths, games: 20, total_deaths: 4, timeline: [deathBin] },
    '/api/tilt': emptyTilt,
    '/api/recurring-players': emptyRecurring,
    '/api/improvement': digest,
    '/api/players/': playerProfile(1),
    '/api/players/1/coverage': () => new Response('{}', { status: 404 }),
    '/api/scope-comparison': comparison,
    ...routes,
  })
}

const ABOVE = 'compare_to=bracket-above'
const printed = (container: HTMLElement) =>
  container.querySelector('.scope-active')?.textContent ?? ''
const requested = (fetch: ReturnType<typeof mockFetch>, path: string) =>
  fetch.mock.calls.map(([url]) => String(url)).filter((u) => u.split('?')[0] === path)
const open = (path: string, query = ABOVE) =>
  renderWithProviders(<App />, { route: `${path}?${query}` })

describe('comparison group', () => {
  afterEach(() => vi.unstubAllGlobals())

  it.each(['/', '/heroes', '/performance', '/insights', '/improvement', '/player/1'])(
    'names the group and its local sample on %s',
    async (path) => {
      stub()
      const { container } = open(path)
      await waitFor(() =>
        expect(printed(container)).toContain('vs Mystic (one bracket above Sentinel)'),
      )
      expect(container.querySelector('.scope-bar')).toHaveTextContent(
        '1,540 Mystic games recorded here, the newest from Jul 10, 2026, when this bracket was called Ritualist.',
      )
      expect(screen.getByLabelText('Compare against')).toHaveValue('bracket-above')
    },
  )

  it('leaves the old name out when the newest match is on the current ladder', async () => {
    stub(group({ local_bracket_name: null }))
    open('/performance')
    expect(await screen.findByText(/the newest from Jul 10, 2026\./)).toBeInTheDocument()
    expect(screen.queryByText(/was called/)).not.toBeInTheDocument()
  })

  it('says when no games of the group are recorded here', async () => {
    stub(group({ local_games: 0, local_newest_match_at: null, local_bracket_name: null }))
    open('/performance')
    expect(
      await screen.findByText(/No Mystic games are recorded here at this scope/),
    ).toBeInTheDocument()
  })

  it.each([
    ['top_bracket', "You're already in the top bracket, so there is no bracket above to compare with."],
    ['no_rank', 'No current rank is known for this account, so there is no bracket above to compare with.'],
    ['street_brawl', 'Street Brawl has no ranks, so there is no bracket above to compare with.'],
  ] as const)('explains why there is no comparison: %s', async (reason, text) => {
    stub(noGroup(reason))
    const { container } = open('/performance')
    expect(await screen.findByText(text)).toBeInTheDocument()
    expect(printed(container)).toContain('no comparison')
  })

  it('keeps the setting across tabs and other scope changes', async () => {
    const fetch = stub()
    renderWithProviders(<App />, { route: '/' })
    fireEvent.change(await screen.findByLabelText('Compare against'), {
      target: { value: 'bracket-above' },
    })
    await waitFor(() =>
      expect(requested(fetch, '/api/improvement').slice(-1)[0]).toContain(ABOVE),
    )
    fireEvent.change(screen.getByLabelText('Dates'), { target: { value: 'last-30-days' } })
    fireEvent.click(screen.getByRole('link', { name: 'Performance' }))
    await waitFor(() => expect(requested(fetch, '/api/performance')).not.toHaveLength(0))
    const last = requested(fetch, '/api/performance').slice(-1)[0]
    expect(last).toContain(ABOVE)
    expect(last).toContain('date_window=last-30-days')
  })

  it.each(['', 'compare_to=two-above'])('is off for "%s"', async (query) => {
    const fetch = stub()
    const { container } = open('/performance', query)
    expect(await screen.findByLabelText('Compare against')).toHaveValue('')
    await waitFor(() => expect(requested(fetch, '/api/performance')).not.toHaveLength(0))
    expect(fetch.mock.calls.some(([url]) => String(url).includes('compare_to'))).toBe(false)
    expect(requested(fetch, '/api/scope-comparison')).toHaveLength(0)
    expect(printed(container)).toContain('vs same rank range')
  })
})

describe('the group beside every baseline number', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('names the matchup, item and metric columns', async () => {
    stub()
    const matchups = open('/heroes/all')
    const header = await screen.findByRole('columnheader', { name: /Mystic baseline/ })
    expect(within(header.closest('table')!).getByText('500 games')).toBeInTheDocument()
    matchups.unmount()
    open('/performance')
    expect(await screen.findByRole('columnheader', { name: 'Mystic baseline' })).toBeInTheDocument()
    expect(screen.getByText('770 games')).toBeInTheDocument()
  })

  it('names it and counts its games on Over time, but not for your own win rate', async () => {
    stub()
    open('/performance/trends')
    const kills = (await screen.findByText('Kills')).closest('.trend-card')
    await waitFor(() => expect(kills).toHaveTextContent('Mystic baseline 6.5 (1,540 games)'))
    const winRate = screen.getByText('Win rate').closest('.trend-card')
    expect(winRate).toHaveTextContent('your overall 50.0% (20 games)')
  })

  it('names it and counts its games under the death timeline', async () => {
    stub()
    open('/insights')
    expect(await screen.findByText('Baseline: Mystic, 1,540 games.')).toBeInTheDocument()
  })

  it('names it and counts its games in the digest and the focus areas', async () => {
    stub()
    const improvement = open('/improvement')
    expect(await screen.findByText(/vs Mystic 55% \(500 games\)/)).toBeInTheDocument()
    improvement.unmount()
    stub(group(), { '/api/improvement': { ...digest, summary } })
    open('/')
    expect(await screen.findByText(/vs Mystic 55% \(500 games\)/)).toBeInTheDocument()
  })

  it('still says "a global" by default, with its game count', async () => {
    stub()
    open('/improvement', '')
    expect(await screen.findByText(/vs a global 55% \(500 games\)/)).toBeInTheDocument()
  })
})

describe('no bracket to compare with', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('badges the rows "No comparison", with no baseline', async () => {
    stub(noGroup('top_bracket'), { '/api/matchups': [{ ...matchupRow, ...uncompared }] })
    open('/heroes/all')
    expect(await screen.findByText('No comparison')).toBeInTheDocument()
    expect(screen.getByText('no baseline')).toBeInTheDocument()
    expect(screen.queryByText('Too close to call')).not.toBeInTheDocument()
  })

  it('swaps the digest for the reason and keeps "What wins your games"', async () => {
    stub(noGroup('no_rank'), { '/api/improvement': { ...digest, confirmed_weaknesses: [] } })
    const { container } = open('/improvement')
    await waitFor(() =>
      expect(container.querySelector('.empty-state')).toHaveTextContent(
        'No current rank is known for this account',
      ),
    )
    expect(screen.queryByText('Hero improvement')).not.toBeInTheDocument()
    expect(screen.getByText('Won the lane')).toBeInTheDocument()
    expect(
      screen.getByText(/always means the players in your selected rank range/),
    ).toBeInTheDocument()
  })
})
