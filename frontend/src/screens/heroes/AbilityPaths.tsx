import type {
  AbilityPath,
  AbilityTiming,
  HeroSkillOrder,
  OwnAbilityPaths,
  PopulationAbilityPaths,
  SkillAbility,
  TypicalTime,
} from '../../api/types'
import { HeroIcon } from '../../components/HeroIcon'
import { fmtClock } from '../../format'
import { NO_GROUP } from '../../scope/comparison'
import { eraName, rankSpans } from '../itemCoverage'

// The order abilities are maxed in, yours beside the hero's other players, then when each
// is unlocked and maxed. The server decides what a path is, which is common and when there
// are enough games (crates/stats/src/ability_order.rs). This describes habits: it takes no verdict
// color, shows no win rate, and never calls the population high-rank or typical.
export function AbilityPaths({ data, heroName }: { data: HeroSkillOrder; heroName: string }) {
  const { path, population, timing } = data
  if (!population) return null // no account, or an API from before this section
  return (
    <div className="ability-paths">
      <p className="muted">
        A path here is the first two abilities maxed, in order. Whole upgrade orders almost never
        match point for point.
      </p>
      <div className="ability-paths-sides">
        <section aria-label="Your ability paths">
          <h3 className="skill-scope-label">You</h3>
          <OwnPaths path={path} />
        </section>
        <section aria-label="Other players’ ability paths">
          <h3 className="skill-scope-label">Other players of {heroName}</h3>
          <PopulationPaths data={population} heroName={heroName} />
        </section>
      </div>
      {timing.length > 0 && <TimingTable rows={timing} />}
    </div>
  )
}

const count = (n: number, noun: string) => `${n.toLocaleString()} ${noun}${n === 1 ? '' : 's'}`
const pct = (share: number) => `${Number((share * 100).toFixed(1))}%`

function OwnPaths({ path }: { path: OwnAbilityPaths }) {
  return (
    <>
      {path.games_needed > 0 ? (
        <p>
          {path.qualifying} of {path.floor} games.{' '}
          <span className="muted">
            Your path shows once you have {path.floor} games with two abilities maxed.
          </span>
        </p>
      ) : (
        <PathList paths={path.paths} considered={path.qualifying} />
      )}
      <LeftOut short={path.too_short} unknown={path.order_unknown} />
    </>
  )
}

function PopulationPaths({ data, heroName }: { data: PopulationAbilityPaths; heroName: string }) {
  if (data.reason !== null)
    return hiddenReason(data, heroName).map((line) => <p key={line}>{line}</p>)
  const [top] = data.paths
  return (
    <>
      <p className="muted">{describePopulation(data)}</p>
      {!data.has_common && (
        <p>
          No common path: the most frequent one covers {pct(top.share)} of these games, and we call
          a path common from {pct(data.common_share)}.
        </p>
      )}
      <PathList paths={data.paths} considered={data.qualifying ?? 0} showPlayers />
      <LeftOut short={data.too_short ?? 0} unknown={data.order_unknown ?? 0} />
    </>
  )
}

function hiddenReason(data: PopulationAbilityPaths, heroName: string): string[] {
  if (data.reason === 'no_comparison')
    return data.comparison_reason ? [NO_GROUP[data.comparison_reason]] : []
  if (data.reason === 'no_eras')
    return ['The selected eras and dates don’t overlap, so there are no games to compare with.']
  const players = data.players ?? 0
  const have = players === 0 ? 'No other players' : `Only ${count(players, 'other player')}`
  const lines = [
    `${have} of ${heroName} with two abilities maxed at this scope. A comparison needs ${data.floor} different players.`,
  ]
  const unranked = data.unranked_games_left_out ?? 0
  if (unranked > 0)
    lines.push(
      `Recent matches carry no rank, and some old ones don’t either. This rank range leaves out ${count(unranked, 'game')} on ${heroName} for that reason.`,
    )
  return lines
}

function describePopulation(data: PopulationAbilityPaths): string {
  const games = data.qualifying ?? 0
  const ranked = data.ranked_games ?? 0
  const atLeast = data.unidentified_games ? 'at least ' : ''
  const eras = data.all_time ? 'all eras' : data.eras.map(eraName).join(', ')
  const ranks =
    ranked === 0
      ? 'No rank is known for any of these games.'
      : `Team average ranks: ${rankSpans(data.brackets)}.` +
        (ranked < games
          ? ` ${(games - ranked).toLocaleString()} of the ${games.toLocaleString()} games have no known rank.`
          : '')
  return (
    `From ${count(games, 'game')} by ${atLeast}${count(data.players ?? 0, 'player')} in the matches ` +
    `analyzed on this site, not all of Deadlock: ${eras}. ${ranks}`
  )
}

function PathList({
  paths,
  considered,
  showPlayers = false,
}: {
  paths: AbilityPath[]
  considered: number
  showPlayers?: boolean
}) {
  return (
    <ol className="ability-path-list">
      {paths.map((path) => (
        <li key={path.abilities.map((a) => a.ability_id).join('-')}>
          <span className="skill-seq">
            {path.abilities.map((ability, i) => (
              <span key={ability.ability_id} className="skill-ability">
                {i > 0 && (
                  <span className="skill-arrow" aria-hidden="true">
                    →
                  </span>
                )}
                <Ability ability={ability} />
              </span>
            ))}
          </span>
          <span className="muted skill-count">
            {path.games} of {count(considered, 'game')} ({pct(path.share)})
            {showPlayers && `, ${count(path.players, 'player')}`}
          </span>
          {path.third && (
            <span className="muted ability-path-third">
              Then most often {path.third.ability.ability_name}: {path.third.games} of the{' '}
              {count(path.third.considered, 'game')} that maxed a third
            </span>
          )}
        </li>
      ))}
    </ol>
  )
}

function Ability({ ability }: { ability: SkillAbility }) {
  return (
    <span className="skill-ability">
      <HeroIcon name={ability.ability_name} url={ability.image_url} />
      <span className="skill-ability-name">{ability.ability_name}</span>
    </span>
  )
}

function LeftOut({ short, unknown }: { short: number; unknown: number }) {
  const parts = [
    short > 0 && `${count(short, 'game')} with fewer than two abilities maxed`,
    unknown > 0 && `${count(unknown, 'game')} where it isn’t known which was maxed first`,
  ].filter(Boolean)
  return parts.length === 0 ? null : <p className="muted">Left out: {parts.join('; ')}.</p>
}

function TimingTable({ rows }: { rows: AbilityTiming[] }) {
  const compared = rows.some((row) => row.population !== null)
  return (
    <>
      <p className="muted">
        Typical game time (median) an ability is unlocked and maxed. A maxed time covers only the
        games that got that far, so it leans toward longer matches.
      </p>
      <div className="table-scroll">
        <table className="data-table">
          <thead>
            <tr>
              <th className="col-hero">Ability</th>
              <th>You unlock it</th>
              {compared && <th>Others unlock it</th>}
              <th>You max it</th>
              {compared && <th>Others max it</th>}
            </tr>
          </thead>
          <tbody>
            {rows.map(({ ability, you, population }) => (
              <tr key={ability.ability_id}>
                <td className="col-hero">
                  <Ability ability={ability} />
                </td>
                <TimeCell time={you.unlocked} />
                {population && <TimeCell time={population.unlocked} />}
                <TimeCell time={you.maxed} />
                {population && <TimeCell time={population.maxed} />}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  )
}

// An unknown time is a dash with its count, never 0:00.
function TimeCell({ time }: { time: TypicalTime }) {
  const tooFew = time.median_s === null && time.games > 0
  return (
    <td>
      <span className="sample">
        <span className="sample-main">{fmtClock(time.median_s)}</span>
        <span className="sample-sub">
          {count(time.games, 'game')}
          {tooFew && ', too few'}
        </span>
      </span>
    </td>
  )
}
