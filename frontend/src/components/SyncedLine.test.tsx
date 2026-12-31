import { fireEvent, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { AccountCoverage } from '../api/types'
import { renderWithProviders } from '../test/renderWithProviders'
import { lastSyncedText, QUEUED_NOTE, SyncedLine } from './SyncedLine'

// Acceptance scenarios 17-21 (docs/presentation-spec.md): the last-synced line
// renders the server's last_synced_at, and Refresh is the owner's only. The
// server decides ownership and the cooldown; the line shows its answers.

const ROUTE = '/?account_id=1'
const TWELVE_MIN_AGO = () => new Date(Date.now() - 12 * 60 * 1000).toISOString()

const ownerMe = {
  auth_enabled: true, authenticated: true, user_id: 1,
  account_id: 1, display_name: 'me', demo_account_id: null, is_admin: false,
}
const anonMe = { ...ownerMe, authenticated: false, user_id: null, account_id: null }

function coverage(overrides: Partial<AccountCoverage> = {}): AccountCoverage {
  return {
    account_id: 1, tracked: true, known: 10, analyzed: 10, queued: 0,
    waiting_upstream: 0, unavailable: 0, not_queued: 0, complete: true,
    last_synced_at: TWELVE_MIN_AGO(), discovery_requested: false,
    ...overrides,
  }
}

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

// A method-aware fetch stub: GETs answer from `gets` by path, and every
// POST /refresh goes to `onRefresh` so a test can play the server's 202 / 429.
function stubFetch({
  me = ownerMe,
  accounts = [{ account_id: 1, display_name: 'me', is_self: true }],
  cov = () => coverage(),
  onRefresh = () => json({ account_id: 1, status: 'queued', requested_at: new Date().toISOString() }, 202),
}: {
  me?: unknown
  accounts?: unknown
  cov?: () => AccountCoverage
  onRefresh?: () => Response
} = {}) {
  const fn = vi.fn(async (input?: RequestInfo | URL, init?: RequestInit) => {
    if (input === undefined) return new Response('{}', { status: 404 })
    const path = String(input).split('?')[0]
    if (init?.method === 'POST' && path === '/api/accounts/1/refresh') return onRefresh()
    if (path === '/api/auth/me') return json(me)
    if (path === '/api/accounts') return json(accounts)
    if (path === '/api/players/1/coverage') return json(cov())
    return new Response('{}', { status: 404 })
  })
  vi.stubGlobal('fetch', fn)
  return fn
}

const refreshCalls = (fn: ReturnType<typeof stubFetch>) =>
  fn.mock.calls.filter(([u, init]) => String(u).includes('/refresh') && init?.method === 'POST')

describe('SyncedLine', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('shows the last sync as relative text with the exact time on hover (scenario 17)', async () => {
    const iso = TWELVE_MIN_AGO()
    stubFetch({ cov: () => coverage({ last_synced_at: iso }) })
    renderWithProviders(<SyncedLine />, { route: ROUTE })

    const time = await screen.findByText('Last synced 12 minutes ago')
    expect(time.tagName).toBe('TIME')
    expect(time).toHaveAttribute('dateTime', iso)
    expect(time).toHaveAttribute('title', new Date(iso).toLocaleString())
  })

  it('files one request on an owner press and says what happens next (scenario 18)', async () => {
    let requested = false
    const fn = stubFetch({
      cov: () => coverage({ discovery_requested: requested }),
      onRefresh: () => {
        requested = true
        return json({ account_id: 1, status: 'queued', requested_at: new Date().toISOString() }, 202)
      },
    })
    renderWithProviders(<SyncedLine />, { route: ROUTE })

    fireEvent.click(await screen.findByRole('button', { name: 'Refresh' }))
    expect(await screen.findByText(QUEUED_NOTE)).toBeInTheDocument()
    expect(refreshCalls(fn)).toHaveLength(1)
  })

  it('shows the server’s reason when a second press is inside the cooldown (scenario 19)', async () => {
    const reason = 'Refresh already requested 1 minute ago. You can refresh again in 9 minutes.'
    stubFetch({
      cov: () => coverage({ discovery_requested: true }),
      onRefresh: () => json({ detail: reason }, 429),
    })
    renderWithProviders(<SyncedLine />, { route: ROUTE })

    expect(await screen.findByText(QUEUED_NOTE)).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: 'Refresh' }))
    expect(await screen.findByText(reason)).toBeInTheDocument()
    expect(screen.queryByText(QUEUED_NOTE)).not.toBeInTheDocument()
  })

  it('shows no Refresh to an anonymous visitor (scenario 20)', async () => {
    stubFetch({ me: anonMe, accounts: [] })
    renderWithProviders(<SyncedLine />, { route: ROUTE })

    await screen.findByText('Last synced 12 minutes ago')
    await waitFor(() =>
      expect(screen.queryByRole('button', { name: 'Refresh' })).not.toBeInTheDocument(),
    )
  })

  it('shows no Refresh to a signed-in user who does not own the account (scenario 20)', async () => {
    stubFetch({ accounts: [{ account_id: 555, display_name: 'other', is_self: true }] })
    renderWithProviders(<SyncedLine />, { route: ROUTE })

    await screen.findByText('Last synced 12 minutes ago')
    await waitFor(() =>
      expect(screen.queryByRole('button', { name: 'Refresh' })).not.toBeInTheDocument(),
    )
  })

  it('shows no time and no Refresh for a never-synced account (scenario 21)', async () => {
    stubFetch({ cov: () => coverage({ last_synced_at: null, known: 0, analyzed: 0, complete: false }) })
    const { container } = renderWithProviders(<SyncedLine />, { route: ROUTE })

    expect(await screen.findByText('Not synced yet: first import pending')).toBeInTheDocument()
    expect(container.querySelector('time')).toBeNull()
    expect(screen.queryByRole('button', { name: 'Refresh' })).not.toBeInTheDocument()
  })

  it('shows no sync text at all for an untracked account (scenario 21)', async () => {
    const fn = stubFetch({ cov: () => coverage({ tracked: false, last_synced_at: null }) })
    const { container } = renderWithProviders(<SyncedLine />, { route: ROUTE })

    await waitFor(() =>
      expect(fn.mock.calls.some(([u]) => String(u).includes('/coverage'))).toBe(true),
    )
    await waitFor(() => expect(container.querySelector('.scope-synced')).toBeNull())
    expect(screen.queryByText(/synced/i)).not.toBeInTheDocument()
  })
})

describe('lastSyncedText', () => {
  const now = Date.parse('2026-11-28T12:00:00Z')
  const ago = (s: number) => now - s * 1000

  it.each([
    [0, 'Last synced just now'],
    [59, 'Last synced just now'],
    [60, 'Last synced 1 minute ago'],
    [12 * 60 + 59, 'Last synced 12 minutes ago'],
    [3 * 3600, 'Last synced 3 hours ago'],
    [2 * 86400, 'Last synced 2 days ago'],
    [-120, 'Last synced just now'], // worker clock ahead of the browser
  ])('%is ago reads "%s"', (seconds, text) => {
    expect(lastSyncedText(ago(seconds), now)).toBe(text)
  })
})
