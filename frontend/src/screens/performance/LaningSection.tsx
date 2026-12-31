import { useLaning } from '../../api/queries'
import { MetricScopeBlock } from '../../components/MetricScopeBlock'
import { NoDataYet } from '../../components/NoDataYet'
import { QueryBoundary } from '../../components/QueryBoundary'
import { useBaselineGroup } from '../../scope/comparison'
import type { Scope } from '../../scope/useScope'

// The old Laning screen's body: early-game numbers at the lane-end mark per
// hero and overall, vs the live population baseline.
export function LaningSection({ scope }: { scope: Scope }) {
  const laning = useLaning(scope)
  const { name } = useBaselineGroup(scope)
  return (
    <>
      <p className="screen-sub">
        Lane outcomes drive Deadlock games, so this is your early game laid bare. Tracks
        net worth, last hits, denies, and deaths to your lane opponent at the
        10-minute mark for each hero and
        overall, and compares with the live baseline of everyone else at this scope. Every
        player is measured at the same fixed point in the match, so the numbers are
        directly comparable. Each metric shows a mean with its 95% confidence
        interval, and the gold dashed line marks the baseline
        when there is one. Color marks a confirmed verdict only. Matches that ended
        before laning closed, or that nobody else has data for, show personal data only.
      </p>
      <QueryBoundary query={laning}>
        {(rows) => {
          // heroId null renders all rows; a set heroId keeps only that hero's
          // block, which naturally drops the overall row (its hero_id is null).
          const shown =
            scope.heroId === null
              ? rows
              : rows.filter((row) => row.hero_id === scope.heroId)
          return shown.length === 0 ? (
            <LaningEmpty />
          ) : (
            shown.map((row) => (
              // Every laning metric is read at the same lane-end mark, so the
              // qualifier is hoisted into the column header instead of repeating
              // on all four rows; the per-metric sample always equals the block's
              // game count here (a match either has a lane-end snapshot or has no
              // row at all), so the Sample column would only restate it.
              <MetricScopeBlock
                key={`${row.scope}-${row.hero_id ?? 'all'}`}
                row={row}
                qualifier="@ lane end"
                showSample={false}
                baselineName={name}
              />
            ))
          )
        }}
      </QueryBoundary>
    </>
  )
}

function LaningEmpty() {
  return (
    <NoDataYet title="No laning data to show yet." feature="Laning analysis">
      Your net worth, last hits, denies, and deaths at the 10-minute mark for
      each hero, next to the field's baseline, will appear here.
    </NoDataYet>
  )
}
