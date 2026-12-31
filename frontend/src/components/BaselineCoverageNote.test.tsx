import { screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { StoredCoverage } from '../api/types'
import { scopeFromParams } from '../scope/useScope'
import { mockFetch, renderWithProviders } from '../test/renderWithProviders'
import { BaselineCoverageNote } from './BaselineCoverageNote'

const complete: StoredCoverage = { all_time_from_eras: false, since: null, eras: 1, missing: [] }
const rank = (tier: number, name: string, eras: number) => ({
  badge_min: tier * 10, badge_max: tier * 10 + 9, name, earlier_name: null, renamed_at: null, eras,
})

function open(items: StoredCoverage) {
  const fetched = mockFetch({ '/api/baseline-coverage': { matchups: complete, items } })
  const view = renderWithProviders(
    <BaselineCoverageNote scope={scopeFromParams(new URLSearchParams())} kind="items" />,
  )
  return { ...view, fetched }
}

describe('BaselineCoverageNote', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('says what all-time adds up and which ranks are missing, and where', async () => {
    open({
      all_time_from_eras: true, since: '2025-02-25T00:00:00Z', eras: 31,
      missing: [rank(1, 'Initiate', 28), rank(2, 'Seeker', 28), rank(5, 'Mystic', 2)],
    })
    const note = await screen.findByText(/^The baseline adds up 31 eras since/)
    expect(note).toHaveTextContent('because the all-time numbers are incomplete.')
    expect(note).toHaveTextContent(
      'Not fetched yet: Initiate to Seeker (28 of 31 eras), Mystic (2 of 31 eras).')
  })

  it('says nothing about a complete baseline', async () => {
    const { container, fetched } = open(complete)
    await vi.waitFor(() => expect(fetched).toHaveBeenCalled())
    expect(container).toBeEmptyDOMElement()
  })
})
