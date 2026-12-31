import { Link, useLocation } from 'react-router-dom'
import { useMatchupGames } from '../../api/queries'
import type { MatchupGame, MatchupRow } from '../../api/types'
import { QueryBoundary } from '../../components/QueryBoundary'
import { fmtClock, fmtMatchDay } from '../../format'
import { useHref } from '../../player/PlayerContext'
import type { Scope } from '../../scope/useScope'

// The games behind one matchup row on the hero page. The server applies the row's own
// scope (In-lane included), so this list is as long as the row's game count.
export function MatchupGames({ scope, row }: { scope: Scope; row: MatchupRow }) {
  const games = useMatchupGames(scope, row.enemy_hero_id)
  return (
    <QueryBoundary query={games}>
      {(list) => (
        <div className="matchup-games">
          <p className="muted matchup-games-note">
            {list.length} {list.length === 1 ? 'game' : 'games'} against {row.enemy_hero_name}
            {scope.inLane && ' in your lane'}, newest first.
          </p>
          <ul aria-label={`Games against ${row.enemy_hero_name}`}>
            {list.map((game) => (
              <GameLink key={game.match_id} game={game} />
            ))}
          </ul>
        </div>
      )}
    </QueryBoundary>
  )
}

function GameLink({ game }: { game: MatchupGame }) {
  const { search } = useLocation()
  const href = useHref()
  return (
    <li>
      <Link to={{ pathname: href(`/matches/${game.match_id}`), search }} className="matchup-game">
        <Result won={game.won} />
        <span title="Kills / deaths / assists">
          {[game.kills, game.deaths, game.assists].map((n) => n ?? '—').join('/')}
        </span>
        <span className="muted">{fmtClock(game.duration_s)}</span>
        <span className="muted">{fmtMatchDay(game.start_time)}</span>
      </Link>
    </li>
  )
}

// Color marks a literal game result here, as in Overview's match list, not a verdict.
function Result({ won }: { won: boolean | null }) {
  if (won === null) return <span className="result">—</span>
  return (
    <span className={won ? 'result result-win' : 'result result-loss'}>{won ? 'Win' : 'Loss'}</span>
  )
}
