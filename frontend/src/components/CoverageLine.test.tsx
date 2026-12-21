import { screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { AccountCoverage } from '../api/types'
import { mockFetch, renderWithProviders } from '../test/renderWithProviders'
import { CoverageLine } from './CoverageLine'

// Acceptance scenarios 11-13 and 16 (docs/presentation-spec.md): the coverage
// line renders the server's counts and flags without computing anything.
function coverage(overrides: Partial<AccountCoverage> = {}): AccountCoverage {
  return {
    account_id: 1,
    tracked: true,
    known: 120,
    analyzed: 120,
    queued: 0,
    waiting_upstream: 0,
    unavailable: 0,
    not_queued: 0,
    complete: true,
    last_synced_at: null,
    discovery_requested: false,
    ...overrides,
  }
}

// account_id in the URL makes the scope resolve without the accounts list.
const ROUTE = '/?account_id=1'

async function renderLine(body: AccountCoverage) {
  mockFetch({ '/api/players/1/coverage': body })
  const view = renderWithProviders(<CoverageLine />, { route: ROUTE })
  const line = await screen.findByText(/^Coverage:/)
  return { ...view, line: line.closest('.scope-coverage') as HTMLElement }
}

describe('CoverageLine', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('shows the unavailable count with warning styling (scenario 11)', async () => {
    const { line } = await renderLine(
      coverage({ analyzed: 110, unavailable: 7, queued: 3, complete: false }),
    )
    expect(line).toHaveTextContent('Coverage: analyzed 110 of 120 known matches · 7 unavailable')
    expect(line).toHaveClass('coverage-warn')
    // Queued work is in progress, not a gap: it isn't on the line itself.
    expect(line).not.toHaveTextContent('queued')
  })

  it('reads as complete with no warning styling (scenario 12)', async () => {
    const { line } = await renderLine(coverage())
    expect(line).toHaveTextContent('Coverage: all 120 known matches analyzed')
    expect(line).not.toHaveClass('coverage-warn')
    expect(line).not.toHaveTextContent('unavailable')
  })

  it('names never-queued matches and warns (scenario 13)', async () => {
    const { line } = await renderLine(
      coverage({ analyzed: 113, not_queued: 7, complete: false }),
    )
    expect(line).toHaveTextContent('Coverage: analyzed 113 of 120 known matches · 7 not queued')
    expect(line).not.toHaveTextContent('unavailable')
    expect(line).toHaveClass('coverage-warn')
  })

  it('keeps in-progress work neutral', async () => {
    const { line } = await renderLine(
      coverage({ analyzed: 100, queued: 15, waiting_upstream: 5, complete: false }),
    )
    expect(line).toHaveTextContent('Coverage: analyzed 100 of 120 known matches')
    expect(line).not.toHaveClass('coverage-warn')
  })

  it('says an untracked account only has tracked players’ games (scenario 16)', async () => {
    const { line } = await renderLine(
      coverage({ tracked: false, known: 40, analyzed: 40, complete: true }),
    )
    expect(line).toHaveTextContent(
      "Coverage: 40 matches analyzed from tracked players' games; this account's own history isn't tracked here",
    )
    expect(line).not.toHaveClass('coverage-warn')
  })

  it('says so when nothing is known yet', async () => {
    const { line } = await renderLine(coverage({ known: 0, analyzed: 0, complete: false }))
    expect(line).toHaveTextContent('Coverage: no matches known yet')
    expect(line).not.toHaveClass('coverage-warn')
  })

  it('explains the breakdown and the deadlock-api limit in its help text', async () => {
    const { line } = await renderLine(
      coverage({ analyzed: 100, queued: 4, waiting_upstream: 3, unavailable: 2, not_queued: 11, complete: false }),
    )
    // The InfoTip opens on focus and portals its panel to <body>.
    ;(line.querySelector('.infotip') as HTMLElement).focus()
    const tip = await screen.findByRole('tooltip')
    expect(tip).toHaveTextContent('Queued for analysis: 4')
    expect(tip).toHaveTextContent('Waiting on deadlock-api: 3')
    expect(tip).toHaveTextContent('Unavailable: 2')
    expect(tip).toHaveTextContent('Not queued: 11')
    expect(tip).toHaveTextContent('all modes and eras')
    expect(tip).toHaveTextContent(
      "Statlock only knows about matches deadlock-api lists in this account's match history",
    )
  })
})
