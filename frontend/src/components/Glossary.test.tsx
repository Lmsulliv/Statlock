import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { App } from '../App'
import { baseRoutes, playerProfile } from '../test/fixtures'
import { mockFetch, renderWithProviders } from '../test/renderWithProviders'

// Slice 2.4 (presentation-spec scenario 67).
describe('Glossary', () => {
  afterEach(() => vi.unstubAllGlobals())

  it.each([
    ['the app', '/performance'],
    ['a public profile', '/player/900000/performance'],
  ])('opens from the header of %s by keyboard and closes on Escape', async (_, route) => {
    mockFetch({ ...baseRoutes, '/api/players/900000/profile': playerProfile(900000) })
    renderWithProviders(<App />, { route })
    const user = userEvent.setup()
    const button = within(screen.getByRole('banner')).getByRole('button', { name: 'Glossary' })

    button.focus()
    await user.keyboard('{Enter}')
    const panel = screen.getByRole('dialog', { name: 'Glossary' })
    expect(within(panel).getAllByRole('term').map((t) => t.textContent)).toEqual([
      'Verdict',
      'Interval (CI)',
      'Baseline',
      'Scope',
    ])

    await user.keyboard('{Escape}')
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(button).toHaveFocus()
    // Still on the same screen.
    expect(screen.getByRole('link', { name: 'Performance' })).toHaveClass('active')
  })
})
