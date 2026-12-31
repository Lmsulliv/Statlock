import { screen, within } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type {
  DigestSummary,
  HabitEntry,
  HabitGroup,
  ImprovementEntry,
  SummaryEntry,
  SummarySide,
  WinCondition,
} from '../api/types'
import { heroRecords, sync } from '../test/fixtures'
import { mockFetch, renderWithProviders } from '../test/renderWithProviders'
import { Improvement } from './Improvement'
import { Overview } from './Overview'

// The rendered half of acceptance scenarios 45, 47, 49, 50 and 52-55 (docs/presentation-spec.md).
// The grouping, order and verdicts are the server's; this only checks they are
// printed as they arrive.

const denies: HabitEntry = {
  kind: 'habit', report: 'performance', hero_id: 1, hero_name: 'Infernus', hero_image_url: null,
  key: 'denies', label: 'Denies', higher_is_better: true, games: 37,
  mean: 1.5, ci_low: 1, ci_high: 2, baseline_mean: 4.7, baseline_games: 1400, delta: -3.2,
  priority: 1.7, verdict: 'clear_weakness', verdict_reason: null,
}
const deaths: HabitEntry = {
  ...denies, key: 'deaths', label: 'Deaths', higher_is_better: false,
  mean: 5.25, ci_low: 4.1, ci_high: 6.4, baseline_mean: 7.5, delta: -2.25,
  verdict: 'clear_strength',
}
const laneDenies: HabitEntry = {
  ...denies, report: 'laning', label: 'Denies @ lane end', games: 35, verdict: 'leaning_weakness',
}

const infernus: HabitGroup = {
  hero_id: 1, hero_name: 'Infernus', hero_image_url: null, provisional: true,
  confirmed_weaknesses: [denies], confirmed_strengths: [deaths], watch_list: [laneDenies],
}
const ivy: HabitGroup = {
  hero_id: 2, hero_name: 'Ivy', hero_image_url: null, provisional: false,
  confirmed_weaknesses: [], watch_list: [],
  confirmed_strengths: [{ ...deaths, hero_id: 2, hero_name: 'Ivy' }],
}

const digest = (habits: HabitGroup[]) => ({
  confirmed_weaknesses: [], confirmed_strengths: [], watch_list: [], win_conditions: [], habits,
})

function open(habits: HabitGroup[], route = '/improvement') {
  mockFetch({ '/api/improvement': digest(habits), '/api/heroes': [], '/api/sync-status': sync })
  return renderWithProviders(<Improvement />, { route })
}

const cards = (container: HTMLElement) =>
  [...container.querySelectorAll<HTMLDetailsElement>('details.habit-hero')]

describe('Improvement habits', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('prints each habit as a sentence with both samples and the interval', async () => {
    const { container } = open([infernus])
    await screen.findByText('Habits by hero')
    const text = container.textContent
    expect(text).toContain(
      'Denies on Infernus (37 games): you average 1.5 vs 4.7 for other Infernus players' +
        ' (1,400 games) [CI 1–2].')
    expect(text).toContain(
      'Deaths on Infernus (37 games): you average 5.25 vs 7.5 for other Infernus players' +
        ' (1,400 games) [CI 4.1–6.4].')
  })

  it('gives each hero a card in server order, with only the first one open', async () => {
    const { container } = open([infernus, ivy])
    await screen.findByText('Habits by hero')
    const [first, second] = cards(container)
    expect(first.open).toBe(true)
    expect(second.open).toBe(false)
    expect(first.querySelector('summary')).toHaveTextContent(
      'Infernus1 weakness · 1 strength · 1 to watch')
    expect(second.querySelector('summary')).toHaveTextContent('Ivy1 strength')
    expect(within(first).getByText(/early results/)).toBeInTheDocument()
    expect(within(second).queryByText(/early results/)).not.toBeInTheDocument()
  })

  it('keeps an unconfirmed habit in the collapsed watch list only (scenarios 5 and 47)', async () => {
    const { container } = open([infernus])
    const entry = (await screen.findByText('Denies @ lane end on Infernus')).closest('li')
    const watch = container.querySelector<HTMLDetailsElement>('details.habit-watch')!
    expect(watch).toContainElement(entry)
    expect(watch.querySelectorAll('li')).toHaveLength(1)
    expect(watch.open).toBe(false)
    expect(entry).toHaveTextContent('Need more games to confirm.')
  })

  it('names the comparison group', async () => {
    mockFetch({
      '/api/improvement': digest([ivy]),
      '/api/scope-comparison': {
        compare_to: 'bracket-above', reason: null, current_rank: { name: 'Sentinel', badge: 46 },
        bracket: { tier: 5, name: 'Mystic', badge_min: 50, badge_max: 59 },
        local_games: 1540, local_newest_match_at: null, local_bracket_name: null,
      },
    })
    const { container } = renderWithProviders(<Improvement />, {
      route: '/improvement?compare_to=bracket-above',
    })
    await screen.findByText('Habits by hero')
    expect(container.textContent).toContain('vs 7.5 for Mystic Ivy players (1,400 games)')
  })
})

// ── The summary (scenarios 50 and 52-55) ─────────────────────────────────────

const plain = (e: ImprovementEntry): SummaryEntry => ({ ...e, association: null })
const habit = (e: HabitEntry, association: WinCondition | null = null): SummaryEntry => ({
  ...e, provisional: false, association,
})

const haze: ImprovementEntry = {
  kind: 'matchup', subject: 'Haze', games: 12, wins: 3,
  winrate: 0.25, ci_low: 0.09, ci_high: 0.53, global_matches: 400, global_rate: 0.51,
  adjusted_rate: 0.4, delta: -0.11, raw_delta: -0.26, verdict: 'clear_weakness',
}
const reverb: ImprovementEntry = {
  ...haze, kind: 'item', subject: 'Mystic Reverb', hero_id: 1,
}
const wonLane: WinCondition = {
  key: 'won_lane', label: 'Won the lane', description: 'Net worth at lane end',
  met: { n: 20, wins: 13, rate: 0.65, ci_low: 0.43, ci_high: 0.82 },
  not_met: { n: 30, wins: 12, rate: 0.4, ci_low: 0.25, ci_high: 0.58 },
  gap: 0.25, gap_low: 0.05, gap_high: 0.9,
}

const nothing: SummarySide = { entries: [], confirmed: 0, leaning: 0 }
// Deliberately not in any order the browser could derive (leaning before confirmed).
const full: DigestSummary = {
  work_on: { entries: [habit(laneDenies), plain({ ...reverb, hero_name: 'Infernus' }), plain(haze)], confirmed: 60, leaning: 107 },
  strengths: { entries: [habit(deaths)], confirmed: 1, leaning: 0 },
}

const overviewRoutes = {
  '/api/overview': {
    account_id: 1, mmr_series: [], current_rank: null, seasons: [], last_matches: [], sync,
    provisional: false,
  },
  '/api/ranks': [],
  '/api/accounts/1/progress': {
    account_id: 1, known: 0, analyzed: 0,
    prioritized_pending: 0, backfill_pending: 0, deferred: 0, unavailable: 0,
  },
  '/api/hero-records': heroRecords,
  '/api/heroes': [],
  '/api/sync-status': sync,
}

function openSummary(
  screenElement: JSX.Element,
  summary: DigestSummary,
  extra: Record<string, unknown> = {},
  route = '/',
) {
  mockFetch({ ...overviewRoutes, '/api/improvement': { ...digest([infernus]), summary, ...extra } })
  return renderWithProviders(screenElement, { route })
}

const summaryText = (container: HTMLElement) =>
  container.querySelector('.digest-summary')!.closest('.card')!.textContent
const leads = (container: HTMLElement) =>
  [...container.querySelectorAll('.digest-summary > section')].map((side) =>
    [...side.querySelectorAll('.focus-card strong')].map((el) => el.textContent),
  )

describe('Digest summary', () => {
  afterEach(() => vi.unstubAllGlobals())

  it.each([
    ['Improvement', <Improvement />, 'Start here'],
    ['Overview', <Overview />, 'Focus areas'],
  ])('renders the server order and counts on %s (scenarios 50 and 55)', async (_, el, heading) => {
    const { container } = openSummary(el, full)
    await screen.findByText(heading)
    expect(leads(container)).toEqual([
      ['Denies @ lane end on Infernus', 'With Mystic Reverb on Infernus', 'Against Haze'],
      ['Deaths on Infernus'],
    ])
    const text = summaryText(container)
    expect(text).toContain('60 confirmed weaknesses at this scope, 107 more possible.')
    expect(text).toContain('1 confirmed strength at this scope.')
    expect(text).toContain(
      'You average 5.25 vs 7.5 for other Infernus players (1,400 games) over 37 games [CI 4.1–6.4].')
    expect(text).toContain('You win 25% vs a global 51% (400 games) over 12 games [CI 9%–53%].')
    expect(text).toContain('not causes')
  })

  it('renders every entry it is sent, without a cap of its own (scenario 55)', async () => {
    const many = Array.from({ length: 5 }, (_, i) => plain({ ...haze, subject: `Hero ${i}` }))
    const { container } = openSummary(<Improvement />, {
      ...full, work_on: { entries: many, confirmed: 5, leaning: 0 },
    })
    await screen.findByText('Start here')
    expect(leads(container)[0]).toHaveLength(5)
  })

  it('opens Improvement, above the win conditions and the complete lists', async () => {
    const { container } = openSummary(<Improvement />, full, {
      confirmed_weaknesses: [haze, reverb, { ...haze, subject: 'Lash' }, { ...haze, subject: 'Ivy' }],
      win_conditions: [wonLane],
    })
    await screen.findByText('Start here')
    expect([...container.querySelectorAll('h2')].map((h) => h.textContent)).toEqual([
      'Start here', 'What wins your games', 'Hero improvement', 'Item improvement', 'Habits by hero',
    ])
    const lists = container.querySelector<HTMLElement>('.improve')!
    for (const subject of ['Against Haze', 'Against Lash', 'Against Ivy', 'With Mystic Reverb'])
      expect(within(lists).getByText(subject)).toBeInTheDocument()
  })

  it('shows only strengths, and says no weakness stands out (scenario 52)', async () => {
    const { container } = openSummary(<Overview />, { ...full, work_on: nothing })
    await screen.findByText('Focus areas')
    expect(leads(container)).toEqual([[], ['Deaths on Infernus']])
    expect(summaryText(container)).toContain('No confirmed or possible weakness at this scope.')
  })

  it('marks what is unproven when nothing is confirmed (scenario 53)', async () => {
    const { container } = openSummary(<Improvement />, {
      work_on: { entries: [habit(laneDenies)], confirmed: 0, leaning: 4 },
      strengths: { entries: [], confirmed: 0, leaning: 0 },
    })
    await screen.findByText('Start here')
    const text = summaryText(container)
    expect(text).toContain(
      'No weakness is confirmed yet. 4 are possible, and more games could confirm or erase them.')
    expect(text).toContain('[CI 1–2]. Unconfirmed.')
  })

  it('explains an empty summary on Improvement and hides it on Overview (scenario 53)', async () => {
    const empty = { work_on: nothing, strengths: nothing }
    const extra = { habits: [], win_conditions: [wonLane] }
    const improvement = openSummary(<Improvement />, empty, extra)
    expect(await screen.findByText(/That doesn’t prove yours match/)).toBeInTheDocument()
    expect(screen.getByText(/swing \(between \+5% and \+90%\)/)).toBeInTheDocument()
    improvement.unmount()
    vi.unstubAllGlobals()
    openSummary(<Overview />, empty, extra)
    expect(await screen.findByText('Your heroes')).toBeInTheDocument()
    expect(screen.queryByText('Focus areas')).not.toBeInTheDocument()
  })

  it.each([
    ['/', 'in your games, all heroes together: '],
    ['/?hero_id=1', 'in your games on Infernus: '],
  ])('cites a win condition as an association at %s (scenario 54)', async (route, games) => {
    const { container } = openSummary(<Overview />, {
      work_on: { entries: [habit(laneDenies, wonLane)], confirmed: 1, leaning: 0 },
      strengths: { entries: [habit(deaths)], confirmed: 1, leaning: 0 },
    }, {}, route)
    await screen.findByText('Focus areas')
    const text = summaryText(container)
    expect(text).toContain(
      `An association ${games}you won 65% [CI 43%–82%, 20 games] with “Won the lane” and` +
        ' 40% [CI 25%–58%, 30 games] without.')
    expect(text!.match(/An association/g)).toHaveLength(1)
  })

  it('badges provisional habits on Improvement only', async () => {
    const early: DigestSummary = {
      ...full,
      work_on: { ...full.work_on, entries: [{ ...denies, provisional: true, association: null }] },
    }
    const improvement = openSummary(<Improvement />, early)
    const section = (await screen.findByText('Start here')).closest('section')!
    expect(within(section).getByText(/early results/)).toBeInTheDocument()
    improvement.unmount()
    vi.unstubAllGlobals()
    openSummary(<Overview />, early)
    const strip = (await screen.findByText('Focus areas')).closest('section')!
    expect(within(strip).queryByText(/early results/)).not.toBeInTheDocument()
  })

  // Under "What wins your games" it would read as advice.
  it('lists a condition that goes with losing apart from the ones that win', async () => {
    const late = { ...wonLane, key: 'late', label: 'Bought late', gap: -0.3, gap_low: -0.5, gap_high: -0.1 }
    openSummary(<Improvement />, full, { win_conditions: [wonLane, late] })
    const losing = await screen.findByText('Goes with losing')
    expect(losing.compareDocumentPosition(screen.getByText('Bought late'))).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING)
    expect(losing.compareDocumentPosition(screen.getByText('Won the lane'))).toBe(
      Node.DOCUMENT_POSITION_PRECEDING)
  })

  it('says how many comparisons the lists were picked from', async () => {
    openSummary(<Improvement />, full, { comparisons: { total: 1200, watch_by_chance: 360 } })
    expect(await screen.findByText(/Picked from 1,200 comparisons.*about 360 would still be/)).toBeInTheDocument()
  })
})
