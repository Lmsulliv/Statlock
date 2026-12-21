import type { AnalysisState } from '../api/types'

// Plain-words names for why a known match isn't analyzed yet, shared by the
// coverage line's help text and Overview's recent-match rows so both say the
// same thing. The server decides the state; this only names it.
export const STATE_LABEL: Record<Exclude<AnalysisState, 'analyzed'>, string> = {
  queued: 'Queued',
  waiting_upstream: 'Waiting on deadlock-api',
  unavailable: 'Unavailable',
  not_queued: 'Not queued',
}

export const STATE_HELP: Record<Exclude<AnalysisState, 'analyzed'>, string> = {
  queued: 'Waiting its turn in Statlock’s queue. It will be analyzed shortly.',
  waiting_upstream:
    'deadlock-api hasn’t processed this match yet. Statlock retries about hourly, for up to two weeks.',
  unavailable:
    'deadlock-api couldn’t get this match’s data, usually because nobody in the match submitted it.',
  not_queued:
    'Statlock knows this match from the account’s history but never queued it for analysis. That gap is on Statlock’s side, not yours.',
}

// What a player can do about unavailable matches, matching the README's
// "Before you start: get your matches ingested".
export function UnavailableFix() {
  return (
    <>
      Run{' '}
      <a href="https://github.com/deadlock-api/deadlock-api-ingest" target="_blank" rel="noreferrer">
        deadlock-api-ingest
      </a>{' '}
      while you play, or use the{' '}
      <a href="https://deadlock-api.com/ingest-cache" target="_blank" rel="noreferrer">
        web upload
      </a>
      . Statlock retries unavailable matches automatically.
    </>
  )
}
