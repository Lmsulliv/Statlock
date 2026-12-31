import { render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { MemoryRouter } from 'react-router-dom'
import { describe, expect, it } from 'vitest'
import type { ItemRow, MatchupRow, MetricField, StatFields } from '../api/types'
import { ItemTable } from '../screens/heroes/ItemTable'
import { MatchupTable } from '../screens/heroes/MatchupTable'
import { MetricScopeBlock } from './MetricScopeBlock'

// Slice 2.4 (presentation-spec scenarios 65 and 66), through the three tables that
// carry the marker.

const stats: StatFields = {
  winrate: 0.6,
  ci_low: 0.4,
  ci_high: 0.77,
  global_matches: 900,
  global_rate: 0.5,
  adjusted_rate: 0.57,
  delta: 0.07,
  raw_delta: 0.1,
  verdict: 'not_enough_data',
  verdict_reason: null,
}
const matchup = (extra: Partial<MatchupRow> = {}): MatchupRow => ({
  ...stats,
  enemy_hero_id: 17,
  enemy_hero_name: 'Lash',
  enemy_hero_image_url: null,
  games: 20,
  wins: 12,
  kills_by_them_on_you: 0,
  kills_by_you_on_them: 0,
  ...extra,
})
const item = (extra: Partial<ItemRow> = {}): ItemRow => ({
  ...stats,
  item_id: 1,
  item_name: 'Reverb',
  item_image_url: null,
  games: 20,
  wins: 12,
  avg_purchase_s: null,
  global_avg_purchase_s: null,
  purchase_timing_delta_s: null,
  ...extra,
})
const metric = (extra: Partial<MetricField> = {}): MetricField => ({
  key: 'kills',
  label: 'Kills',
  higher_is_better: true,
  games: 20,
  mean: 8,
  ci_low: 6,
  ci_high: 10,
  baseline_mean: 7,
  baseline_games: 500,
  delta: 1,
  verdict: 'not_enough_data',
  ...extra,
})
const deaths = { key: 'deaths', label: 'Deaths', higher_is_better: false }

const performance = (m: MetricField) => (
  <MetricScopeBlock
    row={{
      scope: 'hero',
      hero_id: 5,
      hero_name: 'Haze',
      hero_image_url: null,
      games: m.games,
      metrics: [m],
    }}
  />
)
const bodyRow = () => screen.getAllByRole('row')[1]

describe('direction marker', () => {
  it.each([
    ['Matchup', <MatchupTable rows={[matchup()]} />, <MatchupTable rows={[matchup({ delta: -0.07 })]} />],
    ['Item', <ItemTable rows={[item()]} />, <ItemTable rows={[item({ delta: -0.07 })]} />],
    ['Performance', performance(metric()), performance(metric({ delta: -1 }))],
  ])('points up above the baseline and down below it (%s)', (_, above, below) => {
    const { rerender } = render(above, { wrapper: MemoryRouter }) // item names are links
    expect(within(bodyRow()).getByText('↑')).toBeInTheDocument()
    expect(within(bodyRow()).getByText('above the baseline')).toBeInTheDocument()

    rerender(below)
    expect(within(bodyRow()).getByText('↓')).toBeInTheDocument()
    expect(within(bodyRow()).getByText('below the baseline')).toBeInTheDocument()
  })

  it('shows position, not good or bad, and says when lower is better', () => {
    const { rerender } = render(performance(metric({ verdict: 'clear_strength' })))
    expect(within(bodyRow()).getByText('↑')).toBeInTheDocument()
    expect(within(bodyRow()).queryByText('lower is better')).toBeNull()

    rerender(performance(metric({ ...deaths, verdict: 'clear_weakness' })))
    expect(within(bodyRow()).getByText('↑')).toBeInTheDocument()
    expect(within(bodyRow()).getByText('lower is better')).toBeInTheDocument()
  })

  it('never takes a verdict color', () => {
    render(performance(metric({ ...deaths, verdict: 'clear_weakness' })))
    expect(screen.getByText('↑').closest('[class*="tone-"]')).toBeNull()
  })

  it('is absent on a thin sample and without a baseline', () => {
    const { rerender } = render(<MatchupTable rows={[matchup({ games: 3, wins: 3, delta: 0.1 })]} />)
    expect(screen.queryByText(/^[↑↓=]$/)).toBeNull()

    rerender(<MatchupTable rows={[matchup({ global_matches: 0, global_rate: null, delta: null })]} />)
    expect(screen.queryByText(/^[↑↓=]$/)).toBeNull()
  })

  it('shows an exact tie as equal', () => {
    render(performance(metric({ delta: 0 })))
    expect(screen.getByText('=')).toBeInTheDocument()
    expect(screen.getByText('level with the baseline')).toBeInTheDocument()
  })
})

// Scenario 63, on the two tables the API sends no games_needed for.
describe('not enough games on matchup and item rows', () => {
  it.each([
    ['Matchup', <MatchupTable rows={[matchup({ games: 2, wins: 1 })]} />, 'against Lash'],
    ['Item', <ItemTable rows={[item({ games: 2, wins: 1 })]} />, 'with Reverb'],
  ])('says how many there are, how many are needed, and which games count (%s)', async (_, table, which) => {
    render(table, { wrapper: MemoryRouter })
    await userEvent.setup().hover(screen.getByText('Not enough games yet: 2 of 5'))
    expect(screen.getByRole('tooltip')).toHaveTextContent(
      `Too few games ${which} to say anything honest yet. At 5 games, a verdict becomes possible, but not certain.`,
    )
  })

  it('sets no target when there is no baseline', () => {
    render(<MatchupTable rows={[matchup({ games: 2, global_matches: 0, global_rate: null, delta: null })]} />)
    expect(screen.getByText('No comparison')).toBeInTheDocument()
    expect(screen.queryByText(/Not enough games/)).toBeNull()
  })
})

describe('what a row is compared with', () => {
  it('explains the rate expected with an item', async () => {
    render(<MemoryRouter><ItemTable rows={[item({
      hero_games: 80, hero_winrate: 0.6, field_winrate: 0.55, field_winrate_without: 0.5, global_rate: 0.62,
    })]} /></MemoryRouter>)
    await userEvent.hover(within(bodyRow()).getByText('60%'))
    expect(await screen.findByRole('tooltip')).toHaveTextContent(
      'You win 60% of your 80 games on this hero. Other players win 55.0% with this item and ' +
        '50.0% without it, so 62.0% is expected of you with it.')
  })

  it('names the games a matchup leaves out', () => {
    render(<MatchupTable rows={[matchup({ left_out_games: 3 })]} />)
    expect(screen.getByText(/are left out: Lash 3\./)).toBeInTheDocument()
  })

  it('says nothing when every game counts', () => {
    render(<MatchupTable rows={[matchup({ left_out_games: 0 })]} />)
    expect(screen.queryByText(/left out/)).not.toBeInTheDocument()
  })
})
