import type { ReactNode } from 'react'
import type { Verdict } from '../api/types'
import { InfoTip } from './InfoTip'
import { INTERVAL_TIP, VERDICT_TONE } from './verdict'

interface Props {
  winrate: number | null
  ciLow: number | null
  ciHigh: number | null
  globalRate: number | null
  // The samples behind the rate and the baseline, stated in the tooltip. Required, so
  // no bar can leave them out.
  games: number
  baselineGames: number
  verdict: Verdict
  // Win rates live on 0..1 and render as percentages. Continuous metrics (net
  // worth/min, KDA, ...) don't, so an optional linear `domain` maps raw values
  // into the bar and an optional `format` labels them. Both omitted -> the
  // original win-rate behavior, unchanged for every existing caller.
  domain?: { min: number; max: number }
  format?: (x: number | null) => string
  // A delta rendered at the end of the bar's label row instead of in its own
  // table column — same number, one fewer column to scroll past. Optional, so
  // the callers that don't pass it render exactly as before. `extraTip` adds a
  // line to the tooltip for a value that no longer has a column of its own.
  deltaLabel?: ReactNode
  extraTip?: string
}

const clamp = (x: number) => Math.max(0, Math.min(1, x))
// The tooltip's win rates carry one more digit than the label on the bar.
const pctExact = (x: number | null) => (x === null ? '—' : `${(x * 100).toFixed(1)}%`)
const overGames = (n: number) => `over ${n.toLocaleString()} ${n === 1 ? 'game' : 'games'}`
const pctLabel = (x: number | null) => (x === null ? '—' : `${Math.round(x * 100)}%`)

// Win rate (or a continuous metric) rendered as a 95% confidence interval: a bar
// with whiskers, never a bare number (presentation rule 1). Tiny samples produce
// visibly huge whiskers — that is the feature working, not a bug.
//
// Color encodes significance, not magnitude (rule 2): the interval is tinted only
// when the server's verdict is a confirmed strength/weakness. We read `verdict`
// straight from the API and never recompute it. Positioning is the only thing
// computed here — pure layout, not statistics.
export function IntervalBar({
  winrate,
  ciLow,
  ciHigh,
  globalRate,
  games,
  baselineGames,
  verdict,
  domain,
  format,
  deltaLabel,
  extraTip,
}: Props) {
  const tone = VERDICT_TONE[verdict]
  const fmt = format ?? pctLabel
  const exact = format ?? pctExact

  // Map a raw value to its 0..1 position on the bar: identity for win rates,
  // linear within [min, max] for a continuous domain.
  const span = domain ? domain.max - domain.min || 1 : 1
  const posOf = (x: number) => (domain ? (x - domain.min) / span : x)
  const left = (x: number) => `${(clamp(posOf(x)) * 100).toFixed(2)}%`
  const hasInterval = ciLow !== null && ciHigh !== null

  // The exact numbers lead the tip; the plain-language explainer follows.
  // `extraTip` sits between them — it carries a figure that used to have its own
  // column, so it has to be readable, not merely implied.
  const tip = (
    <>
      <strong className="infotip-summary">
        <span>{`You: ${exact(winrate)} ${overGames(games)}`}</span>
        <span>
          {hasInterval
            ? `95% interval: ${exact(ciLow)} to ${exact(ciHigh)}`
            : '95% interval: not enough games for one'}
        </span>
        <span>
          {globalRate !== null
            ? `Baseline: ${exact(globalRate)} ${overGames(baselineGames)}`
            : 'Baseline: none at this scope'}
        </span>
      </strong>
      {extraTip && <span className="infotip-extra">{extraTip}</span>}
      {INTERVAL_TIP}
    </>
  )

  return (
    <InfoTip tip={tip} block className="interval">
      <div className={`interval-bar tone-${tone}`}>
        <div className="interval-track" />
        {globalRate !== null && (
          <div className="interval-baseline" style={{ left: left(globalRate) }} />
        )}
        {hasInterval && (
          <div
            className="interval-whisker"
            style={{
              left: left(ciLow as number),
              width: `${(clamp(posOf(ciHigh as number)) - clamp(posOf(ciLow as number))) * 100}%`,
            }}
          >
            <span className="cap cap-low" />
            <span className="cap cap-high" />
          </div>
        )}
        {winrate !== null && (
          <div className="interval-point" style={{ left: left(winrate) }} />
        )}
      </div>
      <div className="interval-labels">
        <span className="interval-rate">{fmt(winrate)}</span>
        {/* One text node for the range, so nothing can break between the bound
            and the dash; `.interval-ci` is nowrap, which is what actually holds
            it on one line. `.interval-ci-level` is display:none by default and
            revealed only on the Overview's hero cards, where the label sits on
            its own line and has room to say which interval this is. */}
        <span className="interval-ci">
          <span className="interval-ci-level">95% </span>
          {`CI ${fmt(ciLow)}–${fmt(ciHigh)}`}
        </span>
        {globalRate !== null && (
          <span className="interval-baseline-key">baseline {fmt(globalRate)}</span>
        )}
        {/* Pushed to the far end of the label row, so it reads as "this bar,
            that far off the baseline" rather than as a separate column. */}
        {deltaLabel !== undefined && (
          <span className="interval-delta">{deltaLabel}</span>
        )}
      </div>
    </InfoTip>
  )
}
