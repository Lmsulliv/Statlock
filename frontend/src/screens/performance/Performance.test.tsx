import { screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { baseRoutes, emptyTrends } from '../../test/fixtures'
import { mockFetch, renderWithProviders } from '../../test/renderWithProviders'
import { Performance } from './Performance'

describe('Performance', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('gates Overall behind Normal mode but keeps Over time Brawl-friendly', async () => {
    mockFetch({ ...baseRoutes, '/api/trends': emptyTrends })
    const overall = renderWithProviders(<Performance segment="overall" />, {
      route: '/performance?game_mode=4',
    })
    expect(
      screen.getByText(/Deep analysis is available for Normal matches only/),
    ).toBeInTheDocument()
    overall.unmount()

    renderWithProviders(<Performance segment="trends" />, {
      route: '/performance/trends?game_mode=4',
    })
    expect(await screen.findByText(/Are you getting better/)).toBeInTheDocument()
    expect(
      screen.queryByText(/Deep analysis is available for Normal matches only/),
    ).not.toBeInTheDocument()
  })

  it('Over time says "Not tracked in Street Brawl" for a stat Brawl never reports', async () => {
    const point = (value: number | null, n: number) => ({
      label: 'last 1', n, value, ci_low: null, ci_high: null, enough_data: false,
    })
    mockFetch({
      ...baseRoutes,
      '/api/trends': {
        ...emptyTrends,
        metrics: [
          { key: 'kills', label: 'Kills', higher_is_better: true, tracked: true,
            baseline: 6.5, baseline_games: 40, verdict: 'not_enough_data',
            verdict_reason: null, points: [point(7, 1)] },
          { key: 'denies', label: 'Denies', higher_is_better: true, tracked: false,
            baseline: null, baseline_games: 0, verdict: 'not_enough_data',
            verdict_reason: null, points: [point(null, 0)] },
        ],
      },
    })
    renderWithProviders(<Performance segment="trends" />, {
      route: '/performance/trends?game_mode=4',
    })

    const note = await screen.findByText('Not tracked in Street Brawl')
    const deniesCard = note.closest('.trend-card') as HTMLElement
    expect(deniesCard).toHaveTextContent('Denies')
    expect(deniesCard).not.toHaveTextContent(/\d/)            // no number, not even 0
    expect(deniesCard.querySelector('svg')).toBeNull()        // no sparkline

    const killsCard = screen.getByText('Kills').closest('.trend-card') as HTMLElement
    expect(killsCard).toHaveTextContent('7')
    expect(killsCard).toHaveTextContent('baseline 6.5')
    expect(screen.getAllByText('Not tracked in Street Brawl')).toHaveLength(1)
  })

  it('Over time draws the baseline of each point, not one flat line', async () => {
    const point = (label: string, value: number, baseline: number) => ({
      label, n: 20, value, ci_low: null, ci_high: null, baseline, enough_data: true,
    })
    mockFetch({
      ...baseRoutes,
      '/api/trends': {
        ...emptyTrends,
        metrics: [{
          key: 'kills', label: 'Kills', higher_is_better: true, tracked: true, baseline: 6,
          baseline_games: 40, left_out_games: 4, verdict: 'not_enough_data', verdict_reason: null,
          points: [point('Jun 1', 5, 4), point('Jun 2', 5, 6)],
        }],
      },
    })
    const { container } = renderWithProviders(<Performance segment="trends" />, {
      route: '/performance/trends',
    })
    expect(await screen.findByText(/4 games are left out/)).toBeInTheDocument()
    const heights = container.querySelector('.sparkline-baseline')!.getAttribute('points')!
      .split(' ').map((xy) => Number(xy.split(',')[1]))
    expect(heights).toHaveLength(2)
    expect(heights[0]).toBeGreaterThan(heights[1]) // SVG's y grows downward
  })

  it('Over time takes its verdict from the server, never from the gap', async () => {
    // Every value is above its baseline; only the verdicts differ.
    const metric = (key: string, verdict: string, verdict_reason: string | null = null) => ({
      key, label: key, higher_is_better: true, tracked: true, baseline: 4, baseline_games: 12,
      verdict, verdict_reason,
      points: [
        { label: 'Jun 1', n: 20, value: 9, ci_low: 8, ci_high: 10, enough_data: true },
      ],
    })
    mockFetch({
      ...baseRoutes,
      '/api/trends': {
        ...emptyTrends,
        metrics: [
          metric('kills', 'clear_weakness'),
          metric('assists', 'not_enough_data'),
          metric('healing', 'not_enough_data', 'thin_baseline'),
        ],
      },
    })
    renderWithProviders(<Performance segment="trends" />, { route: '/performance/trends' })

    const card = async (key: string) =>
      (await screen.findByText(key)).closest('.trend-card') as HTMLElement
    const kills = await card('kills')
    expect(kills.querySelector('.trend-latest')).toHaveClass('tone-neg')
    expect(kills).toHaveTextContent('Weakness')
    const assists = await card('assists')
    expect(assists.querySelector('.trend-latest')).toHaveClass('tone-neutral')
    expect(assists).toHaveTextContent('Too close to call')
    expect(await card('healing')).toHaveTextContent('Too few baseline games')
  })

  it('the rolling window can be typed, and is clamped when committed', async () => {
    const fetchMock = mockFetch({ ...baseRoutes, '/api/trends': emptyTrends })
    const user = userEvent.setup()
    renderWithProviders(<Performance segment="trends" />, { route: '/performance/trends' })
    const requested = () =>
      fetchMock.mock.calls
        .map(([url]) => new URL(String(url), 'http://x'))
        .filter((url) => url.pathname === '/api/trends')
        .map((url) => url.searchParams.get('window_games'))

    const input = await screen.findByLabelText(/Window/)
    await waitFor(() => expect(requested()).toEqual(['20']))
    await user.clear(input)
    await user.type(input, '15')
    expect(input).toHaveValue(15)
    expect(requested()).toEqual(['20']) // nothing is asked for while typing
    await user.keyboard('{Enter}')
    await waitFor(() => expect(requested()).toEqual(['20', '15']))

    for (const [typed, committed] of [['900', 200], ['1', 2]] as const) {
      await user.clear(input)
      await user.type(input, typed)
      await user.tab()
      expect(input).toHaveValue(committed)
      await waitFor(() => expect(requested().slice(-1)).toEqual([String(committed)]))
    }

    await user.clear(input)
    await user.tab()
    expect(input).toHaveValue(2) // an empty field goes back to the window in use
  })

  it('segment links carry the scope query string', () => {
    mockFetch({ ...baseRoutes, '/api/trends': emptyTrends })
    renderWithProviders(<Performance segment="trends" />, {
      route: '/performance/trends?game_mode=4',
    })

    const link = screen.getByRole('link', { name: 'Laning' })
    expect(link.getAttribute('href')).toBe('/performance/laning?game_mode=4')
  })
})
