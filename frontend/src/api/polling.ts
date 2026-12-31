import { useRef } from 'react'

const MINUTE_MS = 60_000

// How long a poll goes on without the answer changing. A stopped worker or a failing
// endpoint must not be asked forever; a new answer starts the clock again.
export const POLL_LIMIT_MS = 10 * MINUTE_MS

// A `refetchInterval` for TanStack Query. `interval` says how long to wait after the
// answer it is given, or false for no more asking. Query keeps the same object while
// the answer is unchanged, so comparing references is enough.
export function useBoundedPoll<T>(
  interval: (data: T | undefined) => number | false,
  limitMs = POLL_LIMIT_MS,
) {
  const answer = useRef<{ data: T | undefined; since: number } | null>(null)
  return (query: { state: { data: T | undefined } }): number | false => {
    const { data } = query.state
    if (answer.current === null || answer.current.data !== data) {
      answer.current = { data, since: Date.now() }
    }
    return Date.now() - answer.current.since < limitMs ? interval(data) : false
  }
}
