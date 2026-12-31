import type { ReactNode } from 'react'
import { isNotFound, isProfileUnavailable } from '../api/client'
import { usePlayerProfile } from '../api/queries'
import { DemoProfileLink } from '../components/DemoProfileLink'
import { EmptyState } from '../components/EmptyState'
import { QueryError } from '../components/QueryBoundary'
import { usePlayerPin } from './PlayerContext'
import { ProfileHeader } from './ProfileHeader'

// Wraps the screens on a public /player/:accountId view. It resolves the pinned
// account's public profile and gates on it: an account we hold no data for (or a
// non-numeric path) gets a friendly "not tracked here" page instead of empty
// screens; a private account gets a neutral "isn't available" page; a real
// account gets its profile header above the normal screens.
//
// `publicContent` is for a page that is partly not about the account (the item page):
// it renders under the notice, which stays exactly as it is.
export function PlayerGate({
  children,
  publicContent,
}: {
  children: ReactNode
  publicContent?: ReactNode
}) {
  const pin = usePlayerPin()
  const accountId = pin?.accountId ?? NaN
  const profile = usePlayerProfile(accountId)
  const validId = Number.isFinite(accountId)

  // A private profile's 404 gets its own page; any other 404, or a non-numeric
  // path, resolves to "not tracked". Another error says nothing about the account,
  // so it is shown as an error. While a valid id is still
  // loading, hold the screens back so we never flash empty tabs.
  if (validId && profile.isError && isProfileUnavailable(profile.error)) {
    return (
      <>
        <Unavailable />
        {publicContent}
      </>
    )
  }
  const notTracked = (
    <>
      <NotTracked />
      {publicContent}
    </>
  )
  if (!validId || isNotFound(profile.error)) return notTracked
  if (profile.isLoadingError) {
    return <QueryError error={profile.error} retry={() => void profile.refetch()} />
  }
  if (profile.isPending) return <div className="state-msg">Loading profile…</div>
  if (!profile.data.has_data) return notTracked

  return (
    <>
      <ProfileHeader profile={profile.data} />
      {children}
    </>
  )
}

// Shown for a private profile. Deliberately says nothing about the account:
// no name, rank or counts, and not even which of "private" or "nothing here"
// applies, so the page never confirms what data we hold.
function Unavailable() {
  return (
    <EmptyState title="This profile isn’t available.">
      <p>It may be private, or there may be nothing to show here.</p>
      <DemoProfileLink />
    </EmptyState>
  )
}

function NotTracked() {
  return (
    <EmptyState title="This account isn’t tracked here.">
      <p>
        Once this player’s matches are ingested, this page shows their rank over
        time, hero records, laning and performance trends, and death patterns —
        all with honest confidence intervals.
      </p>
      <DemoProfileLink />
    </EmptyState>
  )
}
