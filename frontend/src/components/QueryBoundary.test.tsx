import { useQuery } from '@tanstack/react-query'
import { screen } from '@testing-library/react'
import { describe, expect, it } from 'vitest'
import { ApiError, PROFILE_UNAVAILABLE } from '../api/client'
import { renderWithProviders } from '../test/renderWithProviders'
import { QueryBoundary } from './QueryBoundary'

function Failing({ error }: { error: Error }) {
  const query = useQuery<string>({
    queryKey: ['failing', error.message],
    queryFn: () => Promise.reject(error),
  })
  return <QueryBoundary query={query}>{(data) => <p>{data}</p>}</QueryBoundary>
}

describe('QueryBoundary', () => {
  it('names a private profile instead of blaming the backend (scenario 25)', async () => {
    // A non-owner who added a private account and scoped the owner app to it.
    const error = new ApiError(404, 'Request failed (404)', PROFILE_UNAVAILABLE)
    renderWithProviders(<Failing error={error} />)

    expect(await screen.findByText('This profile isn’t available.')).toBeInTheDocument()
    expect(screen.queryByText(/Couldn.t reach the API/)).not.toBeInTheDocument()
  })

  it('keeps the backend hint for any other 404', async () => {
    renderWithProviders(<Failing error={new ApiError(404, 'Request failed (404)', 'Not found')} />)
    expect(await screen.findByText(/Couldn.t reach the API/)).toBeInTheDocument()
  })
})
