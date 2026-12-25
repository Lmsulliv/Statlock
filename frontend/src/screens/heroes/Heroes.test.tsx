import { screen, within } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  baseRoutes,
  emptyPerformance,
  heroRecord,
  sync,
} from '../../test/fixtures'
import { mockFetch, renderWithProviders } from '../../test/renderWithProviders'
import { Heroes } from './Heroes'

const ability = (id: number, name: string, type: string) => ({
  ability_id: id,
  ability_name: name,
  ability_type: type,
  image_url: null,
})

describe('Heroes', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('opens on the most played hero when no hero is selected', async () => {
    const fn = mockFetch({
      ...baseRoutes,
      '/api/matchups': [],
      '/api/items': [],
      '/api/laning': [],
      '/api/performance': emptyPerformance,
    })
    renderWithProviders(<Heroes />, { route: '/heroes' })

    // Haze (30 games) outranks Abrams (5): her detail opens, no empty picker.
    expect(await screen.findByText('Matchups on Haze')).toBeInTheDocument()
    const call = fn.mock.calls.map((c) => String(c[0])).find((u) => u.includes('/api/items'))
    expect(call).toContain('hero_id=5')
  })

  it('renders the skill-order section with counts and no verdict badge', async () => {
    mockFetch({
      ...baseRoutes,
      '/api/matchups': [],
      '/api/items': [],
      '/api/laning': [],
      '/api/performance': emptyPerformance,
      '/api/hero-skill-order': {
        hero_id: 5,
        games: 12,
        opening: { sequence: [ability(1, 'Fixation', 'signature'), ability(2, 'Sift', 'signature')], games: 7, considered: 12 },
        first_maxed: { ability: ability(1, 'Fixation', 'signature'), games: 8, considered: 12 },
        split: {
          wins: {
            games: 6,
            opening: { sequence: [ability(1, 'Fixation', 'signature')], games: 5, considered: 6 },
            first_maxed: { ability: ability(1, 'Fixation', 'signature'), games: 5, considered: 6 },
          },
          losses: {
            games: 6,
            opening: { sequence: [ability(2, 'Sift', 'signature')], games: 4, considered: 6 },
            first_maxed: { ability: ability(2, 'Sift', 'signature'), games: 3, considered: 6 },
          },
        },
      },
    })
    renderWithProviders(<Heroes />, { route: '/heroes' })

    // Wait for the async skill-order data (the heading is static and renders first).
    const allGames = await screen.findByText('All games')
    const section = allGames.closest('section') as HTMLElement
    // Overall + wins + losses blocks all render.
    expect(within(section).getByText('All games')).toBeInTheDocument()
    expect(within(section).getByText('In wins')).toBeInTheDocument()
    expect(within(section).getByText('In losses')).toBeInTheDocument()
    expect(within(section).getAllByText('Fixation').length).toBeGreaterThan(0)
    expect(within(section).getByText('7 of 12 games')).toBeInTheDocument()
    // Descriptive: never a verdict badge.
    expect(within(section).queryByText(/strength|weakness|too close|not enough games/i)).toBeNull()
  })

  it('says how many games a thin hero has and needs', async () => {
    // Scenario 61.
    mockFetch({
      ...baseRoutes,
      '/api/hero-records': {
        provisional: false,
        heroes: [{ ...heroRecord(5, 'Haze', 2), games_needed: 3 }],
      },
      '/api/matchups': [],
      '/api/items': [],
      '/api/laning': [],
      '/api/performance': emptyPerformance,
    })
    renderWithProviders(<Heroes />, { route: '/heroes' })

    const label = await screen.findByText('Not enough games yet: 2 of 5')
    expect(label.parentElement).toHaveTextContent('Too few games on Haze')
  })

  it('labels a matchup against a thin baseline as such, not as a thin personal sample', async () => {
    // Scenario 30: 200 personal games, but the global baseline is only 12 games.
    mockFetch({
      ...baseRoutes,
      '/api/matchups': [
        {
          enemy_hero_id: 17,
          enemy_hero_name: 'Lash',
          enemy_hero_image_url: null,
          games: 200,
          wins: 150,
          kills_by_them_on_you: 0,
          kills_by_you_on_them: 0,
          winrate: 0.75,
          ci_low: 0.69,
          ci_high: 0.8,
          global_matches: 12,
          global_rate: 0.5,
          adjusted_rate: 0.74,
          delta: 0.24,
          raw_delta: 0.25,
          verdict: 'not_enough_data',
          verdict_reason: 'thin_baseline',
        },
      ],
      '/api/items': [],
      '/api/laning': [],
      '/api/performance': emptyPerformance,
    })
    renderWithProviders(<Heroes />, { route: '/heroes' })

    const lash = (await screen.findByText('Lash')).closest('tr') as HTMLElement
    expect(within(lash).getByText('Too few baseline games')).toBeInTheDocument()
    expect(within(lash).queryByText(/Not enough games|Too close/)).toBeNull()
  })

  it('hides the wins/losses split below the sample floor', async () => {
    mockFetch({
      ...baseRoutes,
      '/api/matchups': [],
      '/api/items': [],
      '/api/laning': [],
      '/api/performance': emptyPerformance,
      '/api/hero-skill-order': {
        hero_id: 5,
        games: 3,
        opening: { sequence: [ability(1, 'Fixation', 'signature')], games: 2, considered: 3 },
        first_maxed: { ability: ability(1, 'Fixation', 'signature'), games: 2, considered: 3 },
        split: null,
      },
    })
    renderWithProviders(<Heroes />, { route: '/heroes' })

    const note = await screen.findByText(/split appears once you have enough games/)
    const section = note.closest('section') as HTMLElement
    expect(within(section).queryByText('In wins')).toBeNull()
  })

  // The selector is a fixed 280px column and both badges are nowrap, so a chip
  // there can only overflow its row. The detail panel states them instead.
  it('keeps text chips out of the hero selector and truncates long names', async () => {
    mockFetch({
      ...baseRoutes,
      '/api/hero-records': {
        provisional: true,
        heroes: [
          { ...heroRecord(5, 'Haze', 30), provisional: true },
          { ...heroRecord(9, 'Mo & Krill', 12), provisional: true },
        ],
      },
      '/api/matchups': [],
      '/api/items': [],
      '/api/laning': [],
      '/api/performance': emptyPerformance,
    })
    renderWithProviders(<Heroes />, { route: '/heroes' })

    const list = await screen.findByRole('navigation', { name: 'Played heroes' })
    // No verdict chip and no provisional chip anywhere in the selector.
    expect(within(list).queryByText(/not enough games|too close|strength|weakness/i)).toBeNull()
    expect(within(list).queryByText(/deepening as matches are analyzed/)).toBeNull()
    // A long name can be ellipsised, and the full name stays reachable.
    expect(within(list).getByTitle('Mo & Krill')).toHaveTextContent('Mo & Krill')

    // The verdict moved to the detail panel, stated in full rather than as a chip.
    const record = document.getElementById('hero-record') as HTMLElement
    expect(within(record).getByText('Too close to call')).toBeInTheDocument()
    expect(within(record).getByText(/still includes the baseline/)).toBeInTheDocument()
    expect(within(record).getByText(/deepening as matches are analyzed/)).toBeInTheDocument()
  })

  it('derives the section rail from the rendered sections', async () => {
    mockFetch({
      ...baseRoutes,
      '/api/matchups': [],
      '/api/items': [],
      '/api/laning': [],
      '/api/performance': emptyPerformance,
    })
    renderWithProviders(<Heroes />, { route: '/heroes' })

    const nav = await screen.findByRole('navigation', { name: 'Sections' })
    // Every rail entry points at a section that actually rendered.
    const links = within(nav).getAllByRole('link')
    expect(links.length).toBeGreaterThan(0)
    for (const link of links) {
      const id = link.getAttribute('href')!.slice(1)
      expect(document.getElementById(id)).not.toBeNull()
    }
    expect(within(nav).getAllByRole('link', { name: 'Laning' })[0]).toHaveAttribute(
      'href',
      '#hero-laning',
    )
  })

  it('renders the aggregate matchup grid for the all-heroes view', async () => {
    mockFetch({ ...baseRoutes, '/api/matchups': [] })
    renderWithProviders(<Heroes allHeroes />, { route: '/heroes/all' })

    expect(await screen.findByText('Matchups across all heroes')).toBeInTheDocument()
    expect(screen.queryByText(/Matchups on Haze/)).not.toBeInTheDocument()
  })

  it('shows the Normal-only note under Street Brawl and fetches nothing', () => {
    const fn = mockFetch({})
    renderWithProviders(<Heroes />, { route: '/heroes?game_mode=4' })

    expect(
      screen.getByText(/Deep analysis is available for Normal matches only/),
    ).toBeInTheDocument()
    const recordCalls = fn.mock.calls.filter((c) =>
      String(c[0]).includes('/api/hero-records'),
    )
    expect(recordCalls).toHaveLength(0)
  })

  it('sells the empty state with a live analyzed count', async () => {
    mockFetch({
      ...baseRoutes,
      '/api/hero-records': { provisional: false, heroes: [] },
      '/api/accounts': [{ account_id: 1, display_name: 'me', is_self: true }],
      '/api/accounts/1/progress': {
        account_id: 1, known: 50, analyzed: 12,
        prioritized_pending: 38, backfill_pending: 0, deferred: 0,
      },
      '/api/sync-status': { ...sync, fetched: 0 },
    })
    renderWithProviders(<Heroes />, { route: '/heroes' })

    expect(await screen.findByText(/12 of 50 done/)).toBeInTheDocument()
    expect(screen.getByText(/played heroes/i)).toBeInTheDocument()
  })
})
