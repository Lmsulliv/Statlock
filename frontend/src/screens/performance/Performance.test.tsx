import { screen } from '@testing-library/react'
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
            baseline: 6.5, points: [point(7, 1)] },
          { key: 'denies', label: 'Denies', higher_is_better: true, tracked: false,
            baseline: null, points: [point(null, 0)] },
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

  it('segment links carry the scope query string', () => {
    mockFetch({ ...baseRoutes, '/api/trends': emptyTrends })
    renderWithProviders(<Performance segment="trends" />, {
      route: '/performance/trends?game_mode=4',
    })

    const link = screen.getByRole('link', { name: 'Laning' })
    expect(link.getAttribute('href')).toBe('/performance/laning?game_mode=4')
  })
})
