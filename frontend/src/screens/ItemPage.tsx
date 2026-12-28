import { useMemo, useState } from 'react'
import { Link, useLocation, useParams } from 'react-router-dom'
import { ApiError } from '../api/client'
import { useEffectiveAccountId, useItemPage, useItemUse } from '../api/queries'
import type {
  BoughtAgainst,
  BoughtAgainstSide,
  ItemBuyer,
  ItemNote,
  ItemPopulation,
  ItemReference,
  ItemSection,
  ItemUse,
} from '../api/types'
import { EmptyState } from '../components/EmptyState'
import { HeroIcon } from '../components/HeroIcon'
import { IntervalBar } from '../components/IntervalBar'
import { ItemLink } from '../components/ItemLink'
import { QueryBoundary } from '../components/QueryBoundary'
import { SampleSize } from '../components/SampleSize'
import { VerdictBadge } from '../components/VerdictBadge'
import { fmtClock, fmtDay, fmtTiming } from '../format'
import { useHref } from '../player/PlayerContext'
import { NO_GROUP } from '../scope/comparison'
import { GAME_MODE_NORMAL, useScope } from '../scope/useScope'
import {
  coverageHeadline,
  coveredRanks,
  eraName,
  hasGap,
  missingPhrases,
  rankSpans,
} from './itemCoverage'

// One item: what it does, who buys it and when, who it is bought against, the author's
// notes, and your own use of it. All but the last are not about any account, so they come
// from a public endpoint and render for everyone; `publicOnly` leaves out the last where
// the profile can't be shown.
export function ItemPage({ publicOnly = false }: { publicOnly?: boolean }) {
  const itemId = Number(useParams().itemId)
  const { scope } = useScope()
  const { search } = useLocation()
  const href = useHref()
  const accountId = useEffectiveAccountId(scope)
  const page = useItemPage(scope, itemId)
  const showUse = !publicOnly && accountId !== null && scope.gameMode === GAME_MODE_NORMAL

  const unknown =
    !Number.isInteger(itemId) || (page.error instanceof ApiError && page.error.status === 404)
  return (
    <section>
      <Link to={{ pathname: href('/items'), search }} className="back-link">
        ← All items
      </Link>
      {unknown ? (
        <EmptyState title="Item not found">
          <p>No item with this id is known here.</p>
        </EmptyState>
      ) : (
        <QueryBoundary query={page}>
          {({ item, population, bought_against, notes }) => (
            <div className="item-page">
              <h1 className="screen-title enemy-cell">
                <HeroIcon name={item.name} url={item.image_url} />
                {item.name}
              </h1>
              <WhatItDoes item={item} />
              <WhoBuysIt item={item} population={population} />
              {bought_against.reason !== 'street_brawl' && (
                <BoughtMoreAgainst item={item} data={bought_against} population={population} />
              )}
              {notes.length > 0 && <Notes notes={notes} />}
              {showUse && <YourUse itemId={itemId} name={item.name} accountId={accountId} />}
            </div>
          )}
        </QueryBoundary>
      )}
    </section>
  )
}

// ── What it does ─────────────────────────────────────────────────────────────

const SECTION_TITLE = { innate: 'Always on', passive: 'Passive', active: 'Active' }

function WhatItDoes({ item }: { item: ItemReference }) {
  const facts = [
    item.tier !== null && `Tier ${item.tier}`,
    item.slot_type && item.slot_type.charAt(0).toUpperCase() + item.slot_type.slice(1),
    item.cost !== null && `${item.cost.toLocaleString()} souls`,
    item.is_active && 'Active item',
  ].filter(Boolean)
  return (
    <section className="card">
      <h2 className="card-title">What it does</h2>
      {facts.length > 0 && <p className="muted item-facts">{facts.join(' · ')}</p>}
      {item.is_disabled && (
        <p className="item-legacy">No longer in the shop. Kept here for older matches.</p>
      )}
      {item.details.map((section, i) => (
        <DetailSection key={i} section={section} />
      ))}
      {item.components.length > 0 && (
        <div className="item-components">
          <span className="muted">Built from</span>
          {item.components.map((c) => (
            <ItemLink key={c.item_id} itemId={c.item_id} name={c.name} url={c.image_url} />
          ))}
        </div>
      )}
    </section>
  )
}

// Text and stats arrive as plain text (tracker/markup.py strips the game's markup), so
// they render as text. Line breaks survive through CSS, never as HTML.
function DetailSection({ section }: { section: ItemSection }) {
  return (
    <div className="item-section">
      {section.type && <h3 className="item-section-title">{SECTION_TITLE[section.type]}</h3>}
      {section.text.map((text, i) => (
        <p key={i} className="item-text">
          {text}
        </p>
      ))}
      {section.stats.length > 0 && (
        <dl className="item-stats">
          {section.stats.map((stat, i) => (
            <div key={i}>
              <dt>{stat.label}</dt>
              <dd>{stat.value}</dd>
            </div>
          ))}
        </dl>
      )}
    </div>
  )
}

// ── Who buys it, and when ────────────────────────────────────────────────────

const NOT_APPLIED: Record<ItemPopulation['not_applied'][number], string> = {
  'since-return':
    '“Since I came back” needs an account’s match history, so it is not applied here: these numbers cover all dates.',
  'bracket-above':
    '“One bracket above my rank” needs an account’s rank, so it is not applied here: these numbers use the selected rank range.',
}

function emptyMessage(item: ItemReference, population: ItemPopulation): string | null {
  switch (population.reason) {
    case null:
      return null
    case 'street_brawl':
      return 'Who buys an item, who it is bought against, and your own use of it cover Normal matches only. Switch Mode back to Normal in the scope bar to see them.'
    case 'no_comparison':
      return population.comparison_reason && NO_GROUP[population.comparison_reason]
    case 'no_eras':
      return 'The selected eras and dates don’t overlap, so there are no games to describe.'
    case 'no_baseline':
      return 'No item data is available for these eras and ranks yet.'
    case 'no_purchases':
      return item.is_disabled
        ? 'No purchases are reported for this item at this scope.'
        : 'Too few purchases to show. deadlock-api reports a hero only once the item was bought in at least 20 of its games in a rank bracket, and no hero gets there at this scope.'
  }
}

function WhoBuysIt({ item, population }: { item: ItemReference; population: ItemPopulation }) {
  const message = emptyMessage(item, population)
  const ranked = population.heroes.filter((h) => h.rank_status === 'ranked')
  return (
    <section className="card">
      <h2 className="card-title">Who buys it, and when</h2>
      {population.not_applied.map((setting) => (
        <p key={setting} className="muted">
          {NOT_APPLIED[setting]}
        </p>
      ))}
      <Coverage population={population} />
      {message && <p className="muted">{message}</p>}
      {ranked.length > 0 && <BuyersTable rows={ranked} />}
      <Unranked population={population} />
    </section>
  )
}

// Amber when a gap may still fill in, like the scope bar's coverage line: it marks
// missing data, never a verdict. A long era list starts folded; the headline doesn't.
function Coverage({ population }: { population: ItemPopulation }) {
  const { coverage } = population
  if (!coverage) return null
  const missing = coverage.eras.filter((e) => e.missing.length > 0).length
  return (
    <div className={hasGap(coverage) ? 'item-coverage coverage-warn' : 'item-coverage'}>
      <p className="item-coverage-headline">
        {hasGap(coverage) && <span className="coverage-dot" aria-hidden="true" />}
        {coverageHeadline(coverage)}
      </p>
      {coverage.eras.length > 0 && (
        <details open={coverage.eras.length <= 3}>
          <summary>
            Eras and ranks covered
            {missing > 0 && coverage.eras.length > 1 &&
              ` (${missing} of ${coverage.eras.length} eras have missing ranks)`}
          </summary>
          <ul>
            {coverage.eras.map((era) => (
              <li key={era.era_id ?? 'all'}>
                {eraName(era)}: {coveredRanks(era)}.
                {era.missing.length > 0 && (
                  <span className="muted"> Missing: {missingPhrases(era).join('; ')}.</span>
                )}
              </li>
            ))}
          </ul>
        </details>
      )}
    </div>
  )
}

const pct = (x: number | null) => (x === null ? '—' : `${(x * 100).toFixed(1)}%`)

type BuyerKey = 'hero_name' | 'buy_rate' | 'games' | 'avg_purchase_s'

const BUYER_COLUMNS: { key: BuyerKey; label: string; title?: string }[] = [
  { key: 'hero_name', label: 'Hero' },
  { key: 'buy_rate', label: 'Buy rate', title: 'Share of the hero’s games in which the item was bought.' },
  { key: 'games', label: 'Games', title: 'Games with the item, out of all the hero’s games covered here.' },
  {
    key: 'avg_purchase_s',
    label: 'Average purchase time',
    title: 'The average in-game time of the purchase, over the games in which it was bought.',
  },
]

function BuyersTable({ rows }: { rows: ItemBuyer[] }) {
  // null keeps the server's ranking.
  const [sort, setSort] = useState<{ key: BuyerKey; dir: 1 | -1 } | null>(null)
  const sorted = useMemo(() => {
    if (sort === null) return rows
    return [...rows].sort((a, b) => {
      const [x, y] = [a[sort.key], b[sort.key]]
      if (x === null || y === null) return Number(x === null) - Number(y === null)
      return sort.dir * (typeof x === 'string' ? x.localeCompare(String(y)) : x - Number(y))
    })
  }, [rows, sort])
  // Names and times read best ascending, so they start that way.
  const onHeader = (key: BuyerKey) =>
    setSort((s) => {
      if (s?.key === key) return { key, dir: s.dir === 1 ? -1 : 1 }
      return { key, dir: key === 'hero_name' || key === 'avg_purchase_s' ? 1 : -1 }
    })

  return (
    <div className="table-scroll">
      <table className="data-table">
        <thead>
          <tr>
            {BUYER_COLUMNS.map((c) => {
              const active = sort?.key === c.key
              return (
                <th
                  key={c.key}
                  title={c.title}
                  aria-sort={active ? (sort.dir === 1 ? 'ascending' : 'descending') : 'none'}
                  className={`th-sortable${c.key === 'hero_name' ? ' col-hero' : ''}${active ? ' active' : ''}`}
                  onClick={() => onHeader(c.key)}
                >
                  {c.label}
                  <span className="sort-caret">{active ? (sort.dir === 1 ? '▲' : '▼') : ''}</span>
                </th>
              )
            })}
          </tr>
        </thead>
        <tbody>
          {sorted.map((h) => (
            <tr key={h.hero_id}>
              <td className="col-hero">
                <span className="enemy-cell">
                  <HeroIcon name={h.hero_name} url={h.hero_image_url} />
                  {h.hero_name}
                </span>
              </td>
              <td>{pct(h.buy_rate)}</td>
              <td className="muted">
                {h.buyers?.toLocaleString()} of {h.games.toLocaleString()}
              </td>
              <td>{fmtClock(h.avg_purchase_s)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}

function Unranked({ population }: { population: ItemPopulation }) {
  const named = (status: ItemBuyer['rank_status']) =>
    population.heroes.filter((h) => h.rank_status === status)
  const thin = named('too_few_games')
  const rare = named('few_purchases')
  return (
    <>
      {thin.length > 0 && (
        <p className="muted">
          Not ranked, under {population.floor} games at this scope:{' '}
          {thin.map((h) => `${h.hero_name} (${h.games})`).join(', ')}.
        </p>
      )}
      {rare.length > 0 && (
        <p className="muted">
          Not ranked, bought too rarely to be reported (under 20 games in every rank bracket):{' '}
          {rare.map((h) => h.hero_name).join(', ')}.
        </p>
      )}
    </>
  )
}

// ── Bought more often against ────────────────────────────────────────────────

// What players do, never whether it works: the wording stays with "bought", and nothing
// here takes a verdict color.
const CORRECTED_TIP =
  'Widened to allow for every item and enemy hero pair tested at this scope, so that a listed hero is unlikely to be there by chance.'

const points = (x: number) => `${x < 0 ? '−' : '+'}${Math.abs(x * 100).toFixed(1)}`

const boughtBy = ({ buyers, players, matches }: BoughtAgainstSide) =>
  `${buyers.toLocaleString()} of ${players.toLocaleString()} players, ${matches.toLocaleString()} matches`

function againstMessage(data: BoughtAgainst, item: ItemReference, population: ItemPopulation) {
  switch (data.reason) {
    case null:
      return null
    case 'too_few_matches':
      return `Too few matches at this scope. An enemy hero needs at least ${data.floor} matches with a player facing it and ${data.floor} with one who isn’t.`
    case 'too_few_purchases':
      return `Too few purchases to compare: bought ${data.purchases?.toLocaleString()} times in these matches, and at least ${data.floor} are needed.`
    case 'none_found':
      return `Nothing stands out. Compared across ${data.heroes_tested} enemy heroes, no difference was large enough to rule out chance. With this many matches only large differences show, so smaller ones may exist.`
    default:
      return emptyMessage(item, population)
  }
}

function BoughtMoreAgainst({
  item,
  data,
  population,
}: {
  item: ItemReference
  data: BoughtAgainst
  population: ItemPopulation
}) {
  const message = againstMessage(data, item, population)
  return (
    <section className="card">
      <h2 className="card-title">Bought more often against</h2>
      {data.matches !== null && (
        <p className="muted">
          From the {data.matches.toLocaleString()} Normal matches analyzed on this site, not all of Deadlock:{' '}
          {data.all_time ? 'all eras' : data.eras.map(eraName).join(', ')},{' '}
          {data.brackets === null ? 'all ranks' : rankSpans(data.brackets)}.
        </p>
      )}
      {data.unranked_matches_left_out !== null && data.unranked_matches_left_out > 0 && (
        <p className="muted">
          Recent matches carry no rank, and some old ones don’t either. This rank range leaves out{' '}
          {data.unranked_matches_left_out.toLocaleString()} matches for that reason.
        </p>
      )}
      {message && <p>{message}</p>}
      {data.heroes.length > 0 && (
        <>
          <p className="muted">
            How much more often {item.name} is bought by players facing each hero than by players who aren’t, comparing
            only players on the same hero in the same patch era. This is what players buy, not proof that the item works
            against that hero.
          </p>
          <div className="table-scroll">
            <table className="data-table">
              <thead>
                <tr>
                  <th className="col-hero">Enemy hero</th>
                  <th>Bought more often by</th>
                  <th title={CORRECTED_TIP}>95% interval, corrected</th>
                  <th>Bought when facing it</th>
                  <th>Bought when not facing it</th>
                </tr>
              </thead>
              <tbody>
                {data.heroes.map((h) => (
                  <tr key={h.hero_id}>
                    <td className="col-hero">
                      <span className="enemy-cell">
                        <HeroIcon name={h.hero_name} url={h.hero_image_url} />
                        {h.hero_name}
                      </span>
                    </td>
                    <td>{points(h.difference)} points</td>
                    <td>
                      {points(h.ci_low)} to {points(h.ci_high)} points
                    </td>
                    <td className="muted">{boughtBy(h.facing)}</td>
                    <td className="muted">{boughtBy(h.not_facing)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </>
      )}
    </section>
  )
}

// ── Notes ────────────────────────────────────────────────────────────────────

function Notes({ notes }: { notes: ItemNote[] }) {
  return (
    <section className="card item-notes">
      <h2 className="card-title">Notes</h2>
      <p className="muted">The site author’s opinion, not statistics.</p>
      {notes.map((note, i) => {
        const era = note.era.label ?? `the patch of ${fmtDay(note.era.started_at)}`
        return (
          <article key={i} className="item-note">
            {note.enemy_hero && <h3 className="item-section-title">Against {note.enemy_hero.hero_name}</h3>}
            <p className="item-text">{note.text}</p>
            <p className="muted item-note-meta">
              {note.is_stale && <span className="item-note-stale">Older patch: written for {era}</span>}
              <span>
                Written {fmtDay(note.written_on)}
                {!note.is_stale && ` for ${era}`}
              </span>
            </p>
          </article>
        )
      })}
    </section>
  )
}

// ── Your use ─────────────────────────────────────────────────────────────────

function YourUse({ itemId, name, accountId }: { itemId: number; name: string; accountId: number }) {
  const { scope } = useScope()
  const use = useItemUse(scope, itemId, accountId)
  return (
    <section className="card">
      <h2 className="card-title">Your use</h2>
      <QueryBoundary query={use}>{(data) => <UseBody use={data} name={name} />}</QueryBoundary>
    </section>
  )
}

function UseBody({ use, name }: { use: ItemUse; name: string }) {
  if (use.games === 0) return <p className="muted">No analyzed games at this scope yet.</p>
  const total = `${use.games.toLocaleString()} analyzed ${use.games === 1 ? 'game' : 'games'}`
  const interval = `95% interval: ${pct(use.ci_low)} to ${pct(use.ci_high)}`
  if (use.buyers === 0)
    return (
      <p>
        You haven’t bought {name} in any of your {total} at this scope ({interval} of games).
      </p>
    )
  const compared = use.heroes.some((h) => h.population_buy_rate !== null)
  return (
    <>
      <p className="muted improve-hint">
        You bought it in {use.buyers.toLocaleString()} of your {total} at this scope: {pct(use.buy_rate)} (
        {interval}). {compared && 'The dashed line on each bar is how often players at the ranks covered above buy it on that hero. '}
        Buying an item more or less often is not good or bad in itself, so the bars have no verdict.
      </p>
      <div className="table-scroll">
        <table className="data-table wide-table">
          <thead>
            <tr>
              <th className="col-hero">Hero</th>
              <th>Bought in</th>
              <th className="col-interval">How often you buy it & 95% CI</th>
              <th title="Your average purchase time minus the baseline average.">Purchase timing</th>
              <th>Record with it</th>
              <th title="Your win rate with this item on this hero against the baseline, as in the hero’s Items table.">
                Win rate verdict
              </th>
            </tr>
          </thead>
          <tbody>
            {use.heroes.map((h) => (
              <tr key={h.hero_id}>
                <td className="col-hero">
                  <span className="enemy-cell">
                    <HeroIcon name={h.hero_name} url={h.hero_image_url} />
                    {h.hero_name}
                  </span>
                </td>
                <td>
                  {h.buyers} of {h.hero_games} {h.hero_games === 1 ? 'game' : 'games'}
                </td>
                <td className="col-interval">
                  {/* Always the neutral tone: see the hint above. */}
                  <IntervalBar
                    winrate={h.buy_rate}
                    ciLow={h.ci_low}
                    ciHigh={h.ci_high}
                    globalRate={h.population_buy_rate}
                    games={h.hero_games}
                    baselineGames={h.population_games}
                    verdict="not_enough_data"
                  />
                </td>
                {h.item ? (
                  <>
                    <td className="col-delta">{fmtTiming(h.item.purchase_timing_delta_s)}</td>
                    <td>
                      <SampleSize games={h.item.games} wins={h.item.wins} />
                    </td>
                    <td>
                      <VerdictBadge
                        verdict={h.item.verdict}
                        games={h.item.games}
                        reason={h.item.verdict_reason}
                        baselineGames={h.item.global_matches}
                        sample={`with ${name}`}
                      />
                    </td>
                  </>
                ) : (
                  <td colSpan={3} className="muted">
                    Never bought on this hero
                  </td>
                )}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  )
}
