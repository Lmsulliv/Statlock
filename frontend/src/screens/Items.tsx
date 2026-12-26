import { useState } from 'react'
import { useItemList } from '../api/queries'
import type { ItemListEntry } from '../api/types'
import { EmptyState } from '../components/EmptyState'
import { ItemLink } from '../components/ItemLink'
import { QueryBoundary } from '../components/QueryBoundary'

// The Items tab: every shop item, linking to its page. Reference data only, so nothing
// here depends on the scope or an account.
export function Items() {
  const list = useItemList()
  return (
    <section>
      <h1 className="screen-title">Items</h1>
      <p className="screen-sub">Pick an item to see what it does, who buys it and when.</p>
      <QueryBoundary query={list}>{(items) => <ItemBrowser items={items} />}</QueryBoundary>
    </section>
  )
}

function ItemBrowser({ items }: { items: ItemListEntry[] }) {
  const [search, setSearch] = useState('')
  if (items.length === 0)
    return (
      <EmptyState title="No items loaded yet">
        <p>The list appears once the worker has loaded the item reference data.</p>
      </EmptyState>
    )

  const wanted = search.trim().toLowerCase()
  const shown = items.filter((i) => i.name.toLowerCase().includes(wanted))
  const live = shown.filter((i) => !i.is_disabled)
  const retired = shown.filter((i) => i.is_disabled)
  return (
    <>
      <input
        type="search"
        className="select-input item-search"
        aria-label="Search items"
        placeholder="Search items"
        value={search}
        onChange={(e) => setSearch(e.target.value)}
      />
      {shown.length === 0 && <p className="muted">No item matches “{search.trim()}”.</p>}
      <ItemColumns items={live} />
      {retired.length > 0 && (
        // Remounted when a search starts or ends, so a search opens it and clearing folds it.
        <details key={String(wanted !== '')} className="item-retired" open={wanted !== ''}>
          <summary>No longer in the shop ({retired.length})</summary>
          <p className="muted">Kept here for older matches.</p>
          <ul className="item-list item-list-wide">
            {retired.map((i) => (
              <ItemEntry key={i.item_id} item={i} />
            ))}
          </ul>
        </details>
      )}
    </>
  )
}

// The shop's own categories. An item outside them still gets listed, under Other.
const CATEGORIES = [
  { slot: 'weapon', label: 'Weapon' },
  { slot: 'vitality', label: 'Vitality' },
  { slot: 'spirit', label: 'Spirit' },
  { slot: 'other', label: 'Other' },
]
const categoryOf = (item: ItemListEntry) =>
  CATEGORIES.find((c) => c.slot === item.slot_type)?.slot ?? 'other'

function ItemColumns({ items }: { items: ItemListEntry[] }) {
  return (
    <div className="item-columns">
      {CATEGORIES.map(({ slot, label }) => {
        const inSlot = items.filter((i) => categoryOf(i) === slot)
        if (inSlot.length === 0) return null
        // The API sorts by tier, so the tiers come out in order.
        const tiers = [...new Set(inSlot.map((i) => i.tier))]
        return (
          <section key={label} className="card" aria-label={label}>
            <h2 className="card-title">{label}</h2>
            {tiers.map((tier) => (
              <div key={tier ?? 'none'} className="item-tier">
                <h3 className="item-section-title">{tier === null ? 'No tier' : `Tier ${tier}`}</h3>
                <ul className="item-list">
                  {inSlot
                    .filter((i) => i.tier === tier)
                    .map((i) => (
                      <ItemEntry key={i.item_id} item={i} />
                    ))}
                </ul>
              </div>
            ))}
          </section>
        )
      })}
    </div>
  )
}

function ItemEntry({ item }: { item: ItemListEntry }) {
  return (
    <li>
      <ItemLink itemId={item.item_id} name={item.name} url={item.image_url} />
    </li>
  )
}
