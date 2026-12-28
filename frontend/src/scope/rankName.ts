import type { RankName } from '../api/types'
import { fmtDay } from '../format'

// One rank, or a span of them, in the names used when its games were played:
// "Mystic", or "Sentinel to Mystic (Arcanist to Ritualist before Jul 30, 2026)" when
// they fall on both sides of the rename. The server decides which names apply.
export function rankSpanName(lowest: RankName, highest: RankName, joiner = ' to '): string {
  const span = (low: string | null, high: string | null) =>
    low === high ? `${low}` : `${low}${joiner}${high}`
  const now = span(lowest.name, highest.name)
  const renamedAt = lowest.renamed_at ?? highest.renamed_at
  if (renamedAt === null) return now
  const earlier = span(lowest.earlier_name ?? lowest.name, highest.earlier_name ?? highest.name)
  return `${now} (${earlier} before ${fmtDay(renamedAt)})`
}
