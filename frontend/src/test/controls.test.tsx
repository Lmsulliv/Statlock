import { act, fireEvent, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { App } from '../App'
import { MatchupTable } from '../screens/heroes/MatchupTable'
import type { MatchupRow } from '../api/types'
import { baseRoutes, emptyPerformance, emptyTrends, heroRecord, sync } from './fixtures'
import { mockFetch, renderWithProviders } from './renderWithProviders'

const overview = {
  account_id: 1, mmr_series: [], seasons: [], current_rank: null, sync, provisional: true,
  last_matches: [
    {
      match_id: 77, hero_id: 5, hero_name: 'Haze', image_url: null, won: true, kills: 1, deaths: 2,
      assists: 3, net_worth: 4000, start_time: '2026-11-28T03:00:00Z', game_mode: '1',
      analysis_state: 'queued',
    },
  ],
}
const improvement = {
  confirmed_weaknesses: [], confirmed_strengths: [], watch_list: [], win_conditions: [], habits: [],
}
const routes = {
  ...baseRoutes,
  '/api/overview': overview,
  '/api/improvement': improvement,
  '/api/matchups': [],
  '/api/items': [],
  '/api/laning': [],
  '/api/performance': emptyPerformance,
  '/api/trends': emptyTrends,
  '/api/heroes': [{ hero_id: 5, name: 'Haze', image_url: null }],
}
const urls = (fn: ReturnType<typeof vi.fn>, path: string) =>
  fn.mock.calls.map((c) => String(c[0])).filter((u) => u.split('?')[0] === path)
const printed = (container: HTMLElement) => container.querySelector('.scope-active')!.textContent

const open = (route: string, more = {}) => {
  const fn = mockFetch({ ...routes, ...more })
  return { fn, ...renderWithProviders(<App />, { route }) }
}

afterEach(() => vi.unstubAllGlobals())

describe('Scope controls', () => {
  it('each have a name', async () => {
    open('/')
    for (const name of ['Account', 'My hero', 'Start era', 'End era', 'Dates', 'Compare against', 'Mode'])
      expect(await screen.findByRole('combobox', { name })).toBeInTheDocument()
    expect(screen.getByRole('spinbutton', { name: 'Min games' })).toBeInTheDocument()
  })

  it('say which lane view is on', async () => {
    open('/')
    await userEvent.click(screen.getByRole('button', { name: 'In-lane' }))
    expect(screen.getByRole('button', { name: 'In-lane' })).toHaveAttribute('aria-pressed', 'true')
    expect(screen.getByRole('button', { name: 'Overall' })).toHaveAttribute('aria-pressed', 'false')
  })

  it('fold behind a button that says whether they are open', async () => {
    open('/')
    const button = screen.getByRole('button', { name: 'Change scope' })
    expect(button).toHaveAttribute('aria-expanded', 'false')
    await userEvent.click(button)
    expect(button).toHaveAttribute('aria-expanded', 'true')
  })

  it('keep a hero the account has not played selected', async () => {
    const { container } = open('/?hero_id=99')
    await waitFor(() => expect(screen.getByLabelText('My hero')).toHaveValue('99'))
    expect(screen.getByRole('option', { name: 'Hero 99' })).toBeInTheDocument()
    expect(printed(container)).toContain('as Hero 99')
  })

  it('let Min games be cleared and retyped before anything is requested', async () => {
    const { fn } = open('/improvement')
    const field = await screen.findByLabelText('Min games')
    await userEvent.clear(field)
    expect(field).toHaveValue(null)
    await userEvent.type(field, '12{Enter}')
    await waitFor(() => expect(urls(fn, '/api/improvement').slice(-1)[0]).toContain('min_games=12'))
    expect(urls(fn, '/api/improvement')).toHaveLength(2)
  })

  it.each([
    ['/', true],
    ['/improvement', true],
    ['/heroes', false],
    ['/performance', false],
  ])('show Min games only where it filters (%s)', async (route, shown) => {
    const { container } = open(route)
    await screen.findByLabelText('My hero')
    expect(screen.queryByLabelText('Min games') !== null).toBe(shown)
    expect(printed(container)!.includes('min 3 games')).toBe(shown)
  })
})

describe('The printed scope on the Heroes tab', () => {
  it('names the most played hero when that is what the page shows', async () => {
    const { container } = open('/heroes')
    await waitFor(() => expect(printed(container)).toContain('as Haze (most played)'))
  })

  it('says all heroes on the grid, whose title names a hero filter', async () => {
    const all = open('/heroes/all')
    expect(await screen.findByText('Matchups across all heroes')).toBeInTheDocument()
    expect(printed(all.container)).toContain('all my heroes')
    all.unmount()
    open('/heroes/all?hero_id=5')
    expect(await screen.findByText('Matchups as Haze')).toBeInTheDocument()
  })
})

describe('Requests', () => {
  it('carry only the settings their endpoint uses', async () => {
    const { fn } = open('/heroes?hero_id=5&in_lane=true&min_games=9&compare_to=bracket-above')
    await waitFor(() => expect(urls(fn, '/api/performance')).toHaveLength(1))
    expect(urls(fn, '/api/hero-records')[0]).not.toMatch(/hero_id|in_lane|min_games|compare_to/)
    expect(urls(fn, '/api/performance')[0]).not.toMatch(/hero_id|in_lane|min_games/)
    expect(urls(fn, '/api/performance')[0]).toContain('compare_to=bracket-above')
    expect(urls(fn, '/api/matchups')[0]).toMatch(/hero_id=5.*in_lane=true/)
    expect(urls(fn, '/api/heroes')[0]).toBe('/api/heroes?game_mode=1')
  })

  it('are not repeated for account-wide data when another hero is picked', async () => {
    const { fn } = open('/heroes')
    await userEvent.click(await screen.findByRole('link', { name: /Abrams/ }))
    await waitFor(() => expect(urls(fn, '/api/matchups')).toHaveLength(2))
    for (const path of ['/api/hero-records', '/api/laning', '/api/performance'])
      expect(urls(fn, path)).toHaveLength(1)
  })

  it('keep the last answer up, marked as old, until a new scope has one', async () => {
    let release = () => {}
    const slow = new Promise<void>((resolve) => (release = resolve))
    const answers = mockFetch({
      ...routes,
      '/api/hero-records': { provisional: false, heroes: [heroRecord(5, 'Haze', 30)] },
    })
    vi.stubGlobal('fetch', async (url: string) => {
      if (url.startsWith('/api/hero-records') && url.includes('badge_min=50')) await slow
      return answers(url)
    })
    const { container } = renderWithProviders(<App />, { route: '/heroes' })
    const list = await screen.findByRole('navigation', { name: 'Played heroes' })
    fireEvent.click(screen.getByRole('button', { name: /All ranks/ }))
    fireEvent.change(screen.getByLabelText('Lowest rank'), { target: { value: '5' } })
    expect(list).toBeInTheDocument()
    expect(container.querySelector('[aria-busy="true"]')).toContainElement(list)
    await act(async () => release())
    await waitFor(() => expect(container.querySelector('[aria-busy="true"]')).toBeNull())
  })

  it("never show one hero's numbers under another's name, and keep the page around them", async () => {
    let release = () => {}
    const slow = new Promise<void>((resolve) => (release = resolve))
    const enemy = {
      ...heroRecord(9, 'Vindicta', 12),
      enemy_hero_id: 9, enemy_hero_name: 'Vindicta', enemy_hero_image_url: null,
      kills_by_them_on_you: 0, kills_by_you_on_them: 0, verdict_reason: null,
    }
    const answers = mockFetch({ ...routes, '/api/matchups': [enemy] })
    vi.stubGlobal('fetch', async (url: string) => {
      if (url.includes('hero_id=7')) await slow
      return answers(url)
    })
    renderWithProviders(<App />, { route: '/heroes?hero_id=5' })
    expect(await screen.findByText('Vindicta')).toBeInTheDocument()
    const list = screen.getByRole('navigation', { name: 'Played heroes' })
    const laning = await screen.findByText(/No laning data for this hero/)

    await userEvent.click(screen.getByRole('link', { name: /Abrams/ }))
    const matchups = (await screen.findByText('Matchups on Abrams')).closest('section')!
    expect(within(matchups).getByText('Loading…')).toBeInTheDocument()
    expect(screen.queryByText('Vindicta')).not.toBeInTheDocument()
    expect(list).toBeInTheDocument()
    expect(laning).toBeInTheDocument()
    await act(async () => release())
    expect(await within(matchups).findByText('Vindicta')).toBeInTheDocument()
  })

  it("never keep another account's answer up", async () => {
    let release = () => {}
    const slow = new Promise<void>((resolve) => (release = resolve))
    const answers = mockFetch({
      ...routes,
      '/api/accounts': [
        { account_id: 1, display_name: 'me', is_self: true },
        { account_id: 2, display_name: 'friend', is_self: false },
      ],
    })
    vi.stubGlobal('fetch', async (url: string) => {
      if (url.includes('account_id=2')) await slow
      return answers(url)
    })
    renderWithProviders(<App />, { route: '/heroes' })
    const list = await screen.findByRole('navigation', { name: 'Played heroes' })
    await screen.findByRole('option', { name: 'friend' })
    fireEvent.change(screen.getByLabelText('Account'), { target: { value: '2' } })
    await waitFor(() => expect(list).not.toBeInTheDocument())
    await act(async () => release())
  })
})

describe('Tables', () => {
  const row = (id: number, name: string, games: number) =>
    ({
      ...heroRecord(id, name, games),
      enemy_hero_id: id, enemy_hero_name: name, enemy_hero_image_url: null,
      kills_by_them_on_you: 0, kills_by_you_on_them: 0, verdict_reason: null,
    }) as unknown as MatchupRow

  it('sort from the keyboard', async () => {
    renderWithProviders(<MatchupTable rows={[row(1, 'Abrams', 5), row(2, 'Haze', 30)]} />)
    const games = screen.getByRole('button', { name: /Record|Games|Sample/ })
    games.focus()
    await userEvent.keyboard('{Enter}')
    expect(games.closest('th')).toHaveAttribute('aria-sort', 'descending')
    const rows = within(screen.getByRole('table')).getAllByRole('row')
    expect(rows[1]).toHaveTextContent('Haze')
  })

  it.each(['{Enter}', ' '])('explain an analysis tag on %j without opening its match', async (key) => {
    const { fn } = open('/')
    const tag = (await screen.findByText('Queued')).closest<HTMLElement>('.infotip')!
    tag.focus()
    await userEvent.keyboard(key)
    expect(screen.getByRole('tooltip')).toBeInTheDocument()
    expect(urls(fn, '/api/matches/77')).toHaveLength(0)
  })
})
