import { VERDICT_FLOOR } from './verdict'

// Which side of the baseline a number sits on, as a shape: color is kept for
// significance (presentation rule 2). It only reads the sign of the server's delta,
// and says nothing about good or bad. Like the delta beside it, it is held back
// below the stats floor, where the side is mostly chance.
export function DirectionMarker({ delta, games }: { delta: number | null; games: number }) {
  if (delta === null || games < VERDICT_FLOOR) return null
  const [shape, words] =
    delta > 0
      ? ['↑', 'above the baseline']
      : delta < 0
        ? ['↓', 'below the baseline']
        : ['=', 'level with the baseline']
  return (
    <span className="direction">
      <span aria-hidden="true">{shape}</span>
      <span className="sr-only">{words}</span>
    </span>
  )
}
