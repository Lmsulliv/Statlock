import { useEffect, useState } from 'react'
import { serverDetail } from '../api/client'
import {
  useAccountCoverage,
  useAccounts,
  useEffectiveAccountId,
  useRequestRefresh,
} from '../api/queries'
import { useCanManage } from '../api/useCanManage'
import { useScope } from '../scope/useScope'

// "When did this account last get checked for new matches?" — the line beside
// the coverage line, on every tab and on the read-only /player route. It reads
// the same side-effect-free coverage response (last_synced_at,
// discovery_requested). The signed-in owner also gets a Refresh button, which
// files a request for the worker; the server enforces both the owner gate and
// the cooldown, and its plain-words refusal is shown as-is.
export function SyncedLine() {
  const { scope } = useScope()
  const accountId = useEffectiveAccountId(scope)
  const coverage = useAccountCoverage(accountId)
  const isOwner = useIsAccountOwner(accountId)
  const data = coverage.data
  // Untracked: the coverage line already says this history isn't tracked here.
  if (!data || !data.tracked || accountId === null) return null

  // null (never synced) is unknown, never a time (presentation rule: unknown is
  // null, not zero). Its first import is immediate, so there's nothing to refresh.
  if (data.last_synced_at == null) {
    return <div className="scope-synced">Not synced yet: first import pending</div>
  }
  return (
    <div className="scope-synced">
      <LastSynced iso={data.last_synced_at} />
      {isOwner && (
        <RefreshControl accountId={accountId} queued={data.discovery_requested} />
      )}
    </div>
  )
}

// The owner of the scoped account: a viewer who can manage (logged in, never
// under a /player pin) AND has this account in their own accounts list. A
// convenience gate only — the API refuses non-owners on its own.
function useIsAccountOwner(accountId: number | null): boolean {
  const canManage = useCanManage()
  const accounts = useAccounts()
  if (!canManage || accountId === null) return false
  return accounts.data?.some((a) => a.account_id === accountId) ?? false
}

// Re-render once a minute so "12 minutes ago" keeps counting without a refetch.
function useNow(intervalMs = 60_000): number {
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), intervalMs)
    return () => clearInterval(id)
  }, [intervalMs])
  return now
}

function LastSynced({ iso }: { iso: string }) {
  const now = useNow()
  const at = new Date(iso)
  if (Number.isNaN(at.getTime())) return <span>Last synced {iso}</span>
  return (
    <time dateTime={iso} title={at.toLocaleString()}>
      {lastSyncedText(at.getTime(), now)}
    </time>
  )
}

const relative = new Intl.RelativeTimeFormat('en', { numeric: 'always' })

// "Last synced just now" / "12 minutes ago" / "3 hours ago" / "2 days ago".
// Floors each unit (how long it has been). A future timestamp (clock skew between
// the worker and this browser) reads as just now rather than "in 2 minutes".
export function lastSyncedText(syncedMs: number, nowMs: number): string {
  const seconds = Math.max(0, (nowMs - syncedMs) / 1000)
  if (seconds < 60) return 'Last synced just now'
  if (seconds < 3600) return `Last synced ${relative.format(-Math.floor(seconds / 60), 'minute')}`
  if (seconds < 86400) return `Last synced ${relative.format(-Math.floor(seconds / 3600), 'hour')}`
  return `Last synced ${relative.format(-Math.floor(seconds / 86400), 'day')}`
}

// The pickup estimate: the daemon reads the mailbox every iteration, and its
// longest iteration is one baseline span (~36 calls at 1 per 5 s ≈ 3 min).
export const QUEUED_NOTE =
  'Refresh queued. The worker checks this account for new matches, usually within 5 minutes.'

function RefreshControl({ accountId, queued }: { accountId: number; queued: boolean }) {
  const refresh = useRequestRefresh(accountId)
  // The latest press's refusal (cooldown, not yours, ...) wins over the queued
  // note; a new press clears it.
  const refusal = refresh.isError
    ? (serverDetail(refresh.error) ?? 'Refresh failed. Try again in a moment.')
    : null
  return (
    <>
      <button
        type="button"
        className="btn btn-refresh"
        disabled={refresh.isPending}
        onClick={() => refresh.mutate()}
      >
        Refresh
      </button>
      {refusal !== null ? (
        <span className="refresh-note" role="status">{refusal}</span>
      ) : (
        queued && <span className="refresh-note" role="status">{QUEUED_NOTE}</span>
      )}
    </>
  )
}
