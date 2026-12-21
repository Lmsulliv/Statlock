import { useAccountCoverage, useEffectiveAccountId } from '../api/queries'
import type { AccountCoverage } from '../api/types'
import { useScope } from '../scope/useScope'
import { STATE_HELP, STATE_LABEL, UnavailableFix } from './analysisState'
import { InfoTip } from './InfoTip'

// The permanent data-coverage line under the printed scope: how many of the
// account's known matches are analyzed, and the gaps that won't close on their
// own (unavailable, never queued). It shows on every tab and on the read-only
// /player route, because its endpoint never writes. Account-wide, not scoped.
//
// Amber marks an operational gap (like the header sync dot), never a verdict.
// Queued and waiting matches are work in progress, so they stay neutral and
// live only in the help text.
export function CoverageLine() {
  const { scope } = useScope()
  const accountId = useEffectiveAccountId(scope)
  const coverage = useAccountCoverage(accountId)
  const data = coverage.data
  if (!data) return null

  const warn = data.tracked && data.unavailable + data.not_queued > 0
  return (
    <div className={warn ? 'scope-coverage coverage-warn' : 'scope-coverage'}>
      <InfoTip tip={<CoverageHelp data={data} />}>
        {warn && <span className="coverage-dot" aria-hidden="true" />}
        {coverageText(data)}
      </InfoTip>
    </div>
  )
}

const n = (x: number) => x.toLocaleString()

export function coverageText(c: AccountCoverage): string {
  if (!c.tracked) {
    return `Coverage: ${n(c.analyzed)} matches analyzed from tracked players' games; this account's own history isn't tracked here`
  }
  if (c.known === 0) return 'Coverage: no matches known yet'
  if (c.complete) return `Coverage: all ${n(c.known)} known matches analyzed`
  const parts = [`Coverage: analyzed ${n(c.analyzed)} of ${n(c.known)} known matches`]
  if (c.unavailable > 0) parts.push(`${n(c.unavailable)} unavailable`)
  if (c.not_queued > 0) parts.push(`${n(c.not_queued)} not queued`)
  return parts.join(' · ')
}

function CoverageHelp({ data }: { data: AccountCoverage }) {
  return (
    <span className="coverage-help">
      <span>
        How complete this account’s data is, across all modes and eras (not
        narrowed by the scope above).
      </span>
      <span>Analyzed: {n(data.analyzed)}</span>
      <span>
        Queued for analysis: {n(data.queued)}. {STATE_HELP.queued}
      </span>
      <span>
        {STATE_LABEL.waiting_upstream}: {n(data.waiting_upstream)}. {STATE_HELP.waiting_upstream}
      </span>
      <span>
        {STATE_LABEL.unavailable}: {n(data.unavailable)}. {STATE_HELP.unavailable} <UnavailableFix />
      </span>
      <span>
        {STATE_LABEL.not_queued}: {n(data.not_queued)}. {STATE_HELP.not_queued}
      </span>
      <span>
        Statlock only knows about matches deadlock-api lists in this account's
        match history. A game missing from that list never appears here.
      </span>
    </span>
  )
}
