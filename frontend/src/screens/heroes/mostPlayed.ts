import type { HeroRecord } from '../../api/types'

// The hero the Heroes tab opens on when none is picked, so a user with data never sees
// an empty picker. A max over the server's game counts: presentation, not statistics.
export const mostPlayed = (heroes: HeroRecord[]): HeroRecord | undefined =>
  heroes.length === 0 ? undefined : heroes.reduce((a, b) => (b.games > a.games ? b : a))
