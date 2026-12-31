import { fireEvent, screen, within } from '@testing-library/react'
import { Route, Routes } from 'react-router-dom'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  baseRoutes,
  emptyDeaths,
  emptyRecurring,
  emptyTilt,
} from '../../test/fixtures'
import { mockFetch, renderWithProviders } from '../../test/renderWithProviders'
import { Insights } from './Insights'

const routes = {
  ...baseRoutes,
  '/api/death-patterns': emptyDeaths,
  '/api/tilt': emptyTilt,
  '/api/recurring-players': emptyRecurring,
}

describe('A link to one section', () => {
  let resized = () => {}
  const disconnect = vi.fn()
  const scroll = vi.fn()
  beforeEach(() => {
    vi.stubGlobal(
      'ResizeObserver',
      class {
        constructor(callback: () => void) {
          resized = callback
        }
        observe() {}
        disconnect = disconnect
      },
    )
    HTMLElement.prototype.scrollIntoView = scroll
  })
  afterEach(() => {
    vi.unstubAllGlobals()
    vi.clearAllMocks()
    delete (HTMLElement.prototype as Partial<HTMLElement>).scrollIntoView
  })

  it('follows the section while the ones above it load, until the user acts', () => {
    mockFetch(routes)
    renderWithProviders(
      <Routes>
        <Route path="/insights/:section" element={<Insights />} />
      </Routes>,
      { route: '/insights/players' },
    )
    expect(scroll).toHaveBeenCalledTimes(1)
    resized()
    expect(scroll).toHaveBeenCalledTimes(2)
    expect((scroll.mock.contexts[1] as HTMLElement).id).toBe('players')
    expect(disconnect).not.toHaveBeenCalled()
    fireEvent.wheel(window)
    expect(disconnect).toHaveBeenCalled()
  })
})

describe('Insights', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('renders all three sections on one screen', async () => {
    mockFetch(routes)
    renderWithProviders(<Insights />, { route: '/insights' })

    // Query by heading role: the titles now also appear as SectionNav links.
    expect(screen.getByRole('heading', { name: 'Deaths' })).toBeInTheDocument()
    expect(screen.getByRole('heading', { name: 'Do you tilt?' })).toBeInTheDocument()
    expect(screen.getByRole('heading', { name: 'Recurring players' })).toBeInTheDocument()
    // The section nav lists each section as a jump link (rail + dropdown copy).
    const nav = screen.getByRole('navigation', { name: 'Sections' })
    expect(within(nav).getAllByRole('link', { name: 'Deaths' }).length).toBeGreaterThan(0)
    expect(within(nav).getAllByRole('link', { name: 'Do you tilt?' }).length).toBeGreaterThan(0)
    expect(
      within(nav).getAllByRole('link', { name: 'Recurring players' }).length,
    ).toBeGreaterThan(0)
    // Each section owns its explanatory empty state.
    expect(await screen.findByText(/No deaths to show yet/)).toBeInTheDocument()
    expect(await screen.findByText(/No sessions to analyze yet/)).toBeInTheDocument()
  })

  it('says under the death timeline when the field baseline is thin', async () => {
    // Scenario 30: every bin shares the field's game count (12 < the floor).
    const bin = (minute: number) => ({
      minute,
      label: `${minute}m`,
      deaths: 3,
      games: 120,
      mean: 0.03,
      ci_low: 0,
      ci_high: 0.06,
      baseline_mean: 0.05,
      baseline_games: 12,
      delta: -0.02,
      verdict: 'not_enough_data',
      verdict_reason: 'thin_baseline',
    })
    mockFetch({
      ...routes,
      '/api/death-patterns': {
        ...emptyDeaths,
        timeline: [bin(1), bin(2)],
        total_deaths: 6,
        games: 120,
      },
    })
    renderWithProviders(<Insights />, { route: '/insights/deaths' })

    expect(
      await screen.findByText(
        'The baseline here is only 12 games, too few for a reliable comparison. ' +
          'This scope is already at its widest, so it needs more recorded games.',
      ),
    ).toBeInTheDocument()
  })

  it('under Street Brawl mutes Deaths and Players but keeps the session analysis', async () => {
    const fn = mockFetch(routes)
    renderWithProviders(<Insights />, { route: '/insights/deaths?game_mode=4' })

    // Per-section gate: the Normal-only sections carry a compact note...
    expect(screen.getAllByText(/Normal matches only —/)).toHaveLength(2)
    // ...while the tilt section still fetches and renders.
    expect(await screen.findByText(/No sessions to analyze yet/)).toBeInTheDocument()
    const deathCalls = fn.mock.calls.filter((c) =>
      String(c[0]).includes('/api/death-patterns'),
    )
    expect(deathCalls).toHaveLength(0)
  })
})
