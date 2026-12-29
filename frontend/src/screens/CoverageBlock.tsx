import type { PopulationCoverage } from '../api/types'
import { coverageHeadline, coveredRanks, eraName, hasGap, missingPhrases } from './itemCoverage'

// Which eras and ranks a population buy rate rests on, on the item page and the hero
// page. Amber when a gap may still fill in, like the scope bar's coverage line: it marks
// missing data, never a verdict. A long era list starts folded; the headline doesn't.
export function CoverageBlock({ coverage }: { coverage: PopulationCoverage }) {
  const missing = coverage.eras.filter((e) => e.missing.length > 0).length
  return (
    <div className={hasGap(coverage) ? 'item-coverage coverage-warn' : 'item-coverage'}>
      <p className="item-coverage-headline">
        {hasGap(coverage) && <span className="coverage-dot" aria-hidden="true" />}
        {coverageHeadline(coverage)}
      </p>
      {coverage.eras.length > 0 && (
        <details open={coverage.eras.length <= 3}>
          <summary>
            Eras and ranks covered
            {missing > 0 && coverage.eras.length > 1 &&
              ` (${missing} of ${coverage.eras.length} eras have missing ranks)`}
          </summary>
          <ul>
            {coverage.eras.map((era) => (
              <li key={era.era_id ?? 'all'}>
                {eraName(era)}: {coveredRanks(era)}.
                {era.missing.length > 0 && (
                  <span className="muted"> Missing: {missingPhrases(era).join('; ')}.</span>
                )}
              </li>
            ))}
          </ul>
        </details>
      )}
    </div>
  )
}
