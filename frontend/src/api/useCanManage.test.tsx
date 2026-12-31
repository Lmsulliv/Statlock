import { screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { anonMe } from '../test/fixtures'
import { mockFetch, renderWithProviders } from '../test/renderWithProviders'
import { useRunsServer } from './useCanManage'

vi.mock('../config', () => ({ isOwner: true }))

function Answer() {
  return <p>{String(useRunsServer())}</p>
}

describe('useRunsServer in local mode, without login', () => {
  afterEach(() => vi.unstubAllGlobals())

  it.each([
    ['the API answers', anonMe],
    ['the API is down', () => new Response('', { status: 500 })],
  ])('is true when %s', async (_, me) => {
    mockFetch({ '/api/auth/me': me })
    const { client } = renderWithProviders(<Answer />)
    await vi.waitFor(() => expect(client.getQueryState(['me'])?.fetchStatus).toBe('idle'))
    expect(screen.getByText('true')).toBeInTheDocument()
  })
})
