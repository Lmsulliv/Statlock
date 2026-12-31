import { useMatchups } from '../../api/queries'
import { BaselineCoverageNote } from '../../components/BaselineCoverageNote'
import { NoDataYet } from '../../components/NoDataYet'
import { QueryBoundary } from '../../components/QueryBoundary'
import { useBaselineGroup } from '../../scope/comparison'
import type { Scope } from '../../scope/useScope'
import { MatchupTable } from './MatchupTable'

// The aggregate matchup grid — the old Matchups screen's body, verbatim. Still
// honors scope.heroId as the "my hero" filter, so a legacy /matchups?hero_id=N
// deep link (redirected here) behaves exactly as it used to.
export function AllHeroesGrid({
  scope,
  heroName,
}: {
  scope: Scope
  heroName: string | null // the hero it is narrowed to, if any
}) {
  const matchups = useMatchups(scope)
  const { name } = useBaselineGroup(scope)
  return (
    <div>
      <h2 className="card-title">{heroName ? `Matchups as ${heroName}` : 'Matchups across all heroes'}</h2>
      <p className="screen-sub">
        One row per enemy hero, sorted A→Z by default; click any header to
        re-sort. Win rate always shows as a 95% confidence interval (a bar with
        whiskers), and the gold dashed line marks the baseline when
        available. Color marks a confirmed verdict, lighting up only when the
        interval clears the baseline.
      </p>
      <QueryBoundary query={matchups}>
        {(rows) => (rows.length === 0 ? <MatchupsEmpty /> : <MatchupTable rows={rows} baselineName={name} />)}
      </QueryBoundary>
      <BaselineCoverageNote scope={scope} kind="matchups" />
    </div>
  )
}

function MatchupsEmpty() {
  return (
    <NoDataYet
      title="No matchups to show yet."
      feature="Matchup analysis"
      advice="Matches are ingested, but none fall in the current scope. Try widening the rank range, switching the era or game mode, or setting the lane view to Overall."
    >
      Your win rate against each enemy hero, with 95% confidence intervals and
      honest verdicts against the global baseline, will appear here.
    </NoDataYet>
  )
}
