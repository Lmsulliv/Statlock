import { Outlet } from 'react-router-dom'
import { useMe } from '../api/queries'
import { usePlayerPin } from '../player/PlayerContext'
import { useScope } from '../scope/useScope'
import { DemoProfileLink } from './DemoProfileLink'
import { EmptyState } from './EmptyState'

// What a visitor who isn't logged in sees where their own stats would be: a way to
// look around, and a way to get their own.
export function SignedOutLanding() {
  return (
    <EmptyState title="See how you really play.">
      <p>
        Log in to see your rank over time, focus areas, most-played heroes, and recent
        matches, each with its sample size and an honest verdict.
      </p>
      <DemoProfileLink variant="button" />
      <p>
        <a className="demo-link" href="/api/auth/login">
          Log in with Steam
        </a>{' '}
        to track your own matches.
      </p>
    </EmptyState>
  )
}

// The layout route around every screen that is about an account. A signed-out visitor has none, unless
// the link they opened names one. Hiding the screen is presentation: without an account
// the API has nothing to send either.
export function NeedsAccount() {
  const me = useMe()
  const pin = usePlayerPin()
  const { scope } = useScope()
  const signedOut = me.data?.auth_enabled === true && !me.data.authenticated
  return signedOut && !pin && scope.accountId === null ? <SignedOutLanding /> : <Outlet />
}
