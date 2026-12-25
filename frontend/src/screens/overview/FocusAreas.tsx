import { Link, useLocation } from 'react-router-dom'
import { useImprovement } from '../../api/queries'
import { DigestSummary } from '../../components/DigestSummary'
import { useHref } from '../../player/PlayerContext'
import { useBaselineGroup } from '../../scope/comparison'
import { useScope } from '../../scope/useScope'

// The Overview's 30-second hook: the improvement digest's own summary, exactly as
// Improvement opens with it, linking into that screen. The server picks and orders
// the entries. Renders nothing while loading, on error, or when neither side has an
// entry: it's a supplemental strip, and Improvement itself owns the explanations.
export function FocusAreas() {
  const { scope } = useScope()
  const { search } = useLocation()
  const href = useHref()
  const improvement = useImprovement(scope)
  const { name } = useBaselineGroup(scope)
  const summary = improvement.data?.summary
  if (!summary) return null
  if (summary.work_on.entries.length === 0 && summary.strengths.entries.length === 0) return null

  const digest = { pathname: href('/improvement'), search }
  return (
    <section className="card">
      <div className="card-head">
        <h2 className="card-title">Focus areas</h2>
        <Link className="card-link" to={digest}>
          Full digest →
        </Link>
      </div>
      <DigestSummary
        summary={summary}
        baselineName={name}
        allHeroes={scope.heroId === null}
        comparing={scope.compareTo !== null}
        linkTo={digest}
      />
    </section>
  )
}
