import { Link } from 'react-router-dom'
import { useMe } from '../api/queries'
import { useHref } from '../player/PlayerContext'
import { EmptyState } from './EmptyState'

// Every address without a screen. The management pages also land here for someone who
// can't use them, and briefly while we don't know yet who is asking.
export function NotFound() {
  const me = useMe()
  const href = useHref()
  if (me.isPending) return <div className="state-msg">Loading…</div>
  return (
    <EmptyState title="Page not found">
      <p>There is no page at this address, or you need to log in to see it.</p>
      <p>
        <Link className="demo-link" to={href('/')}>
          Go to Overview
        </Link>
      </p>
    </EmptyState>
  )
}
