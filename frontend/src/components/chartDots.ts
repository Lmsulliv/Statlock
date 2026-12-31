export const MAX_DOTS = 60

// Which points of a line chart get a dot. A long series has more matches than pixels, and
// the line already shows them, so it gets evenly spaced dots plus the latest point.
// `isAlone` marks points no line passes through, which would vanish without their dot.
export function dotIndexes(count: number, isAlone: (index: number) => boolean): number[] {
  const step = Math.ceil(count / MAX_DOTS)
  return Array.from({ length: count }, (_, i) => i).filter(
    (i) => i % step === 0 || i === count - 1 || isAlone(i),
  )
}
