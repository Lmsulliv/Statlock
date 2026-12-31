// Small shared display formatters. Top-level src/ (like config.ts) because they
// are cross-screen presentation helpers, not data-fetching or table-cell logic.

// An id from the address bar: digits only, or NaN. Number() alone accepts "1e3" and "1.5".
export const parseId = (text: string | undefined): number => {
  const id = /^\d+$/.test(text ?? '') ? Number(text) : NaN
  return Number.isSafeInteger(id) ? id : NaN
}

// Game mode comes through as the raw API code; label it so a Street Brawl game
// isn't read as a ranked/Normal one. Unknown codes show the raw value.
export const gameModeLabel = (mode: string) =>
  mode === '1' ? 'Normal' : mode === '4' ? 'Street Brawl' : mode

// A date as the UTC day it falls on. The server's date windows are UTC days, so
// the viewer's timezone must not shift them to the day before.
const utcDay = (iso: string, withYear: boolean) =>
  new Date(iso).toLocaleDateString('en-US', {
    month: 'short', day: 'numeric', timeZone: 'UTC',
    ...(withYear ? { year: 'numeric' } : {}),
  })

// "Jul 10, 2026"
export const fmtDay = (iso: string) => utcDay(iso, true)

// "Nov 23 to Dec 23, 2026", with both years when they differ; a null end is now.
export const fmtDayRange = (from: string, to: string | null) => {
  if (to === null) return `${utcDay(from, true)} to now`
  const sameYear = from.slice(0, 4) === to.slice(0, 4)
  return `${utcDay(from, !sameYear)} to ${utcDay(to, true)}`
}

// In-match clock as m:ss — used for item buy times and the kill/death feed.
export const fmtClock = (seconds: number | null) => {
  if (seconds === null || !Number.isFinite(seconds)) return '—'
  const s = Math.max(0, Math.round(seconds))
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`
}

// Purchase-timing delta is plain seconds (personal avg minus global avg). Render
// it as a m:ss clock plus a direction word, since "3:40 later than average" is
// far more actionable than a signed number. It's independent of win rate.
export function fmtTiming(s: number | null): string {
  if (s === null) return '—'
  if (Math.round(s) === 0) return 'on avg'
  const total = Math.round(Math.abs(s))
  const clock = `${Math.floor(total / 60)}:${String(total % 60).padStart(2, '0')}`
  return `${clock} ${s > 0 ? 'later' : 'earlier'}`
}
