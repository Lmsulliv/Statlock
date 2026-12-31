import { useQuery } from '@tanstack/react-query'
import { act, fireEvent, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { ApiError, PROFILE_UNAVAILABLE } from '../api/client'
import { anonMe } from '../test/fixtures'
import { mockFetch, renderWithProviders } from '../test/renderWithProviders'
import { QueryBoundary } from './QueryBoundary'

function Failing({ error }: { error: Error }) {
  const query = useQuery<string>({
    queryKey: ['failing', error.message],
    queryFn: () => Promise.reject(error),
  })
  return <QueryBoundary query={query}>{(data) => <p>{data}</p>}</QueryBoundary>
}

const signedIn = (is_admin: boolean) => ({
  ...anonMe, auth_enabled: true, authenticated: true, is_admin,
})

describe('QueryBoundary', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('names a private profile instead of blaming the backend (scenario 25)', async () => {
    // A non-owner who added a private account and scoped the owner app to it.
    const error = new ApiError(404, 'Request failed (404)', PROFILE_UNAVAILABLE)
    renderWithProviders(<Failing error={error} />)

    expect(await screen.findByText('This profile isn’t available.')).toBeInTheDocument()
    expect(screen.queryByText(/Couldn.t reach the API/)).not.toBeInTheDocument()
  })

  it('says what the server said about any other refusal', async () => {
    mockFetch({ '/api/auth/me': signedIn(true) })
    renderWithProviders(<Failing error={new ApiError(404, 'x', 'Match not found')} />)
    expect(await screen.findByText('Match not found.')).toBeInTheDocument()
    expect(screen.queryByText(/localhost/)).not.toBeInTheDocument()
  })

  it('blames the link when its settings are invalid', async () => {
    renderWithProviders(<Failing error={new ApiError(422, 'x', null)} />)
    expect(await screen.findByText(/settings in this link aren’t valid/)).toBeInTheDocument()
  })

  it.each([
    ['a server error', new ApiError(500, 'x', null)],
    ['no connection', new TypeError('Failed to fetch')],
  ])('tells only the admin how to start the backend on %s', async (_, error) => {
    mockFetch({ '/api/auth/me': signedIn(false) })
    const visitor = renderWithProviders(<Failing error={error} />)
    expect(await screen.findByText(/Try again in a moment/)).toBeInTheDocument()
    await waitFor(() => expect(visitor.client.getQueryState(['me'])?.status).toBe('success'))
    expect(screen.queryByText(/statlock serve/)).not.toBeInTheDocument()
    visitor.unmount()

    mockFetch({ '/api/auth/me': signedIn(true) })
    renderWithProviders(<Failing error={error} />)
    expect(await screen.findByText(/statlock serve/)).toBeInTheDocument()
  })

  it('tries again on request', async () => {
    let up = false
    function Flaky() {
      const query = useQuery({
        queryKey: ['flaky'],
        queryFn: () => (up ? Promise.resolve('the data') : Promise.reject(new TypeError('x'))),
      })
      return <QueryBoundary query={query}>{(data) => <p>{data}</p>}</QueryBoundary>
    }
    renderWithProviders(<Flaky />)
    const button = await screen.findByRole('button', { name: 'Try again' })
    up = true
    fireEvent.click(button)
    expect(await screen.findByText('the data')).toBeInTheDocument()
  })

  it('keeps showing data when only its refresh failed', async () => {
    const { client } = renderWithProviders(<Refreshing />)
    expect(await screen.findByText('the data')).toBeInTheDocument()
    await act(() => client.invalidateQueries({ queryKey: ['refreshing'] }))
    expect(client.getQueryState(['refreshing'])?.status).toBe('error')
    expect(screen.getByText('the data')).toBeInTheDocument()
  })
})

let asked = 0
function Refreshing() {
  const query = useQuery({
    queryKey: ['refreshing'],
    queryFn: () => (asked++ === 0 ? Promise.resolve('the data') : Promise.reject(new TypeError('x'))),
  })
  return <QueryBoundary query={query}>{(data) => <p>{data}</p>}</QueryBoundary>
}
