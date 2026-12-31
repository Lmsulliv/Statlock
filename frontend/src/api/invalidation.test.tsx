import { QueryClientProvider, QueryClient } from '@tanstack/react-query'
import { act, renderHook } from '@testing-library/react'
import type { ReactNode } from 'react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { mockFetch } from '../test/renderWithProviders'
import { useConfirmCandidate, useRenameName } from './queries'

function setup<T>(hook: () => T, keys: string[]) {
  const client = new QueryClient()
  keys.forEach((key) => client.setQueryData([key], {}))
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  )
  const { result } = renderHook(hook, { wrapper })
  const stale = (key: string) => client.getQueryState([key])?.isInvalidated
  return { result, stale }
}

describe('After a write', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('a rename also refreshes the name in the header', async () => {
    mockFetch({ '/api/accounts/1/name': {} })
    const { result, stale } = setup(useRenameName, ['me', 'accounts'])
    await act(() => result.current.mutateAsync({ accountId: 1, displayName: 'x' }))
    expect(stale('me')).toBe(true)
    expect(stale('accounts')).toBe(true)
  })

  it('confirming an era refreshes every number that depends on eras', async () => {
    mockFetch({ '/api/eras/candidates/7/confirm': {} })
    const { result, stale } = setup(useConfirmCandidate, ['eras', 'matchups', 'performance', 'item-page', 'me'])
    await act(() => result.current.mutateAsync(7))
    expect(['eras', 'matchups', 'performance', 'item-page'].map(stale)).toEqual([true, true, true, true])
    expect(stale('me')).toBe(false)
  })
})
