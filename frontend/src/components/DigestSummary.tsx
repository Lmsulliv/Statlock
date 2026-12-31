import type { ReactNode } from 'react'
import { Link, type To } from 'react-router-dom'
import type { DigestSummary as Summary, SummaryEntry, SummarySide, WinCondition } from '../api/types'
import { fmtNum, fmtPct } from '../format'
import { iconUrl, lead, versus } from './digest'
import { HeroIcon } from './HeroIcon'
import { ProvisionalBadge } from './ProvisionalBadge'
import { VerdictBadge } from './VerdictBadge'

interface Context {
  baselineName: string | undefined
  allHeroes: boolean // no hero selected, so win conditions pool every hero
  comparing: boolean // against the bracket above, which win conditions ignore
  linkTo?: To // makes each entry a link (Overview)
}

// The digest's opening, shared by Improvement and Overview: what to work on, with
// strengths beside it. The server picked the entries, their order and the counts;
// this renders them as they arrive.
export function DigestSummary({ summary, ...context }: { summary: Summary } & Context) {
  const { work_on, strengths } = summary
  if (work_on.entries.length === 0 && strengths.entries.length === 0)
    return (
      <p className="muted">
        No stat is clearly different from the baseline yet. That doesn’t prove yours match
        it: with more games, a gap could still show.
      </p>
    )
  return (
    <>
      <div className="digest-summary">
        <Side title="Work on" noun={['weakness', 'weaknesses']} side={work_on} {...context} />
        <Side title="Strengths" noun={['strength', 'strengths']} side={strengths} {...context} />
      </div>
      <p className="muted digest-note">
        These are differences from the baseline, not causes. Full-game numbers are partly a
        result of winning or losing.
      </p>
    </>
  )
}

function Side({
  title,
  noun,
  side,
  ...context
}: { title: string; noun: [string, string]; side: SummarySide } & Context) {
  return (
    <section>
      <h3 className="card-title">{title}</h3>
      <p className="muted digest-count">{standing(side, noun)}</p>
      {side.entries.length > 0 && (
        <div className="focus-strip">
          {side.entries.map((e) => (
            <EntryCard key={entryKey(e)} entry={e} {...context} />
          ))}
        </div>
      )}
    </section>
  )
}

// How much of this side is proven, from the server's full counts.
function standing({ confirmed, leaning }: SummarySide, [one, many]: [string, string]): string {
  if (confirmed > 0)
    return (
      `${confirmed} confirmed ${confirmed === 1 ? one : many} at this scope` +
      (leaning > 0 ? `, ${leaning} more possible.` : '.')
    )
  if (leaning > 0)
    return (
      `No ${one} is confirmed yet. ${leaning} ${leaning === 1 ? 'is' : 'are'} possible, and ` +
      `more games could confirm or erase ${leaning === 1 ? 'it' : 'them'}.`
    )
  return `No confirmed or possible ${one} at this scope.`
}

const entryKey = (e: SummaryEntry) =>
  e.kind === 'habit'
    ? `${e.kind}-${e.report}-${e.key}-${e.hero_id}`
    : `${e.kind}-${e.subject}-${e.hero_id ?? ''}`

const isLeaning = (e: SummaryEntry) => e.verdict.startsWith('leaning')

function EntryCard({
  entry: e,
  baselineName,
  allHeroes,
  comparing,
  linkTo,
}: { entry: SummaryEntry } & Context) {
  return (
    <CardFrame linkTo={linkTo}>
      <span className="focus-card-head">
        <HeroIcon name={e.kind === 'habit' ? e.hero_name : e.subject} url={iconUrl(e)} />
        <strong>{lead(e)}</strong>
      </span>
      <span className="focus-card-body">
        {e.kind === 'habit' ? (
          <>
            You average {fmtNum(e.mean)} {versus(e, baselineName)} over {e.games} games [CI{' '}
            {fmtNum(e.ci_low)}–{fmtNum(e.ci_high)}].
          </>
        ) : (
          <>
            You win {fmtPct(e.winrate)} {versus(e, baselineName)} over {e.games} games [CI{' '}
            {fmtPct(e.ci_low)}–{fmtPct(e.ci_high)}].
          </>
        )}
        {isLeaning(e) && ' Unconfirmed.'}
      </span>
      {e.association && (
        <span className="focus-card-body">
          {citation(e.association, allHeroes ? null : e.hero_name ?? null, comparing)}
        </span>
      )}
      <VerdictBadge verdict={e.verdict} games={e.games} />
      {/* Overview is a glance surface, so it leaves the chip to Improvement. */}
      {!linkTo && e.kind === 'habit' && e.provisional && <ProvisionalBadge show />}
    </CardFrame>
  )
}

// A win condition beside the habit it concerns: what went together in the player's
// own games, never what changing the habit would do.
function citation(c: WinCondition, heroName: string | null, comparing: boolean): string {
  const side = (s: WinCondition['met']) =>
    `${fmtPct(s.rate)} [CI ${fmtPct(s.ci_low)}–${fmtPct(s.ci_high)}, ${s.n} games]`
  return (
    `An association in your games${heroName ? ` on ${heroName}` : ', all heroes together'}: ` +
    `you won ${side(c.met)} with “${c.label}” and ${side(c.not_met)} without` +
    `${c.tier === 'leaning' ? ' (a possible split, not a clear one)' : ''}.` +
    (comparing ? ' Its field is your selected rank range.' : '')
  )
}

function CardFrame({ linkTo, children }: { linkTo?: To; children: ReactNode }) {
  if (linkTo === undefined) return <div className="focus-card">{children}</div>
  return (
    <Link className="focus-card" to={linkTo}>
      {children}
    </Link>
  )
}
