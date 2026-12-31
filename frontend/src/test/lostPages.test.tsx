import { fireEvent, screen, waitFor } from '@testing-library/react'
import { useState } from 'react'
import { Link } from 'react-router-dom'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { App } from '../App'
import { ErrorBoundary } from '../components/ErrorBoundary'
import { anonMe, baseRoutes, playerProfile, sync } from './fixtures'
import { mockFetch, renderWithProviders } from './renderWithProviders'

const signedIn = { ...anonMe, auth_enabled: true, authenticated: true, user_id: 1, account_id: 1 }

describe('Addresses that lead nowhere', () => {
  afterEach(() => vi.unstubAllGlobals())

  it.each(['/nonsense', '/heroes/x/y', '/player/9/nonsense'])('%s says so', async (route) => {
    mockFetch({ ...baseRoutes, '/api/players/9/profile': playerProfile(9) })
    renderWithProviders(<App />, { route })
    expect(await screen.findByText('Page not found')).toBeInTheDocument()
  })

  it('never flashes on a management page while the login is still loading', async () => {
    let answer = (_: unknown) => {}
    const me = new Promise((resolve) => (answer = resolve))
    const rest = mockFetch(baseRoutes)
    vi.stubGlobal('fetch', (url: string) =>
      url === '/api/auth/me' ? me.then((body) => new Response(JSON.stringify(body))) : rest(url),
    )
    renderWithProviders(<App />, { route: '/accounts' })
    expect(screen.queryByText('Page not found')).not.toBeInTheDocument()
    answer(signedIn)
    expect(await screen.findByText('Tracked accounts')).toBeInTheDocument()
  })

  it.each(['/matches/abc', '/matches/1.5', '/matches/-4', '/matches/99999999999999999999'])(
    '%s is not a match, and asks the server nothing',
    async (route) => {
      const fn = mockFetch(baseRoutes)
      renderWithProviders(<App />, { route })
      expect(await screen.findByText('Match not found')).toBeInTheDocument()
      expect(fn.mock.calls.some((c) => String(c[0]).includes('/api/matches'))).toBe(false)
    },
  )

  it.each(['/player/abc', '/player/1.5', '/player/1e3'])(
    '%s shows nothing about the signed-in viewer',
    async (route) => {
      const fn = mockFetch({
        ...baseRoutes,
        '/api/auth/me': signedIn,
        '/api/accounts': [{ account_id: 1, display_name: 'the viewer', is_self: true }],
      })
      const { container } = renderWithProviders(<App />, { route })
      expect(await screen.findByText('This account isn’t tracked here.')).toBeInTheDocument()
      expect(container.querySelector('.scope-bar')).toBeNull()
      expect(screen.queryByText(/the viewer/)).not.toBeInTheDocument()
      expect(fn.mock.calls.some((c) => String(c[0]).includes('/coverage'))).toBe(false)
    },
  )
})

describe('A profile that failed to load', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('says so, rather than calling the account untracked', async () => {
    mockFetch({ ...baseRoutes, '/api/players/9/profile': () => new Response('', { status: 500 }) })
    renderWithProviders(<App />, { route: '/player/9' })
    expect(await screen.findByText(/Something went wrong on the server/)).toBeInTheDocument()
    expect(screen.queryByText(/isn’t tracked/)).not.toBeInTheDocument()
  })
})

describe('Start instructions in an empty state', () => {
  afterEach(() => vi.unstubAllGlobals())

  it.each([true, false])('show the commands only to a manager (%s)', async (manager) => {
    mockFetch({
      ...baseRoutes,
      '/api/auth/me': manager ? signedIn : { ...signedIn, authenticated: false },
      '/api/sync-status': { ...sync, fetched: 0 },
      '/api/hero-records': { provisional: false, heroes: [] },
    })
    renderWithProviders(<App />, { route: '/heroes?account_id=9' })
    expect(await screen.findByText(/0 matches fetched/)).toBeInTheDocument()
    await waitFor(() => {
      if (manager) expect(screen.getByText('statlock ingest run-daemon')).toBeInTheDocument()
      else expect(screen.queryByText(/statlock ingest/)).not.toBeInTheDocument()
    })
  })
})

describe('ErrorBoundary', () => {
  it('replaces a crashed screen with a message, until the address changes', () => {
    const quiet = vi.spyOn(console, 'error').mockImplementation(() => {})
    function Bomb(): never {
      throw new Error('boom')
    }
    function Page() {
      const [path, setPath] = useState('/bad')
      return (
        <>
          <Link to="/" onClick={() => setPath('/good')}>leave</Link>
          <ErrorBoundary resetKey={path}>{path === '/bad' ? <Bomb /> : <p>fine</p>}</ErrorBoundary>
        </>
      )
    }
    renderWithProviders(<Page />)
    expect(screen.getByRole('alert')).toHaveTextContent('Something went wrong')
    fireEvent.click(screen.getByText('leave'))
    expect(screen.getByText('fine')).toBeInTheDocument()
    quiet.mockRestore()
  })
})
