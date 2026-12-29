import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { PlayerProvider } from '../../player/PlayerContext'
import { baseRoutes, emptyPerformance, emptySkillOrder, noPopularItems } from '../../test/fixtures'
import { mockFetch, renderWithProviders } from '../../test/renderWithProviders'
import { Heroes } from './Heroes'

// Slice 3.4: the pinned hero header, popular items, and the games behind a matchup.
// Scenario numbers refer to docs/presentation-spec.md.

const matchup = (id: number, name: string, games: number) => ({
  enemy_hero_id: id, enemy_hero_name: name, enemy_hero_image_url: null,
  games, wins: 1, kills_by_them_on_you: 0, kills_by_you_on_them: 0,
  winrate: 0.5, ci_low: 0.1, ci_high: 0.9, global_matches: 500, global_rate: 0.5,
  adjusted_rate: 0.5, delta: 0, raw_delta: 0, verdict: 'not_enough_data', verdict_reason: null,
})

const lashGames = [
  { match_id: 1001, start_time: '2026-06-15T12:00:00+00:00', won: true, kills: 7, deaths: 3, assists: 11, duration_s: 1865 },
  { match_id: 1000, start_time: '2026-05-15T12:00:00+00:00', won: false, kills: null, deaths: null, assists: null, duration_s: 1800 },
]

const routes = {
  ...baseRoutes,
  '/api/matchups': [matchup(17, 'Lash', 2), matchup(20, 'Bebop', 5)],
  '/api/matchups/17/games': lashGames,
  '/api/items': [],
  '/api/laning': [],
  '/api/performance': emptyPerformance,
}

const requests = (fn: ReturnType<typeof mockFetch>) => fn.mock.calls.map((c) => String(c[0]))
const popularSection = async () =>
  (await screen.findByRole('heading', { name: 'Popular items you buy less often' })).closest(
    'section',
  ) as HTMLElement

const coldFront = {
  item_id: 500, name: 'Cold Front', image_url: null, games: 36, buyers: 1, buy_rate: 0.0278,
  ci_low: 0.0049, ci_high: 0.1417, population_buy_rate: 0.88, population_games: 108934,
}

describe('Hero page', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('keeps the hero name and record in one header outside the scrolling sections', async () => {
    // Scenario 95. jsdom has no layout, so the pinning itself is checked in a browser.
    mockFetch(routes)
    renderWithProviders(<Heroes />, { route: '/heroes' })

    const header = (await screen.findByRole('heading', { name: 'Haze' })).closest('.hero-pinned')
    expect(header).toHaveTextContent('15/30')
    expect(header!.closest('section.card')).toBeNull()
    expect(document.querySelector('#hero-record')).toHaveTextContent(/^Record/)
  })

  // ── Popular items ──────────────────────────────────────────────────────────

  it('lists a popular item with both rates, both samples and a link to its page', async () => {
    // Scenarios 97 and 100.
    mockFetch({
      ...routes,
      '/api/popular-items': { ...noPopularItems, reason: null, games: 36, items: [coldFront] },
    })
    renderWithProviders(<Heroes />, { route: '/heroes?badge_min=50' })

    const section = within(await popularSection())
    const row = (await section.findByRole('link', { name: /Cold Front/ })).closest('tr')!
    expect(within(row).getByRole('link')).toHaveAttribute('href', '/items/500?badge_min=50')
    expect(row).toHaveTextContent('1 of 36 games')
    expect(row).toHaveTextContent('CI 0%–14%')
    expect(row).toHaveTextContent('88%')
    expect(row).toHaveTextContent('108,934 games')
    // Color means significance of a verdict, and there is none here.
    expect(row.querySelector('.tone-neutral')).not.toBeNull()
    expect(section.getByText(/E2 \(Jun 1, 2026 to now\): Mystic/)).toBeInTheDocument()
    expect((await popularSection()).textContent).not.toMatch(/should|try |consider|recommended/i)
    expect(section.queryByText(/several patch eras/)).toBeNull()
  })

  it('says the era mix can explain part of a gap when the baseline spans eras', async () => {
    // Scenario 100.
    mockFetch({
      ...routes,
      '/api/popular-items': {
        ...noPopularItems, reason: null, items: [coldFront],
        coverage: { ...noPopularItems.coverage, all_time: true },
      },
    })
    renderWithProviders(<Heroes />, { route: '/heroes' })
    expect(await screen.findByText(/several patch eras/)).toBeInTheDocument()
  })

  it.each([
    // Scenario 96.
    [{ reason: 'too_few_games', games: 4, games_needed: 6, popular_count: null },
      /4 analyzed games on Haze at this scope.*needs 10, so 6 more/],
    [{ reason: 'too_few_games', games: 0, games_needed: 10, popular_count: null },
      /no analyzed games on Haze at this scope.*needs 10/],
    // Scenario 98.
    [{ reason: 'none_below' }, /None of the 12 popular items on Haze/],
    [{ reason: 'nothing_popular', popular_count: 0 }, /No item is bought in 40% or more/],
    // Scenario 99.
    [{ reason: 'no_baseline', games: 4, games_needed: null, popular_count: null, population_games: 0 },
      /no buy-rate data for Haze/],
    [{ reason: 'thin_baseline', games_needed: null, popular_count: null, population_games: 12 },
      /only 12 baseline games on Haze/],
    [{ reason: 'no_comparison', comparison_reason: 'top_bracket', games_needed: null,
      popular_count: null, population_games: null, coverage: null }, /top/i],
    [{ reason: 'no_eras', games_needed: null, popular_count: null, population_games: null,
      coverage: null }, /don’t overlap/],
  ])('explains an empty list: %o', async (overrides, message) => {
    mockFetch({ ...routes, '/api/popular-items': { ...noPopularItems, ...overrides } })
    renderWithProviders(<Heroes />, { route: '/heroes' })
    const section = await popularSection()
    expect(await within(section).findByText(message)).toBeInTheDocument()
    expect(within(section).queryByRole('table')).toBeNull()
    expect(section).not.toHaveTextContent(/\b0%/)
  })

  // ── Ability paths (slice 3.5) ──────────────────────────────────────────────

  const ability = (id: number, name: string) => ({
    ability_id: id, ability_name: name, ability_type: 'signature', image_url: null,
  })
  const [splatter, trick, fixation] = [ability(10, 'Splatter'), ability(20, 'Card Trick'), ability(30, 'Fixation')]
  const third = { ability: fixation, games: 9, considered: 12 }
  const own = {
    games: 9, qualifying: 8, too_short: 1, order_unknown: 0, floor: 5, games_needed: 0,
    paths: [{ abilities: [trick, splatter], games: 6, players: 1, share: 0.75, third: null }],
  }
  const others = {
    reason: null, comparison_reason: null, floor: 30, common_share: 0.25,
    games: 212, qualifying: 189, too_short: 21, order_unknown: 2, players: 184,
    unidentified_games: 0, ranked_games: 76, unranked_games_left_out: 0,
    brackets: [
      { badge_min: 40, badge_max: 49, name: 'Arcanist', earlier_name: null, renamed_at: null },
      { badge_min: 50, badge_max: 59, name: 'Ritualist', earlier_name: null, renamed_at: null },
    ],
    all_time: false,
    eras: [{ era_id: 12, label: 'E2', started_at: '2026-06-01T00:00:00Z', ended_at: null }],
    has_common: true,
    paths: [{ abilities: [splatter, trick], games: 75, players: 71, share: 0.3968, third }],
  }
  const time = (median_s: number | null, games: number) => ({ median_s, games })
  const timing = [
    {
      ability: trick,
      you: { unlocked: time(95, 9), maxed: time(null, 3) },
      population: { unlocked: time(60, 212), maxed: time(1290, 150) },
    },
  ]
  const skillOrder = {
    ...emptySkillOrder, hero_id: 5, games: 9, path: own, population: others, timing,
  }
  const hidden = {
    ...others, reason: 'too_few_players', players: 0, games: 0, qualifying: 0, too_short: 0,
    order_unknown: 0, ranked_games: 0, brackets: [], has_common: null, paths: [],
  }
  const showSkills = async (overrides: object = {}) => {
    mockFetch({ ...routes, '/api/hero-skill-order': { ...skillOrder, ...overrides } })
    renderWithProviders(<Heroes />, { route: '/heroes' })
    return {
      you: await screen.findByRole('region', { name: 'Your ability paths' }),
      them: screen.getByRole('region', { name: 'Other players’ ability paths' }),
    }
  }

  it('shows your path beside the common one, each with its games', async () => {
    // Scenario 104.
    const { you, them } = await showSkills()
    expect(within(you).getByRole('listitem')).toHaveTextContent(/Card Trick.*Splatter.*6 of 8 games \(75%\)/)
    expect(within(them).getByRole('listitem')).toHaveTextContent(
      /Splatter.*Card Trick.*75 of 189 games \(39.7%\), 71 players.*Fixation: 9 of the 12 games/,
    )
    expect(them).not.toHaveTextContent('No common path')
    // Scenario 106: what the counts leave out.
    expect(them).toHaveTextContent('21 games with fewer than two abilities maxed; 2 games where it isn’t known')
  })

  it('states the population in words, with no verdict and no claim about its rank', async () => {
    // Scenario 110.
    const { them } = await showSkills()
    expect(them).toHaveTextContent(
      'From 189 games by 184 players in the matches analyzed on this site, not all of Deadlock: ' +
        'E2 (Jun 1, 2026 to now). Team average ranks: Arcanist to Ritualist. ' +
        '113 of the 189 games have no known rank.',
    )
    const section = them.closest('.ability-paths') as HTMLElement
    expect(section.textContent).not.toMatch(/high.rank|typical player|strength|weakness|win rate|should/i)
    expect(section.querySelector('[class*="tone-"]')).toBeNull()
  })

  it('says when no rank is known at all, and when the player count is a minimum', async () => {
    const { them } = await showSkills({
      population: { ...others, ranked_games: 0, brackets: [], unidentified_games: 3 },
    })
    expect(them).toHaveTextContent('No rank is known for any of these games.')
    expect(them).toHaveTextContent('by at least 184 players')
  })

  it('says there is no common path and still lists the most frequent', async () => {
    // Scenario 105.
    const { them } = await showSkills({
      population: { ...others, has_common: false, paths: [{ ...others.paths[0], share: 0.151 }] },
    })
    expect(them).toHaveTextContent('No common path: the most frequent one covers 15.1% of these games')
    expect(within(them).getAllByRole('listitem')).toHaveLength(1)
  })

  it.each([
    // Scenario 107.
    [{ players: 27 }, /Only 27 other players of Haze.*needs 30 different players/, /no rank/],
    // Scenario 108.
    [{ unranked_games_left_out: 212 },
      /No other players of Haze.*Recent matches carry no rank.*leaves out 212 games on Haze/, null],
    [{ reason: 'no_comparison', comparison_reason: 'no_rank' }, /No current rank is known/, null],
    [{ reason: 'no_eras' }, /don’t overlap/, null],
  ])('hides the comparison and says why: %o', async (overrides, message, absent) => {
    const { you, them } = await showSkills({ population: { ...hidden, ...overrides }, timing: [] })
    expect(them).toHaveTextContent(message)
    if (absent) expect(them).not.toHaveTextContent(absent)
    expect(within(them).queryByRole('list')).toBeNull()
    expect(within(you).getByRole('listitem')).toBeInTheDocument()
  })

  it('counts up to the minimum for your own path and still shows the population', async () => {
    // Scenario 109.
    const { you, them } = await showSkills({
      path: { ...own, games: 2, qualifying: 2, too_short: 0, games_needed: 3, paths: [] },
    })
    expect(you).toHaveTextContent('2 of 5 games')
    expect(within(you).queryByRole('list')).toBeNull()
    expect(within(them).getByRole('listitem')).toBeInTheDocument()
  })

  it('puts both sides’ times on one row, an unknown one as a dash', async () => {
    await showSkills()
    const row = screen.getByRole('columnheader', { name: 'Others max it' }).closest('table')!
      .querySelector('tbody tr')!
    const cells = [...row.querySelectorAll('td')].map((cell) => cell.textContent)
    expect(cells.slice(1)).toEqual(['1:359 games', '1:00212 games', '—3 games, too few', '21:30150 games'])
  })

  it('drops the others’ columns when the comparison is hidden', async () => {
    await showSkills({ population: { ...hidden, players: 27 }, timing: [{ ...timing[0], population: null }] })
    expect(screen.getByRole('columnheader', { name: 'You max it' })).toBeInTheDocument()
    expect(screen.queryByRole('columnheader', { name: /^Others/ })).toBeNull()
  })

  // ── The games behind a matchup ─────────────────────────────────────────────

  it('opens the games behind a matchup row, each linking to its match', async () => {
    // Scenario 101.
    const user = userEvent.setup()
    const fn = mockFetch(routes)
    renderWithProviders(<Heroes />, { route: '/heroes?account_id=1' })

    const toggle = await screen.findByRole('button', { name: /Lash/ })
    expect(toggle).toHaveAttribute('aria-expanded', 'false')
    expect(requests(fn).some((u) => u.includes('/games'))).toBe(false)

    await user.click(toggle)
    const list = await screen.findByRole('list', { name: 'Games against Lash' })
    expect(toggle).toHaveAttribute('aria-expanded', 'true')
    const links = within(list).getAllByRole('link')
    expect(links).toHaveLength(2)
    expect(links[0]).toHaveAttribute('href', '/matches/1001?account_id=1')
    expect(links[0]).toHaveTextContent(/Win.*7\/3\/11.*31:05.*Jun 15, 2026/)
    // Unknown is a dash, never a zero.
    expect(links[1]).toHaveTextContent(/Loss.*—/)
    const url = requests(fn).find((u) => u.includes('/games'))!
    expect(url).toMatch(/^\/api\/matchups\/17\/games\?/)
    expect(url).toContain('hero_id=5')

    await user.click(toggle)
    expect(screen.queryByRole('list', { name: 'Games against Lash' })).toBeNull()
  })

  it('asks for the same In-lane scope as the row', async () => {
    // Scenario 102.
    const user = userEvent.setup()
    const fn = mockFetch(routes)
    renderWithProviders(<Heroes />, { route: '/heroes?in_lane=true' })
    await user.click(await screen.findByRole('button', { name: /Lash/ }))
    expect(await screen.findByText(/in your lane/)).toBeInTheDocument()
    expect(requests(fn).find((u) => u.includes('/games'))).toContain('in_lane=true')
  })

  it('keeps the /player base in match links', async () => {
    const user = userEvent.setup()
    mockFetch(routes)
    renderWithProviders(
      <PlayerProvider pin={{ accountId: 9, basePath: '/player/9' }}>
        <Heroes />
      </PlayerProvider>,
      { route: '/player/9/heroes' },
    )
    await user.click(await screen.findByRole('button', { name: /Lash/ }))
    const list = await screen.findByRole('list', { name: 'Games against Lash' })
    expect(within(list).getAllByRole('link')[0]).toHaveAttribute('href', '/player/9/matches/1001')
  })

  it('leaves the all-heroes grid without expandable rows', async () => {
    // Scenario 103.
    const fn = mockFetch(routes)
    renderWithProviders(<Heroes allHeroes />, { route: '/heroes/all' })
    const row = (await screen.findByText('Lash')).closest('tr')!
    expect(within(row).queryByRole('button', { name: /Lash/ })).toBeNull()
    expect(document.querySelector('[aria-expanded]')).toBeNull()
    expect(requests(fn).some((u) => u.includes('/games') || u.includes('/popular-items'))).toBe(false)
  })
})
