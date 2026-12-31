import { useQueryClient } from '@tanstack/react-query'
import { useEffect, useRef } from 'react'
import { SCOPED_QUERIES, invalidate, useAccountCoverage, useSyncStatus } from './queries'

// An import analyzes a match every few seconds, and refetching a whole screen for each
// would be wasteful. So during one the screens catch up at most this often.
const MIN_REFRESH_MS = 60_000

// Keeps the open screen in step with the worker. The coverage line's poll already
// notices when matches are analyzed or the account is checked, so this watches it and
// refetches the account's queries. It never writes, so it also runs on /player.
export function useRefreshOnNewData(accountId: number | null) {
  const qc = useQueryClient()
  const { data, dataUpdatedAt } = useAccountCoverage(accountId)
  const shown = useRef<{ accountId: number; version: string; at: number } | null>(null)

  useEffect(() => {
    if (!data) return
    const version = `${data.last_synced_at} ${data.analyzed} ${data.known}`
    const last = shown.current
    if (last !== null && last.accountId === data.account_id) {
      if (last.version === version) return
      if (data.queued > 0 && Date.now() - last.at < MIN_REFRESH_MS) return
      invalidate(qc, [...SCOPED_QUERIES, 'sync-status'])
    }
    shown.current = { accountId: data.account_id, version, at: Date.now() }
    // dataUpdatedAt: each poll must look again, also when the numbers didn't change.
  }, [qc, data, dataUpdatedAt])

  // Coverage stops polling when nothing is queued. The header pill's slow poll then
  // says when the worker next found something.
  const lastDiscovery = useSyncStatus().data?.last_discovery_at
  const seenDiscovery = useRef<string | null | undefined>(undefined)
  useEffect(() => {
    if (lastDiscovery === undefined) return
    if (seenDiscovery.current !== undefined && seenDiscovery.current !== lastDiscovery) {
      invalidate(qc, ['account-coverage'])
    }
    seenDiscovery.current = lastDiscovery
  }, [qc, lastDiscovery])
}
