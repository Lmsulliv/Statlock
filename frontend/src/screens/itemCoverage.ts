import type { CoverageBracket, CoverageEra, MissingBracket, PopulationCoverage } from '../api/types'
import { fmtDayRange } from '../format'
import { rankSpanName } from '../scope/rankName'

// What an item page's population numbers rest on, in words. The server decides which
// brackets count and why the others are missing; this only names them.

const isUnranked = (b: CoverageBracket) => b.badge_min < 10

const named = (b: CoverageBracket): CoverageBracket => ({
  ...b,
  name: isUnranked(b) ? 'games with no recorded rank' : (b.name ?? `badges ${b.badge_min} to ${b.badge_max}`),
})

// "Initiate to Mystic, Eternus": neighbouring brackets print as one span.
export function rankSpans(brackets: CoverageBracket[]): string {
  const spans: CoverageBracket[][] = []
  for (const b of brackets) {
    const last = spans[spans.length - 1]?.slice(-1)[0]
    if (last && !isUnranked(last) && last.badge_max + 1 === b.badge_min)
      spans[spans.length - 1].push(b)
    else spans.push([b])
  }
  return spans
    .map((s) => rankSpanName(named(s[0]), named(s[s.length - 1])))
    .join(', ')
}

const REASON: Record<MissingBracket['reason'], string> = {
  fetch_failed: 'the request to deadlock-api failed and will be retried',
  not_fetched: 'not fetched yet',
  not_reported: 'deadlock-api reports no item data for them',
}

export const eraName = (era: Omit<CoverageEra, 'used' | 'missing'>) =>
  era.label === null || era.started_at === null
    ? 'All time'
    : `${era.label} (${fmtDayRange(era.started_at, era.ended_at)})`

export const coveredRanks = (era: CoverageEra) =>
  era.used.length === 0 ? 'no ranks covered' : rankSpans(era.used)

// One phrase per reason: "Seeker, Oracle to Ascendant (the request ... retried)".
export function missingPhrases(era: CoverageEra): string[] {
  return (Object.keys(REASON) as MissingBracket['reason'][])
    .map((reason) => ({ reason, brackets: era.missing.filter((b) => b.reason === reason) }))
    .filter(({ brackets }) => brackets.length > 0)
    .map(({ reason, brackets }) => `${rankSpans(brackets)} (${REASON[reason]})`)
}

const sharePct = (share: number) => `${Number((share * 100).toFixed(1))}%`

// The headline: how much of the scope the numbers rest on. With one span it also names
// the ranks; with several, the per-era list does.
export function coverageHeadline(coverage: PopulationCoverage): string {
  const { eras, share, games_used, games_in_scope } = coverage
  const games = `${games_used.toLocaleString()} of ${games_in_scope.toLocaleString()} player-games`
  const amount = share === null ? 'no recorded games' : `${sharePct(share)} of games at this scope (${games})`
  if (eras.length !== 1) return `Covers ${amount}, over ${eras.length} eras.`
  const [era] = eras
  const ranks = coveredRanks(era)
  const only = era.used.length === 1 && era.missing.length > 0 ? ' only' : ''
  return `Covers ${ranks}${only}: ${amount}.`
}

// Something is absent that a later fetch could fill, as opposed to games deadlock-api
// never reports.
export const hasGap = (coverage: PopulationCoverage) =>
  coverage.eras.some((e) => e.missing.some((b) => b.reason !== 'not_reported'))
