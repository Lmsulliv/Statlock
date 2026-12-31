import { useMemo, useState } from 'react'
import type { ItemRow } from '../../api/types'
import { BaselineCell, DeltaCell } from '../../components/cells'
import { DirectionMarker } from '../../components/DirectionMarker'
import { IntervalBar } from '../../components/IntervalBar'
import { ItemLink } from '../../components/ItemLink'
import { SampleSize } from '../../components/SampleSize'
import { VERDICT_ORDER } from '../../components/verdict'
import { SortableTh, type Sort } from '../../components/SortableTh'
import { VerdictBadge } from '../../components/VerdictBadge'
import { fmtPct, fmtPctExact, fmtTiming } from '../../format'

type SortKey = 'name' | 'games' | 'winrate' | 'global' | 'raw_delta' | 'delta' | 'timing' | 'verdict'

interface Column {
  key: SortKey
  label: string
  title?: string
  // A second sortable value sharing this column's cell, for a figure rendered
  // on the interval bar rather than in a column of its own.
  also?: { key: SortKey; label: string; title: string }
}

// Same column shape as the matchup table, plus the extra purchase-timing column.
// Titles explain the columns that need interpreting. The two delta columns fold
// into the win-rate bar exactly as they do there — see MatchupTable.
const COLUMNS: Column[] = [
  { key: 'name', label: 'Item' },
  { key: 'games', label: 'Record' },
  {
    key: 'winrate',
    label: 'Win rate & 95% CI',
    also: {
      key: 'delta',
      label: 'Adj. Δ',
      title:
        'Shrinkage-adjusted rate minus the baseline; thin samples are pulled toward the baseline first. Shown at the end of the bar, with an arrow for which side of the baseline your rate is on.',
    },
  },
  {
    key: 'global',
    label: 'Expected',
    title:
      'The win rate you would have with this item if it helped you exactly as much as it helps other players on this hero, given how often you win on the hero anyway.',
  },
  {
    key: 'timing',
    label: 'Purchase timing',
    title:
      'Your average purchase time minus the baseline average, capturing when you buy this item independent of its win rate.',
  },
  {
    key: 'verdict',
    label: 'Verdict',
    title:
      'Whether the item does more or less for you than for other players. Being good at the hero is already in the expected rate, so it doesn’t count for the item.',
  },
]

// What the expected rate is worked out from, for the bar's tooltip.
function expectedTip(r: ItemRow, baselineName: string): string {
  if (r.global_rate === null || r.raw_delta === null) return 'Nothing to compare with at this scope.'
  const { field_winrate = null, field_winrate_without = null, hero_winrate = null, hero_games = 0 } = r
  const others = baselineName === 'Global' ? 'Other players' : `${baselineName} players`
  return (
    `You win ${fmtPct(hero_winrate)} of your ${hero_games} games on this hero. ${others} win ` +
    `${fmtPctExact(field_winrate)} with this item and ${fmtPctExact(field_winrate_without)} without it, so ` +
    `${fmtPctExact(r.global_rate)} is expected of you with it. The interval is about that comparison.`
  )
}

function sortValue(r: ItemRow, key: SortKey): number | string | null {
  switch (key) {
    case 'name':
      return r.item_name.toLowerCase()
    case 'games':
      return r.games
    case 'winrate':
      return r.winrate
    case 'global':
      return r.global_rate
    case 'raw_delta':
      return r.raw_delta
    case 'delta':
      return r.delta
    case 'timing':
      return r.purchase_timing_delta_s
    case 'verdict':
      return VERDICT_ORDER[r.verdict]
  }
}

// The sortable per-hero item table, extracted from the old Items screen so the
// hero detail view renders it as one section. Sort state lives inside, like
// MatchupTable.
export function ItemTable({
  rows,
  baselineName = 'Global',
}: {
  rows: ItemRow[]
  baselineName?: string // the comparison group, when it isn't the default
}) {
  const [sort, setSort] = useState<Sort<SortKey>>({
    key: 'name',
    dir: 'asc',
  })

  const onHeader = (key: SortKey) =>
    setSort((s) =>
      s.key === key
        ? { key, dir: s.dir === 'asc' ? 'desc' : 'asc' }
        : { key, dir: key === 'name' ? 'asc' : 'desc' },
    )

  const sorted = useMemo(() => {
    const out = [...rows]
    out.sort((a, b) => {
      const va = sortValue(a, sort.key)
      const vb = sortValue(b, sort.key)
      // Nulls (no baseline / no rate / no timing) always sink to the bottom.
      if (va === null && vb === null) return 0
      if (va === null) return 1
      if (vb === null) return -1
      const cmp =
        typeof va === 'string' && typeof vb === 'string'
          ? va.localeCompare(vb)
          : va < vb
            ? -1
            : va > vb
              ? 1
              : 0
      return sort.dir === 'asc' ? cmp : -cmp
    })
    return out
  }, [rows, sort])

  return (
    <div className="table-scroll">
    <table className="data-table wide-table">
      <thead>
        <tr>
          {COLUMNS.map((c) => (
            <SortableTh
              key={c.key}
              column={c}
              also={c.also && { ...c.also, label: `· ${c.also.label}` }}
              sort={sort}
              onSort={onHeader}
              className={
                c.key === 'name' ? 'col-hero' : c.key === 'winrate' ? 'col-interval' : undefined
              }
            />
          ))}
        </tr>
      </thead>
      <tbody>
        {sorted.map((r) => (
          <tr key={r.item_id}>
            <td className="col-hero">
              <ItemLink itemId={r.item_id} name={r.item_name} url={r.item_image_url} />
            </td>
            <td>
              <SampleSize games={r.games} wins={r.wins} />
            </td>
            <td className="col-interval">
              <IntervalBar
                winrate={r.winrate}
                ciLow={r.ci_low}
                ciHigh={r.ci_high}
                globalRate={r.global_rate}
                games={r.games}
                baselineGames={r.global_matches}
                verdict={r.verdict}
                deltaLabel={
                  <>
                    <DirectionMarker delta={r.delta} games={r.games} />
                    <DeltaCell value={r.delta} games={r.games} />
                  </>
                }
                extraTip={expectedTip(r, baselineName)}
              />
            </td>
            <td>
              <BaselineCell rate={r.global_rate} matches={r.global_matches} />
            </td>
            <td className="col-delta">{fmtTiming(r.purchase_timing_delta_s)}</td>
            <td>
              <VerdictBadge
                verdict={r.verdict}
                games={r.games}
                reason={r.verdict_reason}
                baselineGames={r.global_matches}
                sample={`with ${r.item_name}`}
              />
            </td>
          </tr>
        ))}
      </tbody>
    </table>
    </div>
  )
}
