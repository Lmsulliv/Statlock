import { screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { App } from '../App'
import { baseRoutes, playerProfile, sync } from './fixtures'
import { mockFetch, renderWithProviders } from './renderWithProviders'

const ACCOUNT = 900000

// The public profile view scoped to ACCOUNT: normal screens, read-only, with a
// profile header and zero management UI.
const overview = {
  account_id: ACCOUNT,
  mmr_series: [],
  current_rank: null,
  seasons: [],
  last_matches: [],
  sync,
  provisional: false,
}

// An authenticated owner — the strongest test that the pin, not login state,
// governs the read-only chrome.
const ownerMe = {
  auth_enabled: true,
  authenticated: true,
  user_id: 1,
  account_id: 1,
  display_name: 'me',
  profile_private: false,
  demo_account_id: null,
  is_admin: false,
}

// An account with unavailable matches (scenario 11).
const gappyCoverage = {
  account_id: ACCOUNT,
  tracked: true,
  known: 120,
  analyzed: 110,
  queued: 3,
  waiting_upstream: 0,
  unavailable: 7,
  not_queued: 0,
  complete: false,
  last_synced_at: new Date(Date.now() - 12 * 60 * 1000).toISOString(),
  discovery_requested: false,
}

const playerRoutes = {
  ...baseRoutes,
  '/api/auth/me': ownerMe,
  '/api/players/': playerProfile(ACCOUNT),
  [`/api/players/${ACCOUNT}/coverage`]: gappyCoverage,
  '/api/overview': overview,
}

// The API's one answer for any read scoped to a private profile (crates/api/src/privacy.rs).
const notAvailable = () =>
  new Response(JSON.stringify({ detail: "This profile isn't available." }), {
    status: 404,
    headers: { 'Content-Type': 'application/json' },
  })

const TAB_PATHS = ['', '/heroes', '/performance', '/insights', '/improvement']
const requested = (fn: ReturnType<typeof mockFetch>) => fn.mock.calls.map((c) => String(c[0]))

describe('public /player/:accountId route', () => {
  // Each test starts with the pinned-account routes; a few re-stub with a variant
  // (mockFetch replaces the global fetch stub, so the last call wins).
  beforeEach(() => mockFetch(playerRoutes))
  afterEach(() => vi.unstubAllGlobals())

  it('renders the six tabs and a profile header for a tracked account', async () => {
    const { container } = renderWithProviders(<App />, { route: `/player/${ACCOUNT}` })

    const nav = [...container.querySelectorAll('.app-nav a')].map((a) => a.textContent)
    expect(nav).toEqual(['Overview', 'Heroes', 'Items', 'Performance', 'Insights', 'Improvement'])
    expect(await screen.findByText('Public profile')).toBeInTheDocument()
    expect(screen.getByRole('heading', { name: String(ACCOUNT) })).toBeInTheDocument()
  })

  it('hides all management and write UI even for an authenticated owner', async () => {
    renderWithProviders(<App />, { route: `/player/${ACCOUNT}` })

    await screen.findByText('Public profile')
    // No gear menu, no login/logout, no account switcher.
    expect(screen.queryByLabelText('Management')).not.toBeInTheDocument()
    expect(screen.queryByText('Log out')).not.toBeInTheDocument()
    expect(screen.queryByText('Account')).not.toBeInTheDocument()
  })

  it('pins every data request to the profile account', async () => {
    const fn = mockFetch(playerRoutes)
    renderWithProviders(<App />, { route: `/player/${ACCOUNT}` })

    await screen.findByText('Public profile')
    const overviewCall = fn.mock.calls
      .map((c) => String(c[0]))
      .find((u) => u.includes('/api/overview'))
    expect(overviewCall).toContain(`account_id=${ACCOUNT}`)
  })

  it('prefixes the nav links with the profile base path', async () => {
    const { container } = renderWithProviders(<App />, { route: `/player/${ACCOUNT}` })

    const hrefs = [...container.querySelectorAll('.app-nav a')].map((a) => a.getAttribute('href'))
    expect(hrefs[0]).toBe(`/player/${ACCOUNT}`) // Overview collapses to the base
    expect(hrefs[1]).toBe(`/player/${ACCOUNT}/heroes`)
  })

  it('does not register the management routes under a pin', async () => {
    renderWithProviders(<App />, { route: `/player/${ACCOUNT}/accounts` })

    // Profile header renders, but the Accounts screen is unreachable by URL.
    await screen.findByText('Public profile')
    await waitFor(() =>
      expect(screen.queryByText('Tracked accounts')).not.toBeInTheDocument(),
    )
  })

  it('shows a friendly page for an account with no data', async () => {
    mockFetch({ ...playerRoutes, '/api/players/': playerProfile(ACCOUNT, { has_data: false }) })
    renderWithProviders(<App />, { route: `/player/${ACCOUNT}` })

    expect(await screen.findByText(/isn.t tracked here/)).toBeInTheDocument()
  })

  it('shows a neutral unavailable page for a private profile (scenario 25)', async () => {
    // Every account-scoped read 404s for a private profile, as the API does --
    // including the scope bar's own coverage request, which sits outside the gate.
    mockFetch({
      ...playerRoutes,
      '/api/players/': () => notAvailable(),
      [`/api/players/${ACCOUNT}/coverage`]: () => notAvailable(),
      '/api/overview': () => notAvailable(),
    })
    renderWithProviders(<App />, { route: `/player/${ACCOUNT}` })

    expect(await screen.findByText('This profile isn’t available.')).toBeInTheDocument()
    // Nothing about the account: no header, name, rank, counts, or screens.
    expect(screen.queryByText('Public profile')).not.toBeInTheDocument()
    expect(screen.queryByRole('heading', { name: String(ACCOUNT) })).not.toBeInTheDocument()
    expect(screen.queryByText(/isn.t tracked here/)).not.toBeInTheDocument()
    expect(screen.queryByText(/^Coverage:/)).not.toBeInTheDocument()
    expect(screen.queryByText(/Last synced/)).not.toBeInTheDocument()
  })

  it('shows the friendly page for a non-numeric account path', async () => {
    mockFetch(playerRoutes)
    renderWithProviders(<App />, { route: '/player/not-a-number' })

    expect(await screen.findByText(/isn.t tracked here/)).toBeInTheDocument()
  })

  it.each(TAB_PATHS)(
    'shows the unavailable count beside the printed scope on tab "%s" (scenario 11)',
    async (tab) => {
      renderWithProviders(<App />, { route: `/player/${ACCOUNT}${tab}` })
      const line = (await screen.findByText(/^Coverage:/)).closest('.scope-coverage')
      expect(line).toHaveTextContent('Coverage: analyzed 110 of 120 known matches · 7 unavailable')
      expect(line).toHaveClass('coverage-warn')
    },
  )

  it.each(TAB_PATHS)(
    'shows the last sync time but no Refresh on tab "%s", even to the owner (scenarios 17, 20)',
    async (tab) => {
      // The strongest case: an authenticated viewer who OWNS the pinned account.
      // Only the pin keeps Refresh off the read-only route.
      mockFetch({
        ...playerRoutes,
        '/api/accounts': [{ account_id: ACCOUNT, display_name: 'me', is_self: true }],
      })
      renderWithProviders(<App />, { route: `/player/${ACCOUNT}${tab}` })
      expect(await screen.findByText('Last synced 12 minutes ago')).toBeInTheDocument()
      expect(screen.queryByRole('button', { name: 'Refresh' })).not.toBeInTheDocument()
    },
  )

  it('makes no nudging request on any tab (scenario 14)', async () => {
    for (const tab of TAB_PATHS) {
      const fn = mockFetch({
        ...playerRoutes,
        // No hero records: Heroes shows its deep-analysis empty state, whose
        // unlock line polls /progress in the owner app.
        '/api/hero-records': { provisional: false, heroes: [] },
      })
      const view = renderWithProviders(<App />, { route: `/player/${ACCOUNT}${tab}` })
      await screen.findByText(/^Coverage:/)
      if (tab === '/heroes') await screen.findByText('No heroes to show yet.')
      if (tab === '') await waitFor(() => expect(requested(fn).some((u) => u.includes('/api/overview'))).toBe(true))

      const urls = requested(fn)
      expect(urls.filter((u) => u.includes('/progress'))).toEqual([])
      for (const u of urls.filter((u) => u.includes('/api/overview'))) {
        expect(u).toContain('nudge=false')
      }
      view.unmount()
      vi.unstubAllGlobals()
    }
  })

  it('keeps a legacy sub-path redirect under the pin', async () => {
    mockFetch({ ...playerRoutes, '/api/matchups': [] })
    renderWithProviders(<App />, { route: `/player/${ACCOUNT}/matchups` })

    // Redirects to /player/900000/heroes/all: the all-heroes grid, still pinned.
    expect(await screen.findByText('Matchups across all heroes')).toBeInTheDocument()
    expect(screen.getByText('Public profile')).toBeInTheDocument()
  })
})
