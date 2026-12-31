import type {
  BaselineEra,
  Era,
  PlayedHero,
  Rank,
  RankName,
  ScopeComparison,
  ScopeWindow,
  TrackedAccount,
} from '../api/types'
import { fmtDayRange } from '../format'
import { comparisonLabel } from './comparison'
import { rankSpanName } from './rankName'
import { DATE_WINDOWS, FULL_BADGE_MAX, FULL_BADGE_MIN, type DateWindow, type Scope } from './useScope'

// What the open screen does with the scope, where screens differ.
export interface ScreenScope {
  // The hero it shows when none is selected (the Heroes tab opens on one).
  shownHero?: string
  // Whether Min games filters anything here.
  usesMinGames?: boolean
}

// The active scope, written out in words. Presentation rule 4: scope is always
// printed next to the numbers it produced, because a stat without its scope is
// how misreadings happen.
export function scopeLabel(
  scope: Scope,
  eras: Era[],
  heroes: PlayedHero[],
  ranks: Rank[],
  accounts: TrackedAccount[],
  window?: ScopeWindow, // undefined until the server has resolved the dates
  comparison?: ScopeComparison, // likewise, until it has resolved the bracket
  screen: ScreenScope = {},
): string {
  const parts: string[] = []

  // accountId === null means the self account (the server's default). Otherwise
  // name the chosen account, falling back to its id until display names exist.
  const account =
    scope.accountId === null
      ? accounts.find((a) => a.is_self)
      : accounts.find((a) => a.account_id === scope.accountId)
  if (scope.accountId === null) {
    parts.push(account?.display_name ?? 'Self account')
  } else {
    parts.push(account?.display_name ?? `Account ${scope.accountId}`)
  }

  if (scope.heroId === null) {
    parts.push(screen.shownHero ? `as ${screen.shownHero} (most played)` : 'all my heroes')
  } else {
    const hero = heroes.find((h) => h.hero_id === scope.heroId)
    parts.push(`as ${hero?.name ?? `Hero ${scope.heroId}`}`)
  }

  if (scope.eraIds.length === 0) {
    parts.push('All eras')
  } else {
    // The span is rendered by its endpoints. eras is started_at-ordered, so the
    // window's bounds are the min/max index among the selected era ids.
    const idxs = scope.eraIds
      .map((id) => eras.findIndex((e) => e.era_id === id))
      .filter((i) => i >= 0)
    const startLabel = eras[Math.min(...idxs)]?.label ?? 'era'
    const endLabel = eras[Math.max(...idxs)]?.label ?? 'era'
    parts.push(startLabel === endLabel ? startLabel : `${startLabel} to ${endLabel}`)
  }

  if (scope.dateWindow !== null) parts.push(windowLabel(scope.dateWindow, window))

  const fullRange = scope.badgeMin <= FULL_BADGE_MIN && scope.badgeMax >= FULL_BADGE_MAX
  if (fullRange) {
    parts.push('All ranks')
  } else {
    const rankAt = (badge: number): RankName =>
      ranks.find((r) => r.tier === Math.floor(badge / 10)) ??
      { name: `badge ${badge}`, earlier_name: null, renamed_at: null }
    parts.push(rankSpanName(rankAt(scope.badgeMin), rankAt(scope.badgeMax), '–'))
  }

  parts.push(comparisonLabel(scope, comparison))

  parts.push(scope.inLane ? 'in-lane (same-lane baseline)' : 'overall')
  if (screen.usesMinGames) parts.push(`min ${scope.minGames} games`)
  parts.push(scope.gameMode === '4' ? 'Street Brawl' : 'Normal')

  return parts.join(' · ')
}

// The preset plus what it resolved to: "Last 30 days (Nov 23 to Dec 23, 2026)",
// or why it filters nothing. Just the name while the dates are still loading.
function windowLabel(preset: DateWindow, window?: ScopeWindow): string {
  const name = DATE_WINDOWS[preset]
  if (!window) return name
  if (window.reason === 'no_break')
    return `${name} (no break of ${window.gap_days}+ days found, showing all dates)`
  if (window.reason === 'untracked')
    return `${name} (this account's match history isn't tracked, showing all dates)`
  if (window.date_from === null) return name
  return `${name} (${fmtDayRange(window.date_from, window.date_to)})`
}

// Which dates the global baselines cover: whole eras, so wider than the window
// itself (presentation-spec, "Date window"). null when no window is filtering,
// because the era part of the label already says it.
export function baselineLabel(window?: ScopeWindow): string | null {
  if (!window || window.date_from === null) return null
  if (window.baseline_all_time) return 'Global baselines cover all time.'
  if (window.baseline_eras.length === 0)
    return "The selected eras and dates don't overlap, so no games match this scope."
  return `Global baselines cover whole eras: ${eraSpans(window.baseline_eras).join(', ')}.`
}

// Consecutive eras print as one span; a selection that skips an era prints apart.
function eraSpans(eras: BaselineEra[]): string[] {
  const spans: { first: BaselineEra; last: BaselineEra }[] = []
  for (const era of eras) {
    const current = spans[spans.length - 1]
    if (current && current.last.ended_at === era.started_at) current.last = era
    else spans.push({ first: era, last: era })
  }
  return spans.map(({ first, last }) => {
    const names = first === last ? first.label : `${first.label} to ${last.label}`
    return `${names} (${fmtDayRange(first.started_at, last.ended_at)})`
  })
}
