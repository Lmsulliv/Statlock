import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import type { ComponentProps } from 'react'
import { describe, expect, it } from 'vitest'
import { IntervalBar } from './IntervalBar'

// Slice 2.4 (presentation-spec scenario 64): plain numbers on screen, the exact
// ones on hover or keyboard focus.

const winRate: ComponentProps<typeof IntervalBar> = {
  winrate: 0.254,
  ciLow: 0.089,
  ciHigh: 0.532,
  globalRate: 0.514,
  games: 12,
  baselineGames: 48211,
  verdict: 'not_enough_data',
}

describe('IntervalBar details', () => {
  it.each(['hover', 'focus'])('gives exact bounds, baseline and both samples on %s', async (how) => {
    const user = userEvent.setup()
    render(<IntervalBar {...winRate} />)
    expect(screen.queryByRole('tooltip')).toBeNull()

    if (how === 'hover') await user.hover(screen.getByText('25%'))
    else await user.tab()

    const tip = screen.getByRole('tooltip')
    expect(tip).toHaveTextContent('You: 25.4% over 12 games')
    expect(tip).toHaveTextContent('95% interval: 8.9% to 53.2%')
    expect(tip).toHaveTextContent('Baseline: 51.4% over 48,211 games')
  })

  it('keeps the interval on screen without hovering', () => {
    render(<IntervalBar {...winRate} />)
    expect(screen.getByText(/CI 9%–53%/)).toBeInTheDocument()
  })

  it('uses the metric’s own units for a continuous metric', async () => {
    render(
      <IntervalBar
        {...winRate}
        winrate={6.25}
        ciLow={4.2}
        ciHigh={8.3}
        globalRate={5.5}
        games={1}
        baselineGames={540}
        domain={{ min: 0, max: 10 }}
        format={(x) => (x === null ? '—' : String(x))}
      />,
    )
    await userEvent.setup().tab()
    const tip = screen.getByRole('tooltip')
    expect(tip).toHaveTextContent('You: 6.25 over 1 game')
    expect(tip).toHaveTextContent('95% interval: 4.2 to 8.3')
    expect(tip).toHaveTextContent('Baseline: 5.5 over 540 games')
  })

  it('says there is no interval or baseline rather than showing blanks', async () => {
    render(
      <IntervalBar {...winRate} ciLow={null} ciHigh={null} globalRate={null} baselineGames={0} />,
    )
    await userEvent.setup().tab()
    const tip = screen.getByRole('tooltip')
    expect(tip).toHaveTextContent('95% interval: not enough games for one')
    expect(tip).toHaveTextContent('Baseline: none at this scope')
    expect(tip).not.toHaveTextContent('0 games')
  })
})
