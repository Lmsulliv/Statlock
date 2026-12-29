import { usePopularItems } from '../../api/queries'
import type { PopularItem, PopularItems as PopularItemsData } from '../../api/types'
import { BaselineCell } from '../../components/cells'
import { IntervalBar } from '../../components/IntervalBar'
import { ItemLink } from '../../components/ItemLink'
import { QueryBoundary } from '../../components/QueryBoundary'
import { NO_GROUP } from '../../scope/comparison'
import type { Scope } from '../../scope/useScope'
import { CoverageBlock } from '../CoverageBlock'

// Items that are popular on this hero and that the player buys clearly less often. The
// server decides what is popular and what is clearly less (crates/stats/src/items.rs). The text
// describes a difference and never says to buy anything.
export function PopularItems({ scope, heroName }: { scope: Scope; heroName: string }) {
  const popular = usePopularItems(scope)
  return (
    <QueryBoundary query={popular}>
      {(data) => {
        const message = emptyMessage(data, heroName)
        const compared = data.reason === null || data.reason === 'none_below'
        return (
          <>
            {data.coverage && <CoverageBlock coverage={data.coverage} />}
            {compared && spansEras(data) && (
              <p className="muted">
                The baseline covers several patch eras. Part of a gap can come from playing in
                different eras from the baseline’s players, because items change between patches.
              </p>
            )}
            {message ? <p className="muted">{message}</p> : <PopularTable items={data.items} />}
          </>
        )
      }}
    </QueryBoundary>
  )
}

const spansEras = ({ coverage }: PopularItemsData) =>
  coverage !== null && (coverage.all_time || coverage.eras.length > 1)

const wholePct = (share: number) => `${Math.round(share * 100)}%`

function emptyMessage(data: PopularItemsData, heroName: string): string | null {
  const popular = `bought in ${wholePct(data.popular_share)} or more of the baseline games on ${heroName}`
  switch (data.reason) {
    case null:
      return null
    case 'street_brawl':
      return 'Item baselines cover Normal matches only.'
    case 'no_comparison':
      return data.comparison_reason && NO_GROUP[data.comparison_reason]
    case 'no_eras':
      return 'The selected eras and dates don’t overlap, so there are no games to compare with.'
    case 'no_baseline':
      return `There is no buy-rate data for ${heroName} at these eras and ranks, so there is nothing to compare with.`
    case 'thin_baseline':
      return `There are only ${data.population_games} baseline games on ${heroName} at this scope, too few to say which items are popular.`
    case 'too_few_games': {
      const have = data.games === 0 ? 'no' : data.games
      return `You have ${have} analyzed ${data.games === 1 ? 'game' : 'games'} on ${heroName} at this scope. This comparison needs ${data.games_minimum}, so ${data.games_needed} more.`
    }
    case 'nothing_popular':
      return `No item is ${popular}, so none counts as popular.`
    case 'none_below':
      return data.popular_count === 1
        ? `You don’t buy the one popular item on ${heroName} clearly less often. Popular means ${popular}.`
        : `None of the ${data.popular_count} popular items on ${heroName} is one you buy clearly less often. Popular means ${popular}.`
  }
}

function PopularTable({ items }: { items: PopularItem[] }) {
  return (
    <div className="table-scroll">
      <table className="data-table">
        <thead>
          <tr>
            <th className="col-hero">Item</th>
            <th>You bought it in</th>
            <th className="col-interval">How often you buy it & 95% CI</th>
            <th title="How often the baseline’s players buy it on this hero.">Baseline</th>
          </tr>
        </thead>
        <tbody>
          {items.map((item) => (
            <tr key={item.item_id}>
              <td className="col-hero">
                <ItemLink itemId={item.item_id} name={item.name} url={item.image_url} />
              </td>
              <td>
                {item.buyers} of {item.games} games
              </td>
              <td className="col-interval">
                {/* Always the neutral tone: buying less often is not a weakness. */}
                <IntervalBar
                  winrate={item.buy_rate}
                  ciLow={item.ci_low}
                  ciHigh={item.ci_high}
                  globalRate={item.population_buy_rate}
                  games={item.games}
                  baselineGames={item.population_games}
                  verdict="not_enough_data"
                />
              </td>
              <td>
                <BaselineCell rate={item.population_buy_rate} matches={item.population_games} />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}
