import type { HabitEntry, ImprovementEntry } from '../api/types'
import { fmtNum, fmtPct } from '../format'

// The words an improvement-digest entry is described in, shared by the full lists
// and the summary so the two can't drift.

type DigestEntry = ImprovementEntry | HabitEntry

// "Against Haze", "With Soul Shredder", "Denies on Infernus" — the entry's kind
// picks the wording; every name in it is one the server chose. Only the summary's
// items name their hero.
export function lead(e: DigestEntry): string {
  if (e.kind === 'habit') return `${e.label} on ${e.hero_name}`
  if (e.kind === 'matchup') return `Against ${e.subject}`
  return `With ${e.subject}${e.hero_name ? ` on ${e.hero_name}` : ''}`
}

// "vs Mystic 55% (500 games)": the baseline is never named without its sample.
export function versus(e: DigestEntry, baselineName?: string): string {
  if (e.kind === 'habit')
    return (
      `vs ${fmtNum(e.baseline_mean)} for ${baselineName ?? 'other'} ${e.hero_name} players` +
      ` (${e.baseline_games.toLocaleString()} games)`
    )
  // An item's baseline already allows for how good the player is at the hero.
  if (e.kind === 'item')
    return (
      `vs ${fmtPct(e.global_rate)} expected${baselineName ? ` next to ${baselineName} players` : ''}` +
      ` (${e.global_matches.toLocaleString()} games)`
    )
  return `vs ${baselineName ?? 'a global'} ${fmtPct(e.global_rate)} (${e.global_matches.toLocaleString()} games)`
}

// Each kind carries its own art field; HeroIcon falls back to the initial when
// the URL is null, so the same icon component serves heroes and items.
export function iconUrl(e: DigestEntry): string | null {
  if (e.kind === 'habit') return e.hero_image_url
  return (e.kind === 'matchup' ? e.enemy_hero_image_url : e.item_image_url) ?? null
}
