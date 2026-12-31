import { useImprovement, usePlayedHeroes } from '../api/queries'
import type {
  HabitEntry,
  HabitGroup,
  Improvement as ImprovementData,
  ImprovementEntry,
  WinCondition,
} from '../api/types'
import { AcrossHeroes } from '../components/AcrossHeroes'
import { iconUrl, lead, versus } from '../components/digest'
import { DigestSummary } from '../components/DigestSummary'
import { EmptyState } from '../components/EmptyState'
import { HeroIcon } from '../components/HeroIcon'
import { ModeNotice } from '../components/ModeNotice'
import { ProvisionalBadge } from '../components/ProvisionalBadge'
import { NoDataYet } from '../components/NoDataYet'
import { QueryBoundary } from '../components/QueryBoundary'
import { VerdictBadge } from '../components/VerdictBadge'
import { fmtNum, fmtPct } from '../format'
import { useBaselineGroup, type BaselineGroup } from '../scope/comparison'
import { GAME_MODE_NORMAL, useScope, type Scope } from '../scope/useScope'

// Signed percentage for the gap readout, e.g. +32% / -8%.
const signedPct = (x: number) => `${x >= 0 ? '+' : ''}${Math.round(x * 100)}%`

export function Improvement() {
  const { scope } = useScope()
  // The digest is built from matchups, items and habits, all Normal-only, so the
  // whole screen stays Normal-only.
  if (scope.gameMode !== GAME_MODE_NORMAL) {
    return (
      <section>
        <h1 className="screen-title">Directions for improvement</h1>
        <ModeNotice />
      </section>
    )
  }
  return <ImprovementBody scope={scope} />
}

function ImprovementBody({ scope }: { scope: Scope }) {
  const improvement = useImprovement(scope)
  const group = useBaselineGroup(scope)
  // Reuse the played-heroes list the ScopeBar resolves names from (same query
  // key, so this is cached, not a new request) to name the selected hero.
  const heroesQuery = usePlayedHeroes(scope)
  const heroName =
    scope.heroId === null
      ? null
      : (heroesQuery.data?.find((h) => h.hero_id === scope.heroId)?.name ??
        `Hero ${scope.heroId}`)

  return (
    <section>
      <h1 className="screen-title">Directions for improvement</h1>
      <p className="screen-sub">
        A short, honest digest of just the calls the data actually supports
        {heroName ? `, scoped to ${heroName}` : ''}. Compare enough things and
        some will look special by luck, so a confirmed weakness or strength has to
        stand out from everything compared here. The watch list collects the gaps
        that don’t, kept separate on purpose. Every number is shown with its own
        95% interval.
      </p>
      <AcrossHeroes />
      <QueryBoundary query={improvement}>
        {(data) =>
          isEmpty(data) && !group.unavailable ? (
            <ImprovementEmpty heroName={heroName} pooled={Boolean(data.across_heroes)} />
          ) : (
            <>
              {data.summary && !group.unavailable && (
                <section className="card improve-wins">
                  <h2 className="improve-heading">Start here</h2>
                  <DigestSummary
                    summary={data.summary}
                    baselineName={group.name}
                    allHeroes={scope.heroId === null}
                    comparing={scope.compareTo !== null}
                  />
                </section>
              )}
              <WinConditions
                conditions={data.win_conditions}
                heroName={heroName}
                comparing={scope.compareTo !== null}
              />
              {group.unavailable ? (
                <EmptyState title="No comparison to show.">
                  <p>{group.unavailable}</p>
                </EmptyState>
              ) : (
                <div className="improve">
                  <ComparisonsNote data={data} />
                  <KindDigest
                    heading="Hero improvement"
                    kind="matchup"
                    data={data}
                    heroName={heroName}
                    baselineName={group.name}
                  />
                  <KindDigest
                    heading="Item improvement"
                    kind="item"
                    data={data}
                    heroName={heroName}
                    baselineName={group.name}
                  />
                  <Habits
                    groups={data.habits ?? []}
                    heroName={heroName}
                    baselineName={group.name}
                  />
                </div>
              )}
            </>
          )
        }
      </QueryBoundary>
    </section>
  )
}

// The watch list is long because the digest looks at a lot; this says how much of it luck
// alone explains.
function ComparisonsNote({ data }: { data: ImprovementData }) {
  if (!data.comparisons || data.comparisons.total === 0) return null
  const { total, watch_by_chance } = data.comparisons
  return (
    <p className="muted improve-hint">
      Picked from {total.toLocaleString()} {total === 1 ? 'comparison' : 'comparisons'}. If none of
      them meant anything, about {watch_by_chance.toLocaleString()} would still be on the watch
      lists.
    </p>
  )
}

// One labeled half of the digest — heroes or items. The three verdict groups
// are the same as before; we just split each one by `kind` so a hero line never
// lands in the item half (and vice versa). The grouping itself is the server's,
// so scenario 5 (no unconfirmed delta outside the watch list) still holds.
function KindDigest({
  heading,
  kind,
  data,
  heroName,
  baselineName,
}: {
  heading: string
  kind: ImprovementEntry['kind']
  data: ImprovementData
  heroName: string | null
  baselineName: BaselineGroup['name']
}) {
  const pick = (list: ImprovementEntry[]) => list.filter((e) => e.kind === kind)
  return (
    <section className="improve-half">
      <h2 className="improve-heading">{heading}</h2>
      <ImprovementSection
        title="Confirmed weaknesses"
        hint="Below the baseline by more than luck explains, largest first; these are the priorities."
        entries={pick(data.confirmed_weaknesses)}
        heroName={heroName}
        baselineName={baselineName}
      />
      <ImprovementSection
        title="Confirmed strengths"
        hint="Above it by more than luck explains, to lean on."
        entries={pick(data.confirmed_strengths)}
        heroName={heroName}
        baselineName={baselineName}
      />
      <ImprovementSection
        title="Watch list"
        hint="Gaps too small or too few games to rule out luck, worth keeping an eye on."
        entries={pick(data.watch_list)}
        heroName={heroName}
        baselineName={baselineName}
        watch
      />
    </section>
  )
}

// "What wins your games": each surfaced condition splits the scoped matches in
// two and shows the win rate (with its 95% interval) on each side, plus the gap
// — the lever. The server only sends conditions whose gap has an interval clear
// of zero, so a thin or noisy split is simply absent rather than shown with a
// caveat. One that goes with losing is listed apart: under this heading it would
// read as advice. Honors the hero scope automatically (the API narrowed the
// splits to the selected hero's games).
function WinConditions({
  conditions,
  heroName,
  comparing,
}: {
  conditions: WinCondition[]
  heroName: string | null
  comparing: boolean // against the bracket above, which this card ignores
}) {
  const winning = conditions.filter((c) => c.gap >= 0)
  const losing = conditions.filter((c) => c.gap < 0)
  return (
    <section className="card improve-wins">
      <h2 className="improve-heading">What wins your games</h2>
      <p className="muted improve-hint">
        Early-game conditions that go with winning more of your games, largest
        gap first. Each splits your{heroName ? ` ${heroName}` : ''}{' '}
        games and compares the two sides; only gaps the data supports are shown.
        {comparing &&
          ' “The field” here always means the players in your selected rank range,' +
            ' not the bracket above.'}
      </p>
      {winning.length === 0 ? (
        <p className="muted">
          No condition clearly goes with winning at this scope. With more games,
          one could still show.
        </p>
      ) : (
        <WinConditionList conditions={winning} />
      )}
      {losing.length > 0 && (
        <>
          <h3 className="card-title">Goes with losing</h3>
          <p className="muted improve-hint">
            You win less often when these hold. They may be a sign of a certain kind
            of game rather than a mistake.
          </p>
          <WinConditionList conditions={losing} />
        </>
      )}
    </section>
  )
}

function WinConditionList({ conditions }: { conditions: WinCondition[] }) {
  return (
    <ul className="improve-list">
      {conditions.map((c) => (
        <li key={c.key} className="improve-item improve-win">
          <span>
            <strong>{c.label}</strong> <span className="muted">— {c.description}.</span>
            <br />
            You win <strong>{fmtPct(c.met.rate)}</strong> ({fmtPct(c.met.ci_low)}–
            {fmtPct(c.met.ci_high)}) when it holds vs <strong>{fmtPct(c.not_met.rate)}</strong>{' '}
            ({fmtPct(c.not_met.ci_low)}–{fmtPct(c.not_met.ci_high)}) when it doesn’t —{' '}
            <strong>{signedPct(c.gap)}</strong> swing (between {signedPct(c.gap_low)} and{' '}
            {signedPct(c.gap_high)}).
          </span>
        </li>
      ))}
    </ul>
  )
}

function ImprovementSection({
  title,
  hint,
  entries,
  heroName,
  baselineName,
  watch = false,
}: {
  title: string
  hint: string
  entries: ImprovementEntry[]
  heroName: string | null
  baselineName: BaselineGroup['name']
  watch?: boolean
}) {
  return (
    <section className="card">
      <h3 className="card-title">
        {title} <span className="muted">({entries.length})</span>
      </h3>
      <p className="muted improve-hint">{hint}</p>
      {entries.length === 0 ? (
        <p className="muted">
          {heroName
            ? `No confirmed calls for ${heroName} yet at this scope.`
            : 'Nothing here at the current scope.'}
        </p>
      ) : (
        <ul className="improve-list">
          {entries.map((e) => (
            <li key={`${e.kind}-${e.subject}-${e.hero_id ?? ''}`} className="improve-item">
              <HeroIcon name={e.subject} url={iconUrl(e)} />
              <span>
                <strong>{lead(e)}</strong> ({e.games} games) you win {fmtPct(e.winrate)}{' '}
                {versus(e, baselineName)} [CI {fmtPct(e.ci_low)}–{fmtPct(e.ci_high)}].
                {watch && <span className="muted"> Need more games to confirm.</span>}
              </span>{' '}
              <VerdictBadge verdict={e.verdict} games={e.games} amongMany />
            </li>
          ))}
        </ul>
      )}
    </section>
  )
}

// The digest's third part: per-hero metrics from Performance and Laning. One
// collapsible card per hero, because a regular player has dozens of these. The
// order of heroes and entries is the server's.
function Habits({
  groups,
  heroName,
  baselineName,
}: {
  groups: HabitGroup[]
  heroName: string | null
  baselineName: BaselineGroup['name']
}) {
  return (
    <section className="improve-half">
      <h2 className="improve-heading">Habits by hero</h2>
      <p className="muted improve-hint habit-hint">
        Your per-game and lane-end numbers on each hero, next to other players of
        that same hero. Full-game numbers are partly a result of winning or losing,
        not only a cause; the lane-end ones are less affected.
      </p>
      {groups.length === 0 ? (
        <p className="muted">
          {heroName
            ? `No habit on ${heroName} stands out yet at this scope.`
            : 'No habit stands out at the current scope.'}
        </p>
      ) : (
        groups.map((g, i) => (
          <HabitHero key={g.hero_id} group={g} open={i === 0} baselineName={baselineName} />
        ))
      )}
    </section>
  )
}

function HabitHero({
  group,
  open,
  baselineName,
}: {
  group: HabitGroup
  open: boolean
  baselineName: BaselineGroup['name']
}) {
  const { confirmed_weaknesses: weak, confirmed_strengths: strong, watch_list: watch } = group
  const counts = [
    weak.length > 0 && `${weak.length} ${weak.length === 1 ? 'weakness' : 'weaknesses'}`,
    strong.length > 0 && `${strong.length} ${strong.length === 1 ? 'strength' : 'strengths'}`,
    watch.length > 0 && `${watch.length} to watch`,
  ].filter(Boolean)
  return (
    <details className="card habit-hero" open={open}>
      <summary>
        <HeroIcon name={group.hero_name} url={group.hero_image_url} />
        <strong>{group.hero_name}</strong>
        <span className="muted">{counts.join(' · ')}</span>
      </summary>
      {group.provisional && <ProvisionalBadge show />}
      {weak.length > 0 && (
        <>
          <h3 className="card-title">Confirmed weaknesses</h3>
          <HabitList entries={weak} baselineName={baselineName} />
        </>
      )}
      {strong.length > 0 && (
        <>
          <h3 className="card-title">Confirmed strengths</h3>
          <HabitList entries={strong} baselineName={baselineName} />
        </>
      )}
      {watch.length > 0 && (
        <details className="habit-watch">
          <summary>Watch list ({watch.length})</summary>
          <p className="muted">Not confirmed: many of these fade with more games.</p>
          <HabitList entries={watch} baselineName={baselineName} watch />
        </details>
      )}
    </details>
  )
}

function HabitList({
  entries,
  baselineName,
  watch = false,
}: {
  entries: HabitEntry[]
  baselineName: BaselineGroup['name']
  watch?: boolean
}) {
  return (
    <ul className="improve-list">
      {entries.map((e) => (
        <li key={`${e.report}-${e.key}`} className="improve-item">
          <span>
            <strong>{lead(e)}</strong> ({e.games} games): you average {fmtNum(e.mean)}{' '}
            {versus(e, baselineName)} [CI {fmtNum(e.ci_low)}–{fmtNum(e.ci_high)}].
            {watch && <span className="muted"> Need more games to confirm.</span>}
          </span>{' '}
          <VerdictBadge verdict={e.verdict} games={e.games} amongMany />
        </li>
      ))}
    </ul>
  )
}

const isEmpty = (d: ImprovementData) =>
  d.confirmed_weaknesses.length === 0 &&
  d.confirmed_strengths.length === 0 &&
  d.watch_list.length === 0 &&
  d.win_conditions.length === 0 &&
  (d.habits ?? []).length === 0

// Nothing confirmed yet: explain why with live sync counts rather than a blank
// screen (presentation rule 5 / scenario 6).
// `pooled`: the across-all-heroes block above does have something to report.
function ImprovementEmpty({ heroName, pooled }: { heroName: string | null; pooled: boolean }) {
  const nothing = pooled ? 'Nothing to report hero by hero yet.' : 'Nothing to report yet.'
  return (
    <NoDataYet
      title={heroName ? `Nothing to report for ${heroName} yet.` : nothing}
      advice={
        <>
          No matchup, item or habit{heroName && ` on ${heroName}`} has enough evidence to call
          yet. Keep playing, or lower <strong>Min games</strong> / widen the rank range to see
          softer signals.
        </>
      }
    >
      Your confirmed strengths and weaknesses — the matchups and items where
      your win rate clearly departs from the baseline, your habits on each hero,
      plus what tends to win your games — will appear here.
    </NoDataYet>
  )
}
