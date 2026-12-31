import { useState } from 'react'
import {
  useAccounts,
  useEffectiveAccountId,
  useEras,
  usePlayedHeroes,
  usePlayerProfile,
  useRanks,
  useScopeComparison,
  useScopeWindow,
} from '../api/queries'
import { useRefreshOnNewData } from '../api/useRefreshOnNewData'
import type { Era, PlayedHero, Rank, TrackedAccount } from '../api/types'
import { CoverageLine } from '../components/CoverageLine'
import { SyncedLine } from '../components/SyncedLine'
import { HeroIcon } from '../components/HeroIcon'
import { NumberField } from '../components/NumberField'
import { RankRange } from '../components/RankRange'
import { usePlayerPin } from '../player/PlayerContext'
import { comparisonNote } from './comparison'
import { baselineLabel, scopeLabel } from './scopeLabel'
import { useScreenScope } from './useScreenScope'
import { COMPARE_TO, DATE_WINDOWS, parseCompareTo, parseDateWindow, useScope } from './useScope'

export function ScopeBar() {
  const { scope, update } = useScope()
  const pin = usePlayerPin()
  useRefreshOnNewData(useEffectiveAccountId(scope))
  const screen = useScreenScope(scope)
  const [open, setOpen] = useState(false)
  const eras = useEras()
  const heroesQuery = usePlayedHeroes(scope)
  const ranksQuery = useRanks(scope)
  const accountsQuery = useAccounts()
  const dateWindow = useScopeWindow(scope).data
  const baselineNote = scope.dateWindow === null ? null : baselineLabel(dateWindow)
  const comparison = useScopeComparison(scope).data
  const groupNote = scope.compareTo === null ? null : comparisonNote(comparison)
  // On a public profile the pinned account isn't in the viewer's account list, so
  // synthesize an entry from the (cached) profile name for the scope label.
  const profile = usePlayerProfile(pin?.accountId ?? NaN)
  const eraList: Era[] = eras.data?.eras ?? []
  const heroList: PlayedHero[] = heroesQuery.data ?? []
  const rankList: Rank[] = ranksQuery.data ?? []
  const fetchedAccounts: TrackedAccount[] = accountsQuery.data ?? []
  const accountList: TrackedAccount[] =
    pin && profile.data
      ? [{ account_id: pin.accountId, display_name: profile.data.display_name, is_self: false }]
      : fetchedAccounts
  // Native <option>s can't hold an <img>, so the icon shows the *selected* hero
  // beside the dropdown rather than one per row.
  const selectedHero = heroList.find((h) => h.hero_id === scope.heroId)
  // accountId === null means "the self account" (the server default), so the
  // dropdown shows the self account selected until another is chosen.
  const selfAccount = accountList.find((a) => a.is_self)
  const selectedAccountId = scope.accountId ?? selfAccount?.account_id ?? ''

  // The era span is two dropdowns (Start/End) over the same started_at-ordered
  // list. We work in list indices because a contiguous span is naturally an
  // index range; the empty-eraIds default maps to the full window.
  const lastIdx = eraList.length - 1
  const selectedIdxs = scope.eraIds
    .map((id) => eraList.findIndex((e) => e.era_id === id))
    .filter((i) => i >= 0)
  const startIdx = scope.eraIds.length === 0 ? 0 : Math.min(...selectedIdxs)
  const endIdx = scope.eraIds.length === 0 ? lastIdx : Math.max(...selectedIdxs)

  // The whole timeline (earliest..latest) collapses to [] so the backend uses
  // the all-time baseline snapshot, keeping the default identical to "All eras".
  const setSpan = (s: number, e: number) => {
    if (eraList.length === 0) return
    if (s === 0 && e === lastIdx) {
      update({ eraIds: [] })
    } else {
      update({ eraIds: eraList.slice(s, e + 1).map((era) => era.era_id) })
    }
  }

  return (
    <div className={open ? 'scope-bar open' : 'scope-bar'}>
      {/* On a phone the controls would fill the first screen, so there they stay folded
          behind this button and the printed scope says what is set. CSS shows the button
          only at that width; wider screens always show the controls. */}
      <button
        type="button"
        className="btn scope-toggle"
        aria-expanded={open}
        aria-controls="scope-controls"
        onClick={() => setOpen((o) => !o)}
      >
        Change scope
      </button>
      <div className="scope-controls" id="scope-controls">
        {/* The account switcher is a management affordance; on a public /player
            profile the account is fixed by the URL, so the picker stays hidden
            (the other filters remain usable). */}
        {!pin && (
          <div className="scope-control">
            <label className="scope-label" htmlFor="scope-account">Account</label>
            <select
              id="scope-account"
              className="select-input"
              value={selectedAccountId}
              onChange={(e) => {
                const id = Number(e.target.value)
                // Picking the self account resets accountId to null so it stays out
                // of the URL (the default); any other account is set explicitly.
                update({
                  accountId: selfAccount && id === selfAccount.account_id ? null : id,
                })
              }}
            >
              {accountList.map((a) => (
                <option key={a.account_id} value={a.account_id}>
                  {a.display_name ?? `Account ${a.account_id}`}
                  {a.is_self ? ' (you)' : ''}
                </option>
              ))}
            </select>
          </div>
        )}

        <div className="scope-control">
          <label className="scope-label" htmlFor="scope-hero">My hero</label>
          <div className="hero-select">
            {selectedHero && (
              <HeroIcon name={selectedHero.name} url={selectedHero.image_url} />
            )}
            <select
              id="scope-hero"
              className="select-input"
              value={scope.heroId ?? ''}
              onChange={(e) =>
                update({ heroId: e.target.value === '' ? null : Number(e.target.value) })
              }
            >
              <option value="">All my heroes</option>
              {/* From a link: a hero this account has no games on. */}
              {scope.heroId !== null && !selectedHero && (
                <option value={scope.heroId}>{`Hero ${scope.heroId}`}</option>
              )}
              {heroList.map((h) => (
                <option key={h.hero_id} value={h.hero_id}>
                  {h.name}
                </option>
              ))}
            </select>
          </div>
        </div>

        <div className="scope-control">
          <label className="scope-label" htmlFor="scope-era-start">Start era</label>
          <select
            id="scope-era-start"
            className="select-input"
            value={startIdx}
            // Clamp so start never lands after end (drag end forward if needed).
            onChange={(e) => setSpan(Number(e.target.value), Math.max(Number(e.target.value), endIdx))}
          >
            {eraList.map((era, i) => (
              <option key={era.era_id} value={i}>
                {era.label}
              </option>
            ))}
          </select>
        </div>

        <div className="scope-control">
          <label className="scope-label" htmlFor="scope-era-end">End era</label>
          <select
            id="scope-era-end"
            className="select-input"
            value={endIdx}
            // Clamp so end never lands before start (drag start back if needed).
            onChange={(e) => setSpan(Math.min(startIdx, Number(e.target.value)), Number(e.target.value))}
          >
            {eraList.map((era, i) => (
              <option key={era.era_id} value={i}>
                {era.label}
              </option>
            ))}
          </select>
        </div>

        <div className="scope-control">
          <label className="scope-label" htmlFor="scope-dates">Dates</label>
          <select
            id="scope-dates"
            className="select-input"
            value={scope.dateWindow ?? ''}
            onChange={(e) => update({ dateWindow: parseDateWindow(e.target.value) })}
          >
            <option value="">Any time</option>
            {Object.entries(DATE_WINDOWS).map(([preset, label]) => (
              <option key={preset} value={preset}>
                {label}
              </option>
            ))}
          </select>
        </div>

        <div className="scope-control">
          <span className="scope-label">Rank range</span>
          <RankRange
            ranks={rankList}
            badgeMin={scope.badgeMin}
            badgeMax={scope.badgeMax}
            onChange={(badgeMin, badgeMax) => update({ badgeMin, badgeMax })}
          />
        </div>

        <div className="scope-control">
          <label className="scope-label" htmlFor="scope-compare">Compare against</label>
          <select
            id="scope-compare"
            className="select-input"
            value={scope.compareTo ?? ''}
            onChange={(e) => update({ compareTo: parseCompareTo(e.target.value) })}
          >
            <option value="">Same rank range</option>
            {Object.entries(COMPARE_TO).map(([setting, label]) => (
              <option key={setting} value={setting}>
                {label}
              </option>
            ))}
          </select>
        </div>

        <div className="scope-control">
          <span className="scope-label">Lane</span>
          <div className="toggle" role="group" aria-label="Lane view">
            <button
              type="button"
              aria-pressed={!scope.inLane}
              className={scope.inLane ? 'toggle-opt' : 'toggle-opt active'}
              onClick={() => update({ inLane: false })}
            >
              Overall
            </button>
            <button
              type="button"
              aria-pressed={scope.inLane}
              className={scope.inLane ? 'toggle-opt active' : 'toggle-opt'}
              onClick={() => update({ inLane: true })}
            >
              In-lane
            </button>
          </div>
        </div>

        {/* Only on the screens where it filters something. */}
        {screen.usesMinGames && (
          <div className="scope-control">
            <label className="scope-label" htmlFor="scope-min-games">Min games</label>
            <NumberField
              id="scope-min-games"
              className="num-input"
              value={scope.minGames}
              min={1}
              onCommit={(minGames) => update({ minGames })}
            />
          </div>
        )}

        <div className="scope-control">
          <label className="scope-label" htmlFor="scope-mode">Mode</label>
          <select
            id="scope-mode"
            className="select-input"
            value={scope.gameMode}
            onChange={(e) => update({ gameMode: e.target.value })}
          >
            <option value="1">Normal</option>
            <option value="4">Street Brawl</option>
          </select>
        </div>
      </div>

      <div
        className="scope-active"
        title={
          'The exact scope these numbers describe' +
          (scope.dateWindow === null ? '' : '. Dates are UTC days.')
        }
      >
        {scopeLabel(scope, eraList, heroList, rankList, accountList, dateWindow, comparison, screen)}
      </div>
      {baselineNote && <div className="scope-note">{baselineNote}</div>}
      {groupNote && <div className="scope-note">{groupNote}</div>}
      {/* How complete the account's data is, beside the scope it qualifies. */}
      <CoverageLine />
      {/* When the account was last checked, plus the owner's Refresh. */}
      <SyncedLine />
      <div className="scope-note scope-lane-help">
        In-lane keeps only the enemies in your lane pairing and compares against
        the same-lane baseline; overall counts all five opponents.
      </div>
    </div>
  )
}
