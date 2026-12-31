// Games on heroes that nobody else played at this scope have nothing to be compared with, so
// the server leaves them out of both sides. This says so wherever that happened.
export function LeftOutNote({ games }: { games: number | undefined }) {
  if (!games) return null
  return (
    <p className="muted digest-note">
      {games === 1 ? '1 game is' : `${games.toLocaleString()} games are`} left out, on heroes that
      nobody else played at this scope.
    </p>
  )
}

// The most any of these metrics left out: each has its own sample.
export const mostLeftOut = (metrics: { left_out_games?: number }[]) =>
  Math.max(0, ...metrics.map((m) => m.left_out_games ?? 0))
