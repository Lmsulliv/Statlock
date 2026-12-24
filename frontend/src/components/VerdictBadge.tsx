import type { ReactNode } from 'react'
import type { Verdict, VerdictReason } from '../api/types'
import { useScope } from '../scope/useScope'
import { InfoTip } from './InfoTip'
import { NO_COMPARISON_TIP, thinBaselineNote, VERDICT_TONE, verdictLabel, verdictTip } from './verdict'

// A verdict earns color only by its confidence tier (clear = vivid, leaning =
// muted, none = gray); magnitude never drives color (presentation rule 2). The
// neutral tier's wording depends on the sample (see verdictLabel). The badge is
// its own info tooltip trigger (hover/focus/tap), explaining what the tier means
// in one plain sentence. `reason` + `baselineGames` come straight from the row
// (verdict_reason and the baseline's game count) so a thin baseline reads as one.
export function VerdictBadge({
  verdict,
  games,
  reason = null,
  baselineGames = 0,
}: {
  verdict: Verdict
  games: number
  reason?: VerdictReason
  baselineGames?: number
}) {
  const badge = (
    <span className={`badge tone-${VERDICT_TONE[verdict]}`}>
      {verdictLabel(verdict, games, reason)}
    </span>
  )
  if (reason === 'thin_baseline')
    return <ThinBaselineTip baselineGames={baselineGames}>{badge}</ThinBaselineTip>
  if (reason === 'no_comparison') return <InfoTip tip={NO_COMPARISON_TIP}>{badge}</InfoTip>
  return <InfoTip tip={verdictTip(verdict, games)}>{badge}</InfoTip>
}

// Its own component because only this tip depends on the scope: it suggests what
// the viewer can still widen.
function ThinBaselineTip({
  baselineGames,
  children,
}: {
  baselineGames: number
  children: ReactNode
}) {
  const { scope } = useScope()
  return <InfoTip tip={thinBaselineNote(baselineGames, scope)}>{children}</InfoTip>
}
