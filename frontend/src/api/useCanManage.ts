import { isOwner } from '../config'
import { usePlayerPin } from '../player/PlayerContext'
import { useMe } from './queries'

// Can the viewer reach the management surfaces (Accounts importer, Era manager,
// the header gear menu, inline rename)? Under Steam login (auth mode) that means
// authenticated; in local/dev mode (or until /me resolves) it falls back to the
// build-time VITE_OWNER flag. On a public /player/:accountId view it is always
// false, so nothing writable renders there. This is convenience only — the API
// enforces the gate on every write.
export function useCanManage(): boolean {
  const pin = usePlayerPin()
  const me = useMe()
  if (pin) return false
  return me.data ? (me.data.auth_enabled ? me.data.authenticated : isOwner) : isOwner
}

// The site's admin (ADMIN_ACCOUNT_ID, or whoever may write with login off). Eras are
// shared by all users, so the Era manager and its banner are for the admin only.
export function useIsAdmin(): boolean {
  const canManage = useCanManage()
  const me = useMe()
  return canManage && me.data?.is_admin === true
}

// Whether to show commands for the server itself. That is the admin's job; without login
// it is VITE_OWNER's, also when the API is down and can't say who is asking.
export function useRunsServer(): boolean {
  const isAdmin = useIsAdmin()
  const canManage = useCanManage()
  const me = useMe()
  return isAdmin || (canManage && !me.data?.auth_enabled)
}
