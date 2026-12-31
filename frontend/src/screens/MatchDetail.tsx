import { Link, useLocation, useParams } from 'react-router-dom'
import { isNotFound } from '../api/client'
import { useMatchDetail } from '../api/queries'
import type {
  AbilityLevelUp,
  DeathEvent,
  KillTrade,
  MatchDetail as MatchDetailData,
  MatchDetailPlayer,
  MatchPurchase,
} from '../api/types'
import { EmptyState } from '../components/EmptyState'
import { HeroIcon } from '../components/HeroIcon'
import { ItemLink } from '../components/ItemLink'
import { QueryBoundary } from '../components/QueryBoundary'
import { SectionNav, type SectionNavItem } from '../components/SectionNav'
import { fmtClock, gameModeLabel, parseId } from '../format'
import { useHref } from '../player/PlayerContext'
import { useScope } from '../scope/useScope'

const fmtDateTime = (iso: string) => {
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString()
}

export function MatchDetail() {
  const { matchId } = useParams()
  const id = parseId(matchId)
  const { scope } = useScope()
  const { search } = useLocation()
  const href = useHref()
  // Pass the scoped account so "you" matches the Overview the click came from.
  const detail = useMatchDetail(id, scope.accountId)

  return (
    <section>
      {/* Carry `search` so returning to Overview keeps the active scope. */}
      <Link to={{ pathname: href('/'), search }} className="back-link">
        ← Back to Overview
      </Link>
      <h1 className="screen-title">Match detail</h1>
      {Number.isNaN(id) || isNotFound(detail.error) ? (
        <EmptyState title="Match not found">
          <p>No match with this id is known here.</p>
        </EmptyState>
      ) : (
        <QueryBoundary query={detail}>{(data) => <MatchBody data={data} />}</QueryBoundary>
      )}
    </section>
  )
}

function MatchBody({ data }: { data: MatchDetailData }) {
  const you = data.players.find((p) => p.is_you) ?? null
  const team0 = data.players.filter((p) => p.team === 0)
  const team1 = data.players.filter((p) => p.team === 1)
  // Team names (Amber/Sapphire) are an unverified open question in api-findings,
  // so label relative to you when we can, and fall back to the raw team number.
  const label = (team: number) =>
    you ? (you.team === team ? 'Your team' : 'Enemy') : `Team ${team}`

  return (
    <div className="match-detail">
      <section className="card match-head">
        <span className="mode-tag">{gameModeLabel(data.game_mode)}</span>
        {you && (
          <span className={`result ${you.won ? 'result-win' : 'result-loss'}`}>
            {you.won ? 'Win' : 'Loss'}
          </span>
        )}
        <span className="muted">{fmtClock(data.duration_s)}</span>
        <span className="muted">{fmtDateTime(data.start_time)}</span>
      </section>

      <div className="sectionnav-layout">
        <div className="sectionnav-content">
          {/* Kill trades leads: it's the headline "how did the fights go"
              read, so it sits directly under the match header. */}
          <section id="kill-trades" className="card anchor-section">
            <h2 className="card-title">Kill trades</h2>
            <KillTrades trades={data.trades} />
          </section>

          <div id="teams" className="team-cols anchor-section">
            <RosterColumn title={label(0)} players={team0} />
            <RosterColumn title={label(1)} players={team1} />
          </div>

          <section id="purchases" className="card anchor-section">
            <h2 className="card-title">Your purchases</h2>
            <Purchases purchases={data.purchases} />
          </section>

          <section id="abilities" className="card anchor-section">
            <h2 className="card-title">Ability order</h2>
            <AbilityOrder abilities={data.abilities} />
          </section>

          <section id="timeline" className="card anchor-section">
            <h2 className="card-title">Kill / death timeline</h2>
            <Timeline deaths={data.deaths} />
          </section>
        </div>

        <SectionNav sections={MATCH_SECTIONS} />
      </div>
    </div>
  )
}

const MATCH_SECTIONS: SectionNavItem[] = [
  { id: 'kill-trades', title: 'Kill trades' },
  { id: 'teams', title: 'Teams' },
  { id: 'purchases', title: 'Your purchases' },
  { id: 'abilities', title: 'Ability order' },
  { id: 'timeline', title: 'Kill / death timeline' },
]

function RosterColumn({ title, players }: { title: string; players: MatchDetailPlayer[] }) {
  return (
    <section className="card">
      <h2 className="card-title">{title}</h2>
      <div className="roster">
        {players.map((p) => (
          <PlayerRow key={p.player_slot} p={p} />
        ))}
      </div>
    </section>
  )
}

function PlayerRow({ p }: { p: MatchDetailPlayer }) {
  return (
    <div className={`player-row${p.is_you ? ' you' : ''}`}>
      <span className="enemy-cell">
        <HeroIcon name={p.hero_name} url={p.image_url} />
        <span>
          {p.hero_name}
          {p.is_you && <span className="you-tag"> (you)</span>}
          {p.account_id !== 0 && (
            <span className="muted player-name-sub">{p.display_name}</span>
          )}
        </span>
      </span>
      <span className="player-kda">
        {p.kills ?? '—'}/{p.deaths ?? '—'}/{p.assists ?? '—'}
      </span>
      <span className="player-souls">{p.net_worth?.toLocaleString() ?? '—'}</span>
      <span className="muted player-lane">{p.lane != null ? `Lane ${p.lane}` : '—'}</span>
    </div>
  )
}

function Purchases({ purchases }: { purchases: MatchPurchase[] }) {
  if (purchases.length === 0) {
    return <p className="muted">No purchases recorded for this account in this match.</p>
  }
  return (
    <ul className="purchase-list">
      {purchases.map((b) => (
        <li key={b.item_id} className="purchase">
          <ItemLink
            itemId={b.item_id}
            name={b.item_name}
            url={b.item_image_url}
            className="purchase-name"
          />
          <span className="muted purchase-time">
            {fmtClock(b.purchase_time_s)}
            {b.sold_time_s > 0 && ' · sold'}
          </span>
        </li>
      ))}
    </ul>
  )
}

// The perspective player's ability level-up order, one row per point spent, in
// game order. Descriptive only — a factual record of what you leveled and when,
// with no verdict and no comparison (the hero page has one). Renders nothing broken
// for matches with no ability data (old/summary-only matches, or another account).
function AbilityOrder({ abilities }: { abilities: AbilityLevelUp[] }) {
  if (abilities.length === 0) {
    return <p className="muted">No ability data recorded for this account in this match.</p>
  }
  return (
    <ol className="ability-order">
      {abilities.map((a) => (
        <li key={a.point_number} className="ability-point">
          <span className="ability-pip" aria-label={`Point ${a.point_number}`}>
            {a.point_number}
          </span>
          <HeroIcon name={a.ability_name} url={a.image_url} />
          <span className="ability-name">{a.ability_name}</span>
          {a.ability_type && <span className="muted ability-slot">{a.ability_type}</span>}
          <span className="muted ability-time">{fmtClock(a.game_time_s)}</span>
        </li>
      ))}
    </ol>
  )
}

// Per-opponent kill trades vs the perspective account: their kills on you and
// your kills on them, both raw counts. No verdict — a kill-trade verdict needs a
// baseline and would live in stats/, not the view. Enemy team only. Each row
// shows the resolved player name when the opponent is a real account; anonymized
// opponents share account_id 0 (indistinguishable by id), so they stay hero-only.
function KillTrades({ trades }: { trades: KillTrade[] }) {
  // The backend emits a row per enemy even with zero kills (and [] when the
  // perspective didn't play this match), so detect "no kill events" explicitly.
  const hasEvents = trades.some(
    (t) => t.kills_by_them_on_you > 0 || t.kills_by_you_on_them > 0,
  )
  if (trades.length === 0 || !hasEvents) {
    return <EmptyState title="No kill events recorded for this match." />
  }
  return (
    <div className="roster">
      <div className="trade-row trade-head">
        <span className="muted">Enemy</span>
        <span className="muted">They killed you</span>
        <span className="muted">You killed them</span>
      </div>
      {trades.map((t) => (
        <div key={t.player_slot} className="trade-row">
          <span className="enemy-cell">
            <HeroIcon name={t.hero_name} url={t.image_url} />
            <span>
              {t.hero_name}
              {t.account_id !== 0 && (
                <span className="muted player-name-sub">{t.display_name}</span>
              )}
            </span>
          </span>
          <span className="player-kda">{t.kills_by_them_on_you}</span>
          <span className="player-kda">{t.kills_by_you_on_them}</span>
        </div>
      ))}
    </div>
  )
}

function Timeline({ deaths }: { deaths: DeathEvent[] }) {
  if (deaths.length === 0) {
    return <p className="muted">No kill/death events recorded for this match.</p>
  }
  return (
    <ol className="timeline">
      {deaths.map((d, i) => {
        const mine = d.killer_is_you || d.victim_is_you
        return (
          <li
            key={`${d.victim_slot}-${d.game_time_s}-${i}`}
            className={`timeline-row${mine ? ' timeline-you' : ''}`}
          >
            <span className="muted timeline-time">{fmtClock(d.game_time_s)}</span>
            <span className="timeline-actor">
              {d.killer_hero_name ? (
                <>
                  <HeroIcon name={d.killer_hero_name} url={d.killer_image_url} />
                  {d.killer_hero_name}
                  {d.killer_is_you && <span className="you-tag"> (you)</span>}
                </>
              ) : (
                <span className="muted">Environment</span>
              )}
            </span>
            <span className="timeline-arrow" aria-label="killed">
              →
            </span>
            <span className="timeline-actor">
              <HeroIcon name={d.victim_hero_name} url={d.victim_image_url} />
              {d.victim_hero_name}
              {d.victim_is_you && <span className="you-tag"> (you)</span>}
            </span>
          </li>
        )
      })}
    </ol>
  )
}
