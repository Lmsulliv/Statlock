import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { App } from '../App'
import type { ItemListEntry } from '../api/types'
import { baseRoutes, playerProfile } from '../test/fixtures'
import { mockFetch, renderWithProviders } from '../test/renderWithProviders'

// The Items tab (presentation-spec scenarios 81-83).

const entry = (item_id: number, name: string, overrides = {}): ItemListEntry => ({
  item_id, name, image_url: null, tier: 1, slot_type: 'weapon', is_disabled: false, ...overrides,
})

const items = [
  entry(1, 'Basic Magazine'),
  entry(2, 'Extra Spirit', { slot_type: 'spirit' }),
  entry(3, 'Extra Regen', { slot_type: 'vitality' }),
  entry(4, 'Spirit Armor', { tier: 2, slot_type: 'vitality', is_disabled: true }),
  entry(5, 'Sharpshooter', { tier: 3 }),
]
const routes = (extra: Record<string, unknown> = {}) => ({
  ...baseRoutes, '/api/item-list': items, ...extra,
})
const open = (route: string) => renderWithProviders(<App />, { route })
const names = (el: HTMLElement) => within(el).queryAllByRole('link').map((a) => a.textContent)

describe('Items tab', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('groups items by category and tier and links each to its page (81)', async () => {
    mockFetch(routes())
    open('/items?badge_min=50&hero_id=5')

    const weapon = await screen.findByRole('region', { name: 'Weapon' })
    expect(within(weapon).getAllByRole('heading').map((h) => h.textContent)).toEqual([
      'Weapon', 'Tier 1', 'Tier 3',
    ])
    expect(within(weapon).getByRole('link', { name: /Sharpshooter/ })).toHaveAttribute(
      'href', '/items/5?badge_min=50&hero_id=5',
    )
    expect(names(screen.getByRole('region', { name: 'Vitality' }))).toEqual([
      expect.stringContaining('Extra Regen'),
    ])
    expect(screen.getByRole('link', { name: 'Items' })).toHaveClass('active')
  })

  it('works under a public profile, and under the notice on a private one (81)', async () => {
    mockFetch(routes({ '/api/players/900000/profile': playerProfile(900000) }))
    const first = open('/player/900000/items')
    expect(await screen.findByRole('link', { name: /Extra Spirit/ })).toHaveAttribute(
      'href', '/player/900000/items/2',
    )
    first.unmount()

    mockFetch(routes({
      '/api/players/900000/profile': () =>
        new Response(JSON.stringify({ detail: "This profile isn't available." }), { status: 404 }),
    }))
    open('/player/900000/items')
    expect(await screen.findByText('This profile isn’t available.')).toBeInTheDocument()
    expect(await screen.findByRole('link', { name: /Extra Spirit/ })).toBeInTheDocument()
  })

  it('keeps retired items in their own folded section (82)', async () => {
    mockFetch(routes())
    open('/items')
    const retired = (await screen.findByText('No longer in the shop (1)')).closest('details')!
    expect(retired).not.toHaveAttribute('open')
    expect(retired).toHaveTextContent('Spirit Armor')
    expect(screen.getByRole('region', { name: 'Vitality' })).not.toHaveTextContent('Spirit Armor')
  })

  it('filters by name, retired items included, and says when nothing matches (83)', async () => {
    mockFetch(routes())
    open('/items')
    const box = await screen.findByRole('searchbox', { name: 'Search items' })
    const user = userEvent.setup()

    await user.type(box, 'SPIRIT')
    expect(screen.getByRole('link', { name: /Extra Spirit/ })).toBeInTheDocument()
    expect(screen.queryByRole('link', { name: /Basic Magazine/ })).not.toBeInTheDocument()
    expect(screen.queryByRole('region', { name: 'Weapon' })).not.toBeInTheDocument()
    expect(screen.getByText('No longer in the shop (1)').closest('details')).toHaveAttribute('open')

    await user.type(box, ' zzz')
    expect(screen.getByText('No item matches “SPIRIT zzz”.')).toBeInTheDocument()
  })

  it('explains an empty list before any item data is loaded', async () => {
    mockFetch(routes({ '/api/item-list': [] }))
    open('/items')
    expect(await screen.findByText('No items loaded yet')).toBeInTheDocument()
  })
})
