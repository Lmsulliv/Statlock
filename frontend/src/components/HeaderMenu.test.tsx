import { fireEvent, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { anonMe } from '../test/fixtures'
import { mockFetch, renderWithProviders } from '../test/renderWithProviders'
import { HeaderMenu } from './HeaderMenu'

// A signed-in user whose Steam login is account 1 (a verified owner).
const ownerMe = (profilePrivate: boolean) => ({
  auth_enabled: true,
  authenticated: true,
  user_id: 2,
  account_id: 1,
  display_name: 'me',
  profile_private: profilePrivate,
  demo_account_id: null,
  is_admin: false,
})

async function openMenu() {
  fireEvent.click(await screen.findByRole('button', { name: 'Management' }))
}

describe('HeaderMenu privacy toggle', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('lets the verified owner make their profile private (scenario 22)', async () => {
    let stored = false
    const fn = mockFetch({
      '/api/auth/me': () => ownerMe(stored),
      '/api/accounts/1/privacy': () => {
        stored = true
        return { account_id: 1, private: true }
      },
    })
    renderWithProviders(<HeaderMenu />)
    await openMenu()

    const toggle = await screen.findByRole('menuitemcheckbox', { name: /Private profile/ })
    expect(toggle).toHaveAttribute('aria-checked', 'false')
    fireEvent.click(toggle)

    await waitFor(() =>
      expect(screen.getByRole('menuitemcheckbox', { name: /Private profile/ })).toHaveAttribute(
        'aria-checked',
        'true',
      ),
    )
    const put = fn.mock.calls.find((c) => String(c[0]) === '/api/accounts/1/privacy')
    expect(put?.[1]).toMatchObject({ method: 'PUT', body: JSON.stringify({ private: true }) })
    expect(screen.getByText(/Only you can see your stats/)).toBeInTheDocument()
  })

  it('renders no toggle for a signed-in user without a verified Steam account', async () => {
    mockFetch({ '/api/auth/me': { ...ownerMe(false), profile_private: null } })
    renderWithProviders(<HeaderMenu />)
    await openMenu()

    expect(await screen.findByRole('menuitem', { name: 'Accounts & sync' })).toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: 'Era manager' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitemcheckbox')).not.toBeInTheDocument()
  })

  it('renders no toggle with auth off (scenario 26)', async () => {
    // Single-user mode: /me reports profile_private null. The gear may still show
    // (VITE_OWNER), but there is no owner to verify, so no privacy control.
    mockFetch({ '/api/auth/me': anonMe })
    renderWithProviders(<HeaderMenu />)
    await waitFor(() => expect(screen.queryByText('Loading…')).not.toBeInTheDocument())
    const gear = screen.queryByRole('button', { name: 'Management' })
    if (gear) fireEvent.click(gear)
    expect(screen.queryByRole('menuitemcheckbox')).not.toBeInTheDocument()
  })
})
