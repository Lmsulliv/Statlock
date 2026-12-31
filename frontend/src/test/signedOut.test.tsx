import { screen, waitFor, within } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { App } from '../App'
import { anonMe, baseRoutes } from './fixtures'
import { mockFetch, renderWithProviders } from './renderWithProviders'

const signedOut = { ...anonMe, auth_enabled: true, demo_account_id: 555 }
const TITLE = 'See how you really play.'

describe('Signed-out visitors (scenario 112)', () => {
  afterEach(() => vi.unstubAllGlobals())

  it.each(['/', '/heroes', '/performance/laning', '/insights/deaths', '/improvement'])(
    'get the landing with a login and a demo link on %s',
    async (route) => {
      mockFetch({ ...baseRoutes, '/api/auth/me': signedOut })
      renderWithProviders(<App />, { route })

      expect(await screen.findByText(TITLE)).toBeInTheDocument()
      const main = within(screen.getByRole('main'))
      expect(main.getByRole('link', { name: 'Log in with Steam' })).toHaveAttribute(
        'href',
        '/api/auth/login',
      )
      expect(screen.getByText('View a live demo profile →').closest('a')).toHaveAttribute(
        'href',
        '/player/555',
      )
    },
  )

  it.each(['/items', '/?account_id=1'])('still get the screen on %s', async (route) => {
    const fn = mockFetch({ ...baseRoutes, '/api/auth/me': signedOut })
    renderWithProviders(<App />, { route })
    // The header's Log in button shows once /me has answered.
    await waitFor(() => expect(fn.mock.calls.some((c) => String(c[0]) === '/api/auth/me')).toBe(true))
    expect(await screen.findByRole('link', { name: /Log in/ })).toBeInTheDocument()
    expect(screen.queryByText(TITLE)).not.toBeInTheDocument()
  })
})

describe('The Era manager (scenario 114)', () => {
  afterEach(() => vi.unstubAllGlobals())

  it.each([true, false])('is registered for a signed-in user only when is_admin is %s', async (admin) => {
    mockFetch({
      ...baseRoutes,
      '/api/auth/me': { ...signedOut, authenticated: true, user_id: 2, account_id: 1, is_admin: admin },
      '/api/eras': { eras: [], pending_candidates: [] },
    })
    renderWithProviders(<App />, { route: '/eras' })
    expect(await screen.findByLabelText('Management')).toBeInTheDocument()
    if (admin) expect(await screen.findByText('Era manager')).toBeInTheDocument()
    else expect(screen.queryByText('Era manager')).not.toBeInTheDocument()
  })
})
