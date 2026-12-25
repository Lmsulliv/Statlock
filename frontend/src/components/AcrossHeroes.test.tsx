import { screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { AcrossHeroes as Block, EarlyDeaths, MetricField } from '../api/types'
import { Improvement } from '../screens/Improvement'
import { Overview } from '../screens/Overview'
import { heroRecords, sync } from '../test/fixtures'
import { mockFetch, renderWithProviders } from '../test/renderWithProviders'

// The rendered half of acceptance scenarios 56, 58, 60 and 62
// (docs/presentation-spec.md). Whether the block exists is the server's decision.

const deaths: MetricField = {
  key: 'deaths', label: 'Deaths', higher_is_better: false, games: 6,
  mean: 7.5, ci_low: 4.2, ci_high: 10.8, baseline_mean: 6.8, baseline_games: 540, delta: 0.7,
  verdict: 'not_enough_data', verdict_reason: null, games_needed: 0,
}
const netWorth: MetricField = {
  ...deaths, key: 'net_worth_per_min', label: 'Net worth / min', higher_is_better: true,
  mean: 1010, ci_low: 850, ci_high: 1170, baseline_mean: 1080,
}
const early: EarlyDeaths = {
  games: 6, games_with: 4, rate: 0.6667, ci_low: 0.3, ci_high: 0.9032,
  baseline_rate: 0.69, baseline_games: 530,
  verdict: 'not_enough_data', verdict_reason: null, games_needed: 0,
}
const block: Block = {
  games: 6, heroes: 4, provisional: false, metrics: [deaths, netWorth], early_deaths: early,
}

const nothing = { entries: [], confirmed: 0, leaning: 0 }
const digest = (across: Block | null, extra = {}) => ({
  confirmed_weaknesses: [], confirmed_strengths: [], watch_list: [], win_conditions: [],
  habits: [], summary: { work_on: nothing, strengths: nothing }, across_heroes: across, ...extra,
})

// One leaning weakness, enough for both screens to have hero-level content.
const reverb = {
  kind: 'item', subject: 'Reverb', item_id: 1, item_name: 'Reverb', hero_id: 5,
  hero_name: 'Haze', games: 9, wins: 2, winrate: 0.22, ci_low: 0.06, ci_high: 0.55,
  global_matches: 900, global_rate: 0.5, adjusted_rate: 0.4, delta: -0.1, raw_delta: -0.28,
  verdict: 'leaning_weakness', verdict_reason: null,
}
const heroContent = {
  watch_list: [reverb],
  summary: {
    work_on: { entries: [{ ...reverb, association: null }], confirmed: 0, leaning: 1 },
    strengths: nothing,
  },
}

function open(screenElement: JSX.Element, across: Block | null, extra = {}, route = '/') {
  mockFetch({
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
    '/api/improvement': digest(across, extra),
  })
  return renderWithProviders(screenElement, { route })
}

const TITLE = 'Across all your heroes'
const blockText = async () =>
  (await screen.findByText(TITLE)).closest('section')!.textContent!
const headings = (container: HTMLElement) =>
  [...container.querySelectorAll('h2, .empty-title')].map((h) => h.textContent)

describe('Across all your heroes', () => {
  afterEach(() => vi.unstubAllGlobals())

  it.each([
    ['Overview', <Overview />],
    ['Improvement', <Improvement />],
  ])('shows each number with its sample, interval and baseline on %s', async (_, element) => {
    open(element, block)
    const text = await blockText()
    expect(text).toContain('6 games on 4 heroes')
    expect(text).toContain('Deaths')
    expect(text).toContain('CI 4.2–10.8')
    expect(text).toContain('Net worth / min')
    expect(text).toContain('CI 850–1,170')
    expect(text).toContain('Games with a death in the first 10 minutes')
    expect(text).toContain('4 of 6 analyzed games')
    expect(text).toContain('67%')
    expect(text).toContain('CI 30%–90%')
    expect(text).toContain('baseline 69%')
    expect(text).toContain('530 games by other players')
  })

  it('leads both screens, above their hero-level content', async () => {
    const overview = open(<Overview />, block, heroContent)
    await screen.findByText('Focus areas')
    expect(headings(overview.container).slice(0, 2)).toEqual([TITLE, 'Focus areas'])
    overview.unmount()

    const improvement = open(<Improvement />, block, heroContent)
    await screen.findByText('Start here')
    expect(headings(improvement.container).slice(0, 2)).toEqual([TITLE, 'Start here'])
  })

  it('stands above the empty state when there is no hero-level content', async () => {
    const { container } = open(<Improvement />, block)
    expect(await screen.findByText('Nothing to report hero by hero yet.')).toBeInTheDocument()
    expect(container.textContent!.indexOf(TITLE)).toBeLessThan(
      container.textContent!.indexOf('Nothing to report hero by hero yet.'))
  })

  it('says early deaths need analyzed matches, and never shows 0% (scenario 58)', async () => {
    open(<Improvement />, { ...block, provisional: true, early_deaths: null })
    const text = await blockText()
    expect(text).toContain('Not known yet')
    expect(text).toContain('analyzed matches')
    expect(text).not.toContain('0%')
    expect(text).toContain('CI 4.2–10.8')
  })

  it('shows the smaller sample when only some games are analyzed (scenario 58)', async () => {
    open(<Improvement />, {
      ...block, provisional: true, early_deaths: { ...early, games: 2, games_with: 1, rate: 0.5, games_needed: 3 },
    })
    const text = await blockText()
    expect(text).toContain('6 games on 4 heroes')
    expect(text).toContain('1 of 2 analyzed games')
    await userEvent.setup().hover(screen.getByText('Not enough games yet: 2 of 5'))
    expect(screen.getByRole('tooltip')).toHaveTextContent('across all your heroes')
  })

  it.each([
    ['Overview', <Overview />, 'Focus areas'],
    ['Improvement', <Improvement />, 'Start here'],
  ])('is absent from %s when the server sends none (scenario 60)', async (_, element, first) => {
    const { container } = open(element, null, heroContent)
    await screen.findByText(first)
    expect(screen.queryByText(TITLE)).toBeNull()
    expect(headings(container)[0]).toBe(first)
  })

  it('says it covers all heroes when one is selected, and links to them (scenario 62)', async () => {
    open(<Improvement />, block, {}, '/improvement?hero_id=5&badge_min=50')
    expect(await blockText()).toContain('whatever My hero is set to')
    const link = screen.getByRole('link', { name: /All metrics/ })
    expect(link).toHaveAttribute('href', '/performance?badge_min=50')
  })

  it('shows personal numbers with no baseline when there is none (scenario 62)', async () => {
    const none = {
      baseline_games: 0, verdict_reason: 'no_comparison' as const, games_needed: null,
    }
    open(<Improvement />, {
      ...block,
      metrics: [{ ...deaths, ...none, baseline_mean: null, delta: null }],
      early_deaths: { ...early, ...none, baseline_rate: null },
    })
    const text = await blockText()
    expect(text).toContain('67%')
    expect(text).not.toContain('by other players')
    expect(screen.getAllByText('No comparison')).toHaveLength(2)
  })
})
