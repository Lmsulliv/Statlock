import { useState } from 'react'
import { useTrends, type TrendsParams } from '../../api/queries'
import type { TrendMetric, TrendPoint } from '../../api/types'
import { NumberField } from '../../components/NumberField'
import { ProvisionalBadge } from '../../components/ProvisionalBadge'
import { dotIndexes } from '../../components/chartDots'
import { LeftOutNote, mostLeftOut } from '../../components/LeftOutNote'
import { NoDataYet } from '../../components/NoDataYet'
import { QueryBoundary } from '../../components/QueryBoundary'
import { VerdictBadge } from '../../components/VerdictBadge'
import { VERDICT_TONE } from '../../components/verdict'
import { fmtNum, fmtPctExact } from '../../format'
import { useBaselineGroup } from '../../scope/comparison'
import type { Scope } from '../../scope/useScope'

const DEFAULT_WINDOW = 20 // mirrors stats::trends::TRENDS_WINDOW_DEFAULT
const MIN_WINDOW = 2 // a "window" of one game would just be the raw games
const MAX_WINDOW = 200 // mirrors stats::trends::TRENDS_WINDOW_MAX


// The old Trends screen's body: win rate and per-game numbers over time. The
// view toggles are UI state, not scope, so they stay local useState (they'd be
// erased from the URL by the scope bar anyway — useScope.update() rebuilds the
// query string from scope keys only).
export function TrendsSection({ scope }: { scope: Scope }) {
  const [opts, setOpts] = useState<TrendsParams>({
    mode: 'rolling',
    granularity: 'week',
    windowGames: DEFAULT_WINDOW,
  })
  const trends = useTrends(scope, opts)
  const { name } = useBaselineGroup(scope)

  return (
    <>
      <p className="screen-sub">
        Are you getting better? Win rate and your per-game numbers over time, the
        same stats as the Overall view but tracked match by match. Toggle a rolling
        average over your last N games to smooth the noise, or calendar buckets to
        compare week against week. The gold dashed line is the reference — your
        overall win rate, or the field's average on the heroes you played at that point,
        so it moves when your heroes do. Thin windows can't
        say much, so they grey out rather than swing the line on luck.
      </p>

      <TrendsControls opts={opts} onChange={setOpts} />

      <QueryBoundary query={trends}>
        {(data) =>
          data.metrics.length === 0 ? (
            <TrendsEmpty />
          ) : (
            <>
              <div className="screen-badge-row">
                <ProvisionalBadge show={data.provisional} />
              </div>
              <div className="trend-grid">
                {data.metrics.map((m) => (
                  <MetricCard key={m.key} metric={m} baselineName={name} />
                ))}
              </div>
              <LeftOutNote games={mostLeftOut(data.metrics)} />
            </>
          )
        }
      </QueryBoundary>
    </>
  )
}

function TrendsControls({
  opts,
  onChange,
}: {
  opts: TrendsParams
  onChange: (next: TrendsParams) => void
}) {
  return (
    <div className="trend-controls">
      <div className="toggle" role="group" aria-label="Trend view">
        <button
          type="button"
          aria-pressed={opts.mode === 'rolling'}
          className={opts.mode === 'rolling' ? 'toggle-opt active' : 'toggle-opt'}
          onClick={() => onChange({ ...opts, mode: 'rolling' })}
        >
          Rolling average
        </button>
        <button
          type="button"
          aria-pressed={opts.mode === 'calendar'}
          className={opts.mode === 'calendar' ? 'toggle-opt active' : 'toggle-opt'}
          onClick={() => onChange({ ...opts, mode: 'calendar' })}
        >
          Calendar
        </button>
      </div>

      {opts.mode === 'rolling' ? (
        <label className="trend-window">
          Window
          <NumberField
            value={opts.windowGames}
            min={MIN_WINDOW}
            max={MAX_WINDOW}
            onCommit={(windowGames) => onChange({ ...opts, windowGames })}
          />
          games
        </label>
      ) : (
        <div className="toggle" role="group" aria-label="Calendar granularity">
          <button
            type="button"
            aria-pressed={opts.granularity === 'week'}
            className={opts.granularity === 'week' ? 'toggle-opt active' : 'toggle-opt'}
            onClick={() => onChange({ ...opts, granularity: 'week' })}
          >
            Week
          </button>
          <button
            type="button"
            aria-pressed={opts.granularity === 'month'}
            className={opts.granularity === 'month' ? 'toggle-opt active' : 'toggle-opt'}
            onClick={() => onChange({ ...opts, granularity: 'month' })}
          >
            Month
          </button>
        </div>
      )}
    </div>
  )
}

const baselineAt = (m: TrendMetric, p: TrendPoint) => p.baseline ?? m.baseline

// Linear y-axis for a metric's sparkline, from its finite point values and the
// baseline. Pure layout (the API owns the statistics). Confidence bounds are left
// out on purpose: a wide t-interval would squash the trend the sparkline exists
// to show. Padded, with a unit-window fallback when everything collapses.
function domainFor(m: TrendMetric): { min: number; max: number } {
  const xs = m.points
    .flatMap((p) => [p.value, baselineAt(m, p)])
    .filter((x): x is number => x !== null && Number.isFinite(x))
  if (xs.length === 0) return { min: 0, max: 1 }
  const min = Math.min(...xs)
  const max = Math.max(...xs)
  if (min === max) {
    const pad = Math.abs(min) || 1
    return { min: min - pad, max: max + pad }
  }
  const pad = (max - min) * 0.1
  return { min: min - pad, max: max + pad }
}

function MetricCard({ metric, baselineName }: { metric: TrendMetric; baselineName?: string }) {
  // A stat this mode never measures gets a plain note, not a number or a dash
  // (presentation-spec, "Stats a mode does not report"). Only Street Brawl has
  // untracked stats today. `=== false` keeps an older response without the field
  // rendering as before.
  if (metric.tracked === false) {
    return (
      <div className="card trend-card">
        <div className="trend-card-head">
          <span className="trend-card-title">{metric.label}</span>
        </div>
        <div className="trend-empty muted">Not tracked in Street Brawl</div>
      </div>
    )
  }

  const isRate = metric.key === 'win_rate'
  const fmt = isRate ? fmtPctExact : fmtNum

  // Win rate is measured against your own games, whatever the comparison group.
  const reference = isRate ? 'your overall' : baselineName ? `${baselineName} baseline` : 'baseline'
  const sample = ` (${metric.baseline_games.toLocaleString()} games)`

  // The latest point with an actual value is the headline "where you are now", and
  // the one the server's verdict is about.
  const valued = metric.points.filter((p) => p.value !== null)
  const latest = valued.length > 0 ? valued[valued.length - 1] : null

  return (
    <div className="card trend-card">
      <div className="trend-card-head">
        <span className="trend-card-title" title={metric.higher_is_better ? 'Higher is better' : 'Lower is better'}>
          {metric.label}
        </span>
        <span className={`trend-latest tone-${VERDICT_TONE[metric.verdict]}`}>
          {fmt(latest?.value ?? null)}
        </span>
      </div>
      <div>
        <VerdictBadge
          verdict={metric.verdict}
          games={latest?.n ?? 0}
          reason={metric.verdict_reason}
          baselineGames={metric.baseline_games}
        />
      </div>
      <Sparkline metric={metric} />
      <div className="trend-card-foot">
        <span>{metric.baseline === null
            ? 'no baseline'
            : `${reference} ${fmt(metric.baseline)}${sample}`}</span>
        <span>{metric.points.length} pts</span>
      </div>
    </div>
  )
}

const W = 320
const H = 64
const PAD_X = 6
const PAD_Y = 10

// Hand-rolled SVG sparkline — no charting library (CLAUDE.md), styled with the
// shared tokens. The trend line connects only consecutive points that clear the
// honesty floor; thin points show as hollow grey dots and break the line, so a
// lucky 3-game week never looks like a real swing.
function Sparkline({ metric }: { metric: TrendMetric }) {
  const fmt = metric.key === 'win_rate' ? fmtPctExact : fmtNum
  const points = metric.points
  const n = points.length
  if (n === 0) return <div className="trend-empty muted">No matches in scope.</div>

  const { min, max } = domainFor(metric)
  const x = (i: number) => (n === 1 ? W / 2 : PAD_X + (i / (n - 1)) * (W - 2 * PAD_X))
  const y = (v: number) => PAD_Y + (1 - (v - min) / (max - min)) * (H - 2 * PAD_Y)

  // Solid runs: maximal stretches of adjacent, above-floor, valued points.
  const isSolid = (p: TrendPoint) => p.enough_data && p.value !== null
  // Off the line: too thin, or solid between two points that aren't.
  const isAlone = (i: number) =>
    !isSolid(points[i]) || ![points[i - 1], points[i + 1]].some((p) => p && isSolid(p))
  const segments: string[] = []
  let run: string[] = []
  points.forEach((p, i) => {
    if (isSolid(p) && p.value !== null) {
      run.push(`${x(i).toFixed(1)},${y(p.value).toFixed(1)}`)
    } else if (run.length > 0) {
      segments.push(run.join(' '))
      run = []
    }
  })
  if (run.length > 0) segments.push(run.join(' '))

  // Each point has its own reference, so this line can move too. With one point it spans
  // the chart, or there would be nothing to see.
  const reference = points.flatMap((p, i) => {
    const value = baselineAt(metric, p)
    return value === null ? [] : [{ x: x(i), y: y(value) }]
  })
  const drawn = reference.length === 1
    ? [PAD_X, W - PAD_X].map((edge) => ({ x: edge, y: reference[0].y }))
    : reference

  return (
    <svg className="sparkline" viewBox={`0 0 ${W} ${H}`} role="img" aria-label={`${metric.label} over time`}>
      {drawn.length > 0 && (
        <polyline
          className="sparkline-baseline"
          points={drawn.map((p) => `${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(' ')}
        />
      )}
      {segments.map((pts, i) => (
        <polyline key={i} className="sparkline-line" points={pts} />
      ))}
      {dotIndexes(n, isAlone).map((i) => {
        const p = points[i]
        return p.value === null ? null : (
          <circle
            key={i}
            className={isSolid(p) ? 'sparkline-dot' : 'sparkline-dot thin'}
            cx={x(i)}
            cy={y(p.value)}
            r={isSolid(p) ? 2 : 1.8}
          >
            <title>
              {p.label}: {fmt(p.value)} · {p.n} games{p.enough_data ? '' : ' · not enough data'}
            </title>
          </circle>
        )
      })}
    </svg>
  )
}

function TrendsEmpty() {
  return (
    <NoDataYet title="No trend data to show yet.">
      Your key metrics plotted over time — rolling or per-week — so you can see
      whether you’re getting better, will appear here.
    </NoDataYet>
  )
}
