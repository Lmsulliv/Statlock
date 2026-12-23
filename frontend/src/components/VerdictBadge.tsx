import type { Verdict, VerdictReason } from '../api/types'
import { InfoTip } from './InfoTip'
import { VERDICT_TONE, verdictLabel, verdictTip } from './verdict'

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
  return (
    <InfoTip tip={verdictTip(verdict, games, reason, baselineGames)}>
      <span className={`badge tone-${VERDICT_TONE[verdict]}`}>
        {verdictLabel(verdict, games, reason)}
      </span>
    </InfoTip>
  )
}
