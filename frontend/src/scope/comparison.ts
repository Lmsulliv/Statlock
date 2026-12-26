import { useScopeComparison } from '../api/queries'
import type { ComparisonReason, ScopeComparison } from '../api/types'
import { fmtDay } from '../format'
import type { Scope } from './useScope'

// Who the population baselines describe, in words (presentation-spec,
// "Comparison group"). The server picks the bracket; this only names it.

export const NO_GROUP: Record<ComparisonReason, string> = {
  top_bracket: "You're already in the top bracket, so there is no bracket above to compare with.",
  no_rank:
    'No current rank is known for this account, so there is no bracket above to compare with.',
  street_brawl: 'Street Brawl has no ranks, so there is no bracket above to compare with.',
}

export interface BaselineGroup {
  // The bracket's name for a column header or sentence; undefined at the default
  // setting, where each table keeps its own wording.
  name: string | undefined
  // Why there is nothing to compare with, or null.
  unavailable: string | null
}

export function useBaselineGroup(scope: Scope): BaselineGroup {
  const comparison = useScopeComparison(scope).data
  if (scope.compareTo === null) return { name: undefined, unavailable: null }
  return {
    name: comparison?.bracket?.name ?? 'Bracket above',
    unavailable: comparison?.reason ? NO_GROUP[comparison.reason] : null,
  }
}

// The comparison half of the printed scope: "vs Mystic (one bracket above Sentinel)".
export function comparisonLabel(scope: Scope, comparison?: ScopeComparison): string {
  if (scope.compareTo === null) return 'vs same rank range'
  if (comparison?.reason) return 'no comparison'
  if (!comparison?.bracket) return 'vs one bracket above my rank'
  const mine = comparison.current_rank?.name ?? 'my rank'
  return `vs ${comparison.bracket.name} (one bracket above ${mine})`
}

// The line under the scope: why there is no comparison, or how much local data
// the group rests on and how old it is. null at the default setting.
export function comparisonNote(comparison?: ScopeComparison): string | null {
  if (!comparison) return null
  if (comparison.reason) return NO_GROUP[comparison.reason]
  if (!comparison.bracket) return null
  const { name } = comparison.bracket
  const uses = 'Performance and Deaths compare with these; Matchups and Items use deadlock-api totals.'
  if (!comparison.local_games || !comparison.local_newest_match_at)
    return (
      `No ${name} games are recorded here at this scope, so Performance and Deaths ` +
      'have nothing to compare with. Matchups and Items use deadlock-api totals.'
    )
  const oldName = comparison.local_bracket_name
    ? `, when this bracket was called ${comparison.local_bracket_name}`
    : ''
  return (
    `${comparison.local_games.toLocaleString()} ${name} games recorded here, ` +
    `the newest from ${fmtDay(comparison.local_newest_match_at)}${oldName}. ${uses}`
  )
}
