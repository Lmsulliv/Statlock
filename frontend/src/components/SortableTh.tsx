import type { ReactNode } from 'react'

export interface Sort<K> {
  key: K
  dir: 'asc' | 'desc'
}

interface SortKeyOf<K> {
  key: K
  label: ReactNode
  title?: string
}

// A column header that sorts its table. The clickable part is a real button, so it works
// from the keyboard; the cell states the direction. `also` is a second sort key for a
// value drawn in the same column (the delta on the interval bar).
export function SortableTh<K>({
  column,
  also,
  sort,
  onSort,
  className = '',
}: {
  column: SortKeyOf<K>
  also?: SortKeyOf<K>
  sort: Sort<K> | null
  onSort: (key: K) => void
  className?: string
}) {
  const sorted = sort !== null && (sort.key === column.key || sort.key === also?.key)
  const direction = sort?.dir === 'asc' ? 'ascending' : 'descending'
  const button = ({ key, label, title }: SortKeyOf<K>, extra: string) => {
    const active = sort?.key === key
    return (
      <button
        type="button"
        className={`th-button${extra}${active ? ' active' : ''}`}
        title={title}
        onClick={() => onSort(key)}
      >
        {label}
        <span className="sort-caret" aria-hidden="true">
          {active ? (sort.dir === 'asc' ? '▲' : '▼') : ''}
        </span>
      </button>
    )
  }
  return (
    <th className={`th-sortable ${className}`.trim()} aria-sort={sorted ? direction : 'none'}>
      {button(column, '')}
      {also && button(also, ' th-split')}
    </th>
  )
}
