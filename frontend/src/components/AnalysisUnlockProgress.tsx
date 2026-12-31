import { useAccountProgress, useEffectiveAccountId } from '../api/queries'
import { usePlayerPin } from '../player/PlayerContext'
import { useScope } from '../scope/useScope'
import { progressCounts } from './progress'
import { ProgressBar } from './ProgressBar'

// The live "unlock" line for the deep-analysis empty states: instead of a bare
// "nothing yet", it tells the user this feature is filling in and shows the same
// analyzed count the onboarding card polls. Renders nothing when there's no
// account resolved, nothing discovered yet (known === 0) or nothing left to analyze;
// the caller's static sync-count fallback covers those. Statistics-free: it renders counts the
// API provides.
//
// Skipped on a public /player profile: the progress endpoint files a discovery
// request, and an anonymous visitor's read must not write. Passing null disables
// the query, so no request is made at all.
export function AnalysisUnlockProgress({ feature }: { feature: string }) {
  const { scope } = useScope()
  const pin = usePlayerPin()
  const accountId = useEffectiveAccountId(scope)
  const progress = useAccountProgress(pin ? null : accountId)
  const data = progress.data
  if (pin || !data || data.known === 0) return null

  // Nothing is pending, so nothing more will unlock by waiting.
  const { done, total, phase } = progressCounts(data)
  if (phase === 'done') return null

  return (
    <div className="unlock-progress">
      <p>
        <strong>{feature}</strong> unlocks as matches are analyzed:{' '}
        {done.toLocaleString()} of {total.toLocaleString()} done.
      </p>
      <ProgressBar value={done} max={total} />
    </div>
  )
}
