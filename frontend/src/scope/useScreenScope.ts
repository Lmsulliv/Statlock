import { useLocation } from 'react-router-dom'
import { useHeroRecords } from '../api/queries'
import { useBasePath } from '../player/PlayerContext'
import { mostPlayed } from '../screens/heroes/mostPlayed'
import type { ScreenScope } from './scopeLabel'
import { GAME_MODE_NORMAL, type Scope } from './useScope'

// Screens that show the improvement digest, the only thing Min games filters. Every
// table shows thin rows too, marked as such.
const DIGEST_SCREENS = ['/', '/improvement']

// How the open screen reads the scope, for the scope bar.
export function useScreenScope(scope: Scope): ScreenScope {
  const base = useBasePath()
  const path = useLocation().pathname.slice(base.length).replace(/\/+$/, '') || '/'
  // The same query as the Heroes tab itself, so this adds no request.
  const picksHero =
    path === '/heroes' && scope.heroId === null && scope.gameMode === GAME_MODE_NORMAL
  const records = useHeroRecords(scope, picksHero).data?.heroes ?? []
  return {
    shownHero: picksHero ? mostPlayed(records)?.hero_name : undefined,
    usesMinGames: DIGEST_SCREENS.includes(path) && scope.gameMode === GAME_MODE_NORMAL,
  }
}
