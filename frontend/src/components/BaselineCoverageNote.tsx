import { useBaselineCoverage } from '../api/queries'
import type { BaselineCoverage, StoredCoverage } from '../api/types'
import { fmtDay } from '../format'
import { rankSpans } from '../screens/itemCoverage'
import type { Scope } from '../scope/useScope'

// What is missing from a table's baseline, said once under the table. Nothing when it is
// complete.
export function BaselineCoverageNote({ scope, kind }: { scope: Scope; kind: keyof BaselineCoverage }) {
  const coverage = useBaselineCoverage(scope).data?.[kind]
  const text = coverage && describe(coverage)
  return text ? <p className="muted digest-note">{text}</p> : null
}

function describe({ all_time_from_eras, since, eras, missing }: StoredCoverage): string {
  const source =
    all_time_from_eras && since !== null
      ? `The baseline adds up ${eras} eras since ${fmtDay(since)}, because the all-time numbers are incomplete.`
      : ''
  return [source, missingText(missing, eras)].filter(Boolean).join(' ')
}

// "Not fetched yet: Initiate to Mystic (28 of 31 eras), Eternus (2 of 31 eras)." Ranks with
// the same gap share a phrase.
function missingText(missing: StoredCoverage['missing'], eras: number): string {
  if (missing.length === 0) return ''
  const counts = [...new Set(missing.map((bracket) => bracket.eras))]
  const phrases = counts.map((count) => {
    const ranks = rankSpans(missing.filter((bracket) => bracket.eras === count))
    return eras > 1 ? `${ranks} (${count} of ${eras} eras)` : ranks
  })
  return `Not fetched yet: ${phrases.join(', ')}.`
}
