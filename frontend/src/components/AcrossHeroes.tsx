import type { ReactNode } from 'react'
import { Link, useLocation } from 'react-router-dom'
import { useImprovement } from '../api/queries'
import type { EarlyDeaths, MetricField } from '../api/types'
import { fmtNum } from '../format'
import { useHref } from '../player/PlayerContext'
import { useBaselineGroup } from '../scope/comparison'
import { searchWithout } from '../scope/search'
import { useScope } from '../scope/useScope'
import { IntervalBar } from './IntervalBar'
import { LeftOutNote, mostLeftOut } from './LeftOutNote'
import { domainFor } from './MetricScopeBlock'
import { ProvisionalBadge } from './ProvisionalBadge'
import { VerdictBadge } from './VerdictBadge'

const SAMPLE = 'across all your heroes'

// What Overview and Improvement lead with for a player who has too few games on every
// hero: a few numbers pooled over all of them. The server decides whether there is a
// block at all, so this renders nothing for everyone else (and while loading).
export function AcrossHeroes() {
  const { scope } = useScope()
  const { search } = useLocation()
  const href = useHref()
  const { name } = useBaselineGroup(scope)
  const block = useImprovement(scope).data?.across_heroes
  if (!block) return null

  // Performance hides its Overall block while a hero is selected.
  const performance = { pathname: href('/performance'), search: searchWithout(search, 'hero_id') }
  return (
    <section className="card across-heroes">
      <div className="card-head">
        <h2 className="card-title">Across all your heroes</h2>
        <Link className="card-link" to={performance}>
          All metrics →
        </Link>
      </div>
      <p className="muted digest-count">
        {block.games} {block.games === 1 ? 'game' : 'games'} on {block.heroes}{' '}
        {block.heroes === 1 ? 'hero' : 'heroes'}. No single hero has enough games to judge
        yet, so these numbers pool every hero you played
        {scope.heroId !== null && ', whatever My hero is set to'}.
      </p>
      <div className="focus-strip">
        {block.metrics.map((m) => (
          <MetricCard key={m.key} metric={m} baselineName={name} />
        ))}
        <EarlyDeathsCard share={block.early_deaths} baselineName={name} />
      </div>
      <LeftOutNote
        games={mostLeftOut([...block.metrics, ...(block.early_deaths ? [block.early_deaths] : [])])}
      />
      {block.provisional && <ProvisionalBadge show />}
    </section>
  )
}

function MetricCard({ metric: m, baselineName }: { metric: MetricField; baselineName?: string }) {
  return (
    <Card title={m.label} sample={`${m.games} ${m.games === 1 ? 'game' : 'games'}`}>
      <IntervalBar
        winrate={m.mean}
        ciLow={m.ci_low}
        ciHigh={m.ci_high}
        globalRate={m.baseline_mean}
        games={m.games}
        baselineGames={m.baseline_games}
        verdict={m.verdict}
        domain={domainFor(m)}
        format={fmtNum}
      />
      <Baseline games={m.baseline_games} name={baselineName} />
      <Verdict row={m} />
    </Card>
  )
}

const EARLY_TITLE = 'Games with a death in the first 10 minutes'

// Null means no game can answer the question, which is not the same as never dying
// early, so it is said in words and no number is shown.
function EarlyDeathsCard({
  share,
  baselineName,
}: {
  share: EarlyDeaths | null
  baselineName?: string
}) {
  if (share === null)
    return (
      <Card title={EARLY_TITLE}>
        <span className="focus-card-body">
          Not known yet. Death times come from analyzed matches, and none of these games has
          them so far.
        </span>
      </Card>
    )
  return (
    <Card title={EARLY_TITLE} sample={`${share.games_with} of ${share.games} analyzed games`}>
      <IntervalBar
        winrate={share.rate}
        ciLow={share.ci_low}
        ciHigh={share.ci_high}
        globalRate={share.baseline_rate}
        games={share.games}
        baselineGames={share.baseline_games}
        verdict={share.verdict}
      />
      <Baseline games={share.baseline_games} name={baselineName} />
      <Verdict row={share} />
    </Card>
  )
}

function Card({
  title,
  sample,
  children,
}: {
  title: string
  sample?: string
  children: ReactNode
}) {
  return (
    <div className="focus-card">
      <strong>{title}</strong>
      {sample && <span className="focus-card-body">{sample}</span>}
      {children}
    </div>
  )
}

// The bar already labels the baseline's value; this adds whose games it rests on.
function Baseline({ games, name }: { games: number; name?: string }) {
  if (games === 0) return <span className="focus-card-body">No baseline to compare with.</span>
  return (
    <span className="focus-card-body">
      Baseline: {games.toLocaleString()} games by {name ? `${name} players` : 'other players'} on
      these heroes.
    </span>
  )
}

function Verdict({ row }: { row: MetricField | EarlyDeaths }) {
  return (
    <VerdictBadge
      verdict={row.verdict}
      games={row.games}
      reason={row.verdict_reason}
      baselineGames={row.baseline_games}
      gamesNeeded={row.games_needed}
      sample={SAMPLE}
    />
  )
}
