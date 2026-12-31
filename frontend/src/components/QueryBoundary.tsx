import type { ReactNode } from 'react'
import type { UseQueryResult } from '@tanstack/react-query'
import { ApiError, isProfileUnavailable } from '../api/client'
import { useCanManage } from '../api/useCanManage'

interface Props<T> {
  query: UseQueryResult<T>
  children: (data: T) => ReactNode
}

// A tiny wrapper that turns a TanStack query into one of three honest states: loading,
// what went wrong, or the data. A refresh that failed keeps the data it had; the next
// poll or visit tries again. Data from the previous
// scope is dimmed until the new answer replaces it. A private profile's 404 is its own state and wins over any
// data: the scope points at an account its owner has hidden, so say that plainly.
export function QueryBoundary<T>({ query, children }: Props<T>) {
  if (query.isError && isProfileUnavailable(query.error)) {
    return <div className="state-msg">This profile isn’t available.</div>
  }
  if (query.data !== undefined) {
    return (
      // Always the same element, so a table inside keeps its sorting while it updates.
      <div className="query-data" aria-busy={query.isPlaceholderData}>
        {children(query.data)}
      </div>
    )
  }
  if (query.isError) return <QueryError error={query.error} retry={() => void query.refetch()} />
  return <div className="state-msg">Loading…</div>
}

export function QueryError({ error, retry }: { error: Error; retry: () => void }) {
  const canManage = useCanManage()
  const status = error instanceof ApiError ? error.status : null
  // Asking again can't change a 4xx answer, apart from "slow down".
  const refused = status !== null && status >= 400 && status < 500 && status !== 429
  return (
    <div className="state-msg state-error">
      <p>{errorText(error)}</p>
      {!refused && (
        <button type="button" className="btn" onClick={retry}>
          Try again
        </button>
      )}
      {!refused && canManage && (
        <p className="muted">
          If this is your own server, check that <code>statlock serve</code> is running.
        </p>
      )}
    </div>
  )
}

// The server's own sentence where it sent one. A 422 carries details for developers only.
function errorText(error: Error): string {
  if (!(error instanceof ApiError)) return 'Couldn’t reach Statlock. Try again in a moment.'
  if (error.detail) return error.detail.replace(/[^.!?]$/, '$&.')
  if (error.status === 422) {
    return 'Some settings in this link aren’t valid. Change them in the scope bar.'
  }
  if (error.status < 500) return 'Statlock can’t show this page.'
  return 'Something went wrong on the server. Try again in a moment.'
}
