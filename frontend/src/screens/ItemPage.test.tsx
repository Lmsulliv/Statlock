import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { App } from '../App'
import type { CoverageBracket, ItemPageResponse, ItemUse } from '../api/types'
import { baseRoutes, emptyPerformance, playerProfile } from '../test/fixtures'
import { mockFetch, renderWithProviders } from '../test/renderWithProviders'
import { rankSpans } from './itemCoverage'

// The item page (presentation-spec scenarios 68-80). The numbers themselves are the
// server's (crates/api/tests/suite/item_page.rs); this checks what the page says about them.

const ITEM = 500
const bracket = (tier: number, name: string | null, earlier: string | null = null): CoverageBracket => ({
  badge_min: tier * 10,
  badge_max: tier === 11 ? 116 : tier * 10 + 9,
  name,
  earlier_name: earlier,
  renamed_at: earlier && '2026-07-30T17:00:00+00:00',
})

const buyer = (id: number, name: string, overrides = {}) => ({
  hero_id: id,
  hero_name: name,
  hero_image_url: null,
  games: 1000,
  buyers: 600,
  buy_rate: 0.6,
  avg_purchase_s: 300,
  rank_status: 'ranked' as const,
  ...overrides,
})

const page: ItemPageResponse = {
  item: {
    item_id: ITEM,
    name: 'Extra Spirit',
    image_url: null,
    tier: 1,
    slot_type: 'spirit',
    cost: 800,
    is_active: false,
    is_disabled: false,
    details: [
      { type: 'passive', text: ['Deal <b>more</b> damage.'], stats: [{ label: 'Spirit Power', value: '+10' }] },
    ],
    components: [{ item_id: 503, name: 'Extra Regen', image_url: null }],
  },
  population: {
    reason: null,
    comparison_reason: null,
    not_applied: [],
    floor: 30,
    coverage: {
      all_time: true,
      games_used: 5700,
      games_in_scope: 1000000,
      share: 0.0057,
      eras: [
        {
          era_id: null, label: null, started_at: null, ended_at: null,
          used: [bracket(11, 'Eternus')],
          missing: [
            { ...bracket(0, null), reason: 'not_reported' },
            { ...bracket(9, 'Phantom'), reason: 'fetch_failed' },
            { ...bracket(10, 'Ascendant'), reason: 'fetch_failed' },
          ],
        },
      ],
    },
    heroes: [
      buyer(1, 'Mina', { buy_rate: 0.991, avg_purchase_s: 400 }),
      buyer(2, 'Haze'),
      buyer(3, 'Newcomer', { games: 12, buyers: 11, buy_rate: null, rank_status: 'too_few_games' }),
      buyer(4, 'Rat King', { buyers: null, buy_rate: null, avg_purchase_s: null, rank_status: 'few_purchases' }),
    ],
  },
  bought_against: {
    reason: 'none_found', floor: 30, all_time: true, eras: [], brackets: null, matches: 493,
    unranked_matches_left_out: 0, purchases: 123, heroes_tested: 44, pairs_tested: 7040, heroes: [],
  },
  notes: [],
}

const row = {
  hero_id: 13, hero_name: 'Haze', hero_image_url: null,
  difference: 0.0404, ci_low: 0.01, ci_high: 0.0707,
  facing: { matches: 260, players: 1545, buyers: 69 },
  not_facing: { matches: 490, players: 3909, buyers: 54 },
}

const itemRow = {
  item_id: ITEM, item_name: 'Extra Spirit', item_image_url: null, games: 15, wins: 7,
  avg_purchase_s: 420, global_avg_purchase_s: 300, purchase_timing_delta_s: 120,
  winrate: 0.4667, ci_low: 0.25, ci_high: 0.7, global_matches: 600, global_rate: 0.5,
  adjusted_rate: 0.48, delta: -0.02, raw_delta: -0.03,
  verdict: 'clear_weakness' as const, verdict_reason: null,
}

const use: ItemUse = {
  reason: null, games: 60, buyers: 15, buy_rate: 0.25, ci_low: 0.16, ci_high: 0.37,
  heroes: [
    { hero_id: 2, hero_name: 'Haze', hero_image_url: null, hero_games: 57, buyers: 15,
      buy_rate: 0.263, ci_low: 0.17, ci_high: 0.39, population_buy_rate: 0.6,
      population_games: 1000, item: itemRow },
    { hero_id: 5, hero_name: 'Abrams', hero_image_url: null, hero_games: 3, buyers: 0,
      buy_rate: 0, ci_low: 0, ci_high: 0.56, population_buy_rate: 0.3,
      population_games: 900, item: null },
  ],
}

const SELF = [{ account_id: 1, display_name: 'me', is_self: true }]
const withPopulation = (changes: Partial<ItemPageResponse['population']>) => ({
  ...page, population: { ...page.population, ...changes },
})
const withAgainst = (changes: Partial<ItemPageResponse['bought_against']>) => ({
  ...page, bought_against: { ...page.bought_against, ...changes },
})
const note = (changes: Partial<ItemPageResponse['notes'][number]> = {}) => ({
  text: 'FAKE NOTE for tests', written_on: '2026-06-20', enemy_hero: null, is_stale: false,
  era: { label: 'Minor Update (Jun 11)', started_at: '2026-06-11T00:00:00Z' }, ...changes,
})
const withItem = (changes: Partial<ItemPageResponse['item']>) => ({
  ...page, item: { ...page.item, ...changes },
})
const routes = (extra: Record<string, unknown> = {}) => ({
  ...baseRoutes,
  '/api/accounts': SELF,
  '/api/items/500': page,
  '/api/items/500/use': use,
  ...extra,
})
const open = (path = '/items/500') => renderWithProviders(<App />, { route: path })
const requested = (fn: ReturnType<typeof mockFetch>) =>
  fn.mock.calls.map((c) => String(c[0])).filter((u) => u.startsWith('/api/items/'))
const card = async (title: string) =>
  within((await screen.findByRole('heading', { name: title })).closest('.card') as HTMLElement)

describe('ItemPage', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('ranks heroes with sample sizes and times, and leads with what is covered (68, 72)', async () => {
    mockFetch(routes())
    open()
    const who = await card('Who buys it, and when')
    const rows = who.getAllByRole('row').slice(1).map((r) => r.textContent)
    expect(rows[0]).toContain('Mina')
    expect(rows[0]).toContain('99.1%')
    expect(rows[0]).toContain('600 of 1,000')
    expect(rows[0]).toContain('6:40')
    expect(rows).toHaveLength(2)
    expect(
      who.getByText('Covers Eternus only: 0.6% of games at this scope (5,700 of 1,000,000 player-games).'),
    ).toBeInTheDocument()
    expect(who.getByText(/Missing:/)).toHaveTextContent(
      'Missing: Phantom to Ascendant (the request to deadlock-api failed and will be retried); ' +
        'games with no recorded rank (deadlock-api reports no item data for them).',
    )
  })

  it('names unranked heroes below the table, never as 0% (71)', async () => {
    mockFetch(routes())
    open()
    const who = await card('Who buys it, and when')
    expect(who.getByText(/under 30 games at this scope/)).toHaveTextContent('Newcomer (12)')
    expect(who.getByText(/bought too rarely to be reported/)).toHaveTextContent('Rat King')
    expect(who.queryByText('0.0%')).not.toBeInTheDocument()
  })

  it('sorts by purchase time on request', async () => {
    mockFetch(routes())
    open()
    const who = await card('Who buys it, and when')
    await userEvent.click(who.getByRole('columnheader', { name: /Average purchase time/ }))
    expect(who.getAllByRole('row')[1]).toHaveTextContent('Haze')
  })

  it('renders item text as text, never as HTML', async () => {
    mockFetch(routes())
    open()
    const what = await card('What it does')
    expect(what.getByText('Deal <b>more</b> damage.')).toBeInTheDocument()
    expect(what.getByText('Tier 1 · Spirit · 800 souls')).toBeInTheDocument()
    expect(what.getByRole('link', { name: /Extra Regen/ })).toHaveAttribute('href', '/items/503')
  })

  it('shows only the stats of an item with no description (69)', async () => {
    const details = [{ type: null, text: [], stats: [{ label: 'Ammo', value: '+30%' }] }]
    mockFetch(routes({ '/api/items/500': withItem({ details }) }))
    const { container } = open()
    const what = await card('What it does')
    expect(what.getByText('+30%')).toBeInTheDocument()
    expect(container.querySelectorAll('.item-text')).toHaveLength(0)
    expect(what.queryByText(/description/i)).not.toBeInTheDocument()
  })

  it('explains a disabled item and still shows your past use (70)', async () => {
    mockFetch(routes({
      '/api/items/500': {
        ...withItem({ is_disabled: true }),
        population: { ...page.population, reason: 'no_purchases', heroes: [] },
      },
    }))
    open()
    expect(await screen.findByText(/No longer in the shop\./)).toBeInTheDocument()
    expect(screen.getByText(/No purchases are reported for this item/)).toBeInTheDocument()
    expect(await screen.findByText('15 of 57 games')).toBeInTheDocument()
  })

  it('lists who it is bought more often against, with both samples (84)', async () => {
    mockFetch(routes({ '/api/items/500': withAgainst({ reason: null, heroes: [row] }) }))
    open()
    const against = await card('Bought more often against')
    const haze = against.getAllByRole('row')[1]
    expect(haze).toHaveTextContent('Haze')
    expect(haze).toHaveTextContent('+4.0 points')
    expect(haze).toHaveTextContent('+1.0 to +7.1 points')
    expect(haze).toHaveTextContent('69 of 1,545 players, 260 matches')
    expect(haze).toHaveTextContent('54 of 3,909 players, 490 matches')
    // Behaviour only: no verdict, no verdict color, no claim that it works.
    expect(haze.querySelector('[class*="tone-"]')).toBeNull()
    expect(against.queryByText(/counter/i)).not.toBeInTheDocument()
    expect(against.getByText(/not proof that the item works/)).toBeInTheDocument()
  })

  it('says why no hero is listed, and from which matches (85, 87)', async () => {
    mockFetch(routes())
    open()
    const against = await card('Bought more often against')
    expect(against.getByText(/large enough to rule out chance/)).toHaveTextContent('44 enemy heroes')
    expect(
      against.getByText('From the 493 Normal matches analyzed on this site, not all of Deadlock: all eras, all ranks.'),
    ).toBeInTheDocument()
    expect(against.queryByRole('table')).not.toBeInTheDocument()
  })

  it('names the eras and ranks of a narrower scope (87)', async () => {
    mockFetch(routes({
      '/api/items/500': withAgainst({
        all_time: false,
        eras: [{ era_id: 12, label: 'Minor Update (Jun 11)', started_at: '2026-06-11T00:00:00Z', ended_at: null }],
        brackets: [bracket(4, 'Arcanist'), bracket(5, 'Ritualist')],
      }),
    }))
    open()
    expect(await screen.findByText(/^From the 493 Normal matches/)).toHaveTextContent(
      'Minor Update (Jun 11) (Jun 11, 2026 to now), Arcanist to Ritualist.',
    )
  })

  it('says a rank range drops recent matches (88)', async () => {
    mockFetch(routes({
      '/api/items/500': withAgainst({
        reason: 'too_few_matches', matches: 20, unranked_matches_left_out: 307,
        brackets: [bracket(5, 'Ritualist')], heroes_tested: 0, pairs_tested: 0,
      }),
    }))
    open()
    const against = await card('Bought more often against')
    expect(against.getByText(/^Too few matches/)).toHaveTextContent('at least 30 matches')
    expect(against.getByText(/^Recent matches carry no rank/)).toHaveTextContent('307 matches')
  })

  it('says an item is bought too rarely to compare', async () => {
    mockFetch(routes({ '/api/items/500': withAgainst({ reason: 'too_few_purchases', purchases: 12 }) }))
    open()
    const against = await card('Bought more often against')
    expect(against.getByText(/^Too few purchases/)).toHaveTextContent('12 times')
  })

  it('shows a current note as opinion, apart from the statistics (89)', async () => {
    mockFetch(routes({ '/api/items/500': { ...page, notes: [note()] } }))
    open()
    const notes = await card('Notes')
    expect(notes.getByText('FAKE NOTE for tests')).toBeInTheDocument()
    expect(notes.getByText(/author’s opinion/)).toBeInTheDocument()
    expect(notes.getByText(/Written Jun 20, 2026/)).toHaveTextContent('Minor Update (Jun 11)')
    expect(notes.queryByText(/older patch/i)).not.toBeInTheDocument()
  })

  it('marks a stale note and names its era and hero (90)', async () => {
    const stale = note({
      is_stale: true,
      enemy_hero: { hero_id: 13, hero_name: 'Haze', hero_image_url: null },
      era: { label: 'Urn Update 4', started_at: '2026-06-04T00:00:00Z' },
    })
    mockFetch(routes({ '/api/items/500': { ...page, notes: [stale] } }))
    open()
    const notes = await card('Notes')
    expect(notes.getByText('Older patch: written for Urn Update 4')).toBeInTheDocument()
    expect(notes.getByText('Against Haze')).toBeInTheDocument()
  })

  it('has no notes section without a note (91)', async () => {
    mockFetch(routes())
    open()
    await card('Bought more often against')
    expect(screen.queryByRole('heading', { name: 'Notes' })).not.toBeInTheDocument()
  })

  it('leaves the section out under Street Brawl but keeps the notes', async () => {
    mockFetch(routes({
      '/api/items/500': {
        ...withPopulation({ reason: 'street_brawl', coverage: null, heroes: [] }),
        bought_against: { ...page.bought_against, reason: 'street_brawl', matches: null },
        notes: [note()],
      },
    }))
    open('/items/500?game_mode=4')
    await card('Notes')
    expect(screen.queryByText('Bought more often against')).not.toBeInTheDocument()
  })

  it('mentions the comparison line only when a bar has one', async () => {
    const alone = { ...use, heroes: use.heroes.map((h) => ({ ...h, population_buy_rate: null })) }
    mockFetch(routes({ '/api/items/500/use': alone }))
    open()
    expect(await screen.findByText(/You bought it in 15 of your/)).not.toHaveTextContent('dashed line')
  })

  it('says why an item bought too rarely anywhere has no ranking', async () => {
    mockFetch(routes({ '/api/items/500': withPopulation({ reason: 'no_purchases', heroes: [] }) }))
    open()
    expect(await screen.findByText(/^Too few purchases to show\./)).toBeInTheDocument()
  })

  it('shows your buy rate neutrally, with timing and the item verdict (74)', async () => {
    mockFetch(routes())
    open()
    const yours = await card('Your use')
    const haze = (await yours.findByText('15 of 57 games')).closest('tr') as HTMLElement
    expect(haze).toHaveTextContent('2:00 later')
    expect(within(haze).getByText('Weakness')).toHaveClass('tone-neg')
    expect(haze.querySelector('.interval-bar')).toHaveClass('tone-neutral')
    expect(yours.getByText('Never bought on this hero').closest('tr')).toHaveTextContent('Abrams')
  })

  it('says in one sentence that you never bought it (73)', async () => {
    const never = { ...use, buyers: 0, buy_rate: 0, ci_low: 0, ci_high: 0.06 }
    mockFetch(routes({ '/api/items/500/use': never }))
    open()
    const yours = await card('Your use')
    expect(
      await yours.findByText(
        'You haven’t bought Extra Spirit in any of your 60 analyzed games at this scope (95% interval: 0.0% to 6.0% of games).',
      ),
    ).toBeInTheDocument()
    expect(yours.queryByRole('table')).not.toBeInTheDocument()
  })

  it('leaves Your use out, and asks for nothing, with no account (75, 77)', async () => {
    const fn = mockFetch(routes({
      '/api/accounts': [],
      '/api/items/500': withPopulation({ not_applied: ['since-return', 'bracket-above'] }),
    }))
    open('/items/500?compare_to=bracket-above&date_window=since-return')
    const who = await card('Who buys it, and when')
    expect(who.getByText(/One bracket above my rank.*not applied/)).toBeInTheDocument()
    expect(who.getByText(/Since I came back.*not applied/)).toBeInTheDocument()
    expect(who.getByText('Mina')).toBeInTheDocument()
    expect(screen.queryByText('Your use')).not.toBeInTheDocument()
    expect(requested(fn).every((u) => !u.includes('/use') && !u.includes('account_id'))).toBe(true)
  })

  it('sends the account to the public endpoint only when a setting needs it', async () => {
    const fn = mockFetch(routes())
    const { unmount } = open('/items/500?era_ids=1')
    await card('Your use')
    const [first] = requested(fn)
    expect(first).toContain('era_ids=1')
    expect(first).not.toContain('account_id')
    await waitFor(() => expect(requested(fn).some((u) => u.includes('/use?') && u.includes('account_id=1'))).toBe(true))
    unmount()

    const again = mockFetch(routes())
    open('/items/500?compare_to=bracket-above')
    await card('Your use')
    expect(requested(again)[0]).toContain('account_id=1')
  })

  it('keeps the public sections and hides a private account in the owner app (76)', async () => {
    mockFetch(routes({ '/api/items/500/use': notAvailable }))
    open('/items/500?account_id=9')
    expect(await (await card('Your use')).findByText('This profile isn’t available.')).toBeInTheDocument()
    expect(screen.getByText('Mina')).toBeInTheDocument()
  })

  it('shows the unavailable notice above the public sections on a private profile (76)', async () => {
    const fn = mockFetch(routes({ '/api/players/': notAvailable }))
    open('/player/900000/items/500')
    expect(await screen.findByText('This profile isn’t available.')).toBeInTheDocument()
    expect(await screen.findByText('Mina')).toBeInTheDocument()
    expect(screen.queryByText('Your use')).not.toBeInTheDocument()
    expect(requested(fn).some((u) => u.includes('/use'))).toBe(false)
  })

  it('works under /player with links that stay there (79)', async () => {
    const fn = mockFetch(routes({ '/api/players/900000/profile': playerProfile(900000) }))
    open('/player/900000/items/500?era_ids=1')
    expect(await screen.findByText('Public profile')).toBeInTheDocument()
    expect(await screen.findByRole('link', { name: /Extra Regen/ })).toHaveAttribute(
      'href', '/player/900000/items/503?era_ids=1')
    await card('Your use')
    await waitFor(() => expect(requested(fn).some((u) => u.includes('account_id=900000'))).toBe(true))
  })

  it('shows only the reference section under Street Brawl (78)', async () => {
    const fn = mockFetch(routes({
      '/api/items/500': withPopulation({ reason: 'street_brawl', coverage: null, heroes: [] }),
    }))
    open('/items/500?game_mode=4')
    expect(await screen.findByText('Deal <b>more</b> damage.')).toBeInTheDocument()
    expect(screen.getByText(/cover Normal matches only/)).toBeInTheDocument()
    expect(screen.queryByText('Your use')).not.toBeInTheDocument()
    expect(requested(fn).some((u) => u.includes('/use'))).toBe(false)
  })

  it('gives the reason when there is no bracket above', async () => {
    mockFetch(routes({
      '/api/items/500': withPopulation({
        reason: 'no_comparison', comparison_reason: 'top_bracket', coverage: null, heroes: [],
      }),
    }))
    open('/items/500?compare_to=bracket-above')
    const who = await card('Who buys it, and when')
    expect(who.getByText(/already in the top bracket/)).toBeInTheDocument()
  })

  it.each(['/items/99', '/items/abc'])('says %s is not found (80)', async (path) => {
    mockFetch(routes({
      '/api/items/99': () => new Response('{"detail": "Item not found"}', { status: 404 }),
    }))
    open(path)
    expect(await screen.findByText('Item not found')).toBeInTheDocument()
    expect(screen.queryByText(/Couldn’t reach the API/)).not.toBeInTheDocument()
  })
})

function notAvailable() {
  return new Response(JSON.stringify({ detail: "This profile isn't available." }), { status: 404 })
}

// Scenario 79: the two places that link here, in the owner app and on a public profile.
describe('links to the item page', () => {
  afterEach(() => vi.unstubAllGlobals())

  const match = {
    match_id: 123, start_time: '2026-01-01T12:00:00Z', duration_s: 1800, game_mode: '1',
    winning_team: 0, average_badge_team0: null, average_badge_team1: null, account_id: 1,
    players: [], abilities: [], deaths: [], trades: [],
    purchases: [
      { item_id: ITEM, item_name: 'Extra Spirit', item_image_url: null, purchase_time_s: 60, sold_time_s: 0 },
    ],
  }
  const linking = routes({
    '/api/items': [itemRow],
    '/api/matches': match,
    '/api/matchups': [],
    '/api/laning': [],
    '/api/performance': emptyPerformance,
    '/api/players/900000/profile': playerProfile(900000),
  })

  it.each([
    ['/heroes?badge_min=50', '/items/500?badge_min=50'],
    ['/matches/123?badge_min=50', '/items/500?badge_min=50'],
    ['/player/900000/heroes?badge_min=50', '/player/900000/items/500?badge_min=50'],
    ['/player/900000/matches/123?badge_min=50', '/player/900000/items/500?badge_min=50'],
  ])('from %s', async (from, to) => {
    mockFetch(linking)
    open(from)
    const link = await screen.findByRole('link', { name: /Extra Spirit/ })
    expect(link).toHaveAttribute('href', to)
    expect(link.querySelector('.hero-icon')).toBeInTheDocument()
    await userEvent.click(link)
    expect(await screen.findByRole('heading', { name: 'What it does' })).toBeInTheDocument()
  })
})

describe('rankSpans', () => {
  it('joins neighbours, splits at gaps, and never joins unranked games to a rank', () => {
    expect(
      rankSpans([bracket(0, null), bracket(1, 'Initiate'), bracket(2, 'Seeker'), bracket(5, 'Mystic')]),
    ).toBe('games with no recorded rank, Initiate to Seeker, Mystic')
  })

  it('gives the old names too when a span covers the rename (93)', () => {
    const [arcanist, ritualist] = [bracket(4, 'Sentinel', 'Arcanist'), bracket(5, 'Mystic', 'Ritualist')]
    expect(rankSpans([ritualist])).toBe('Mystic (Ritualist before Jul 30, 2026)')
    expect(rankSpans([arcanist, ritualist])).toBe('Sentinel to Mystic (Arcanist to Ritualist before Jul 30, 2026)')
    // One end kept its name, so the old span repeats it.
    expect(rankSpans([bracket(7, 'Emissary', 'Archon'), bracket(8, 'Oracle')])).toBe(
      'Emissary to Oracle (Archon to Oracle before Jul 30, 2026)',
    )
  })
})
