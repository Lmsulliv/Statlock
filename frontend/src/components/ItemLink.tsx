import { Link, useLocation } from 'react-router-dom'
import { useHref } from '../player/PlayerContext'
import { HeroIcon } from './HeroIcon'

// An item's icon and name, linking to its page. It carries the scope and, on a public
// profile, the /player base, like every other in-app link.
export function ItemLink({
  itemId,
  name,
  url,
  className = '',
}: {
  itemId: number
  name: string
  url: string | null
  className?: string
}) {
  const { search } = useLocation()
  const href = useHref()
  return (
    <Link
      to={{ pathname: href(`/items/${itemId}`), search }}
      className={`enemy-cell item-link ${className}`.trim()}
    >
      {/* HeroIcon is a generic name+url icon; reused here for item art. */}
      <HeroIcon name={name} url={url} />
      <span>{name}</span>
    </Link>
  )
}
