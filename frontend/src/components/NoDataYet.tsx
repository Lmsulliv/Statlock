import type { ReactNode } from 'react'
import { useSyncStatus } from '../api/queries'
import { useRunsServer } from '../api/useCanManage'
import { AnalysisUnlockProgress } from './AnalysisUnlockProgress'
import { DemoProfileLink } from './DemoProfileLink'
import { EmptyState } from './EmptyState'
import { QueryBoundary } from './QueryBoundary'

// The empty state of every analysis screen (presentation rule 5): what would be here,
// how far the worker is, and what to do about it. `feature` adds the live "unlocks as
// matches are analyzed" line, for analyses that need full match data.
export function NoDataYet({
  title,
  feature,
  advice = 'Matches are ingested, but none fall in the current scope. Try widening the rank range, or switching the era or game mode.',
  children,
}: {
  title: string
  feature?: string
  advice?: ReactNode // what to try when there are matches, just none here
  children: ReactNode
}) {
  const sync = useSyncStatus()
  return (
    <EmptyState title={title}>
      <p>{children}</p>
      {feature && <AnalysisUnlockProgress feature={feature} />}
      <QueryBoundary query={sync}>
        {(s) => (
          <>
            <p>
              {s.fetched.toLocaleString()} matches fetched ·{' '}
              {s.queue_depth.toLocaleString()} queued ·{' '}
              {s.unavailable.toLocaleString()} unavailable.
            </p>
            {s.fetched === 0 ? <NothingIngested /> : <p>{advice}</p>}
          </>
        )}
      </QueryBoundary>
      <DemoProfileLink />
    </EmptyState>
  )
}

function NothingIngested() {
  const runsServer = useRunsServer()
  if (!runsServer) return <p>No matches have been analyzed here yet. Check back later.</p>
  return (
    <p>
      The worker hasn’t ingested any matches yet. Add an account with{' '}
      <code>statlock ingest add-account &lt;id&gt; --self</code>, run{' '}
      <code>statlock ingest run-daemon</code>, and come back in an hour.
    </p>
  )
}
