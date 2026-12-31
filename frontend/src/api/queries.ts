import { keepPreviousData, useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { usePlayerPin } from '../player/PlayerContext'
import type { Scope } from '../scope/useScope'
import { deleteJson, fetchJson, postJson, putJson, scopeParams } from './client'
import { useBoundedPoll } from './polling'
import type {
  AccountCoverage,
  AccountName,
  AccountProgress,
  DeathPatternsResponse,
  ErasResponse,
  HeroRecordsResponse,
  HeroSkillOrder,
  Improvement,
  ItemListEntry,
  ItemPageResponse,
  ItemRow,
  ItemUse,
  LaningRow,
  MatchDetail,
  MatchupGame,
  MatchupRow,
  Me,
  Overview,
  PerformanceResponse,
  PlayedHero,
  PlayerProfile,
  PopularItems,
  ProfilePrivacy,
  Rank,
  RecurringPlayersResponse,
  RefreshResult,
  ScopeComparison,
  ScopeWindow,
  SyncStatus,
  TiltResponse,
  TrackedAccount,
  TrendsResponse,
} from './types'

// Every query whose answer depends on the account's matches, by the first part of its
// key. A new screen's query belongs here too, or it stays old when new data arrives.
export const SCOPED_QUERIES = [
  'overview',
  'hero-records',
  'heroes',
  'matchups',
  'matchup-games',
  'items',
  'popular-items',
  'item-use',
  'hero-skill-order',
  'performance',
  'laning',
  'trends',
  'death-patterns',
  'improvement',
  'tilt',
  'recurring-players',
  'match',
  'scope-window',
  'scope-comparison',
]

// Mark queries as out of date: those on screen refetch now, the others when next shown.
export function invalidate(qc: QueryClient, names: string[]) {
  names.forEach((name) => qc.invalidateQueries({ queryKey: [name] }))
}

// Each hook's query key embeds the scope params, so changing the scope produces
// a new key and TanStack Query refetches automatically. (More screens get their
// hooks here once their screens are built.)

export function useMatchups(scope: Scope) {
  const params = scopeParams(scope)
  return useQuery({
    queryKey: ['matchups', params],
    queryFn: () => fetchJson<MatchupRow[]>('/api/matchups', params),
  })
}

// The games behind one matchup row. Same scope params as the row, so the same games.
export function useMatchupGames(scope: Scope, enemyHeroId: number) {
  const params = scopeParams(scope)
  return useQuery({
    queryKey: ['matchup-games', enemyHeroId, params],
    queryFn: () => fetchJson<MatchupGame[]>(`/api/matchups/${enemyHeroId}/games`, params),
    enabled: scope.heroId !== null,
  })
}

// Items for one chosen hero. hero_id is required by the endpoint, so the query
// is gated with `enabled`: TanStack Query won't run the fetch until a hero is
// picked, which keeps us from sending an invalid request (and lets the screen
// show a "pick a hero" prompt instead of an error).
export function useItems(scope: Scope) {
  const params = scopeParams(scope)
  return useQuery({
    queryKey: ['items', params],
    queryFn: () => fetchJson<ItemRow[]>('/api/items', params),
    enabled: scope.heroId !== null,
  })
}

// Popular items on one hero that the player buys clearly less often.
export function usePopularItems(scope: Scope) {
  const params = scopeParams(scope)
  return useQuery({
    queryKey: ['popular-items', params],
    queryFn: () => fetchJson<PopularItems>('/api/popular-items', params),
    enabled: scope.heroId !== null,
  })
}

// The scope params that move the item page's population numbers. The personal-only ones
// are left out, so changing them doesn't refetch.
function populationParams(scope: Scope): Record<string, string> {
  const { account_id, hero_id, min_games, in_lane, ...params } = scopeParams(scope)
  return params
}

// Every named shop item, for the Items tab. Reference data, so it takes no scope and
// stays fresh for the visit.
export function useItemList() {
  return useQuery({
    queryKey: ['item-list'],
    queryFn: () => fetchJson<ItemListEntry[]>('/api/item-list'),
    staleTime: Infinity,
  })
}

// What an item does, who buys it and when. Public: no account is needed, and none is
// sent unless a setting is relative to one ("since I came back", "one bracket above").
// Then it waits for the accounts list, so it doesn't first ask as a visitor.
export function useItemPage(scope: Scope, itemId: number) {
  const needsAccount = scope.dateWindow === 'since-return' || scope.compareTo !== null
  const { params, ready } = usePublicParams(scope, populationParams(scope), needsAccount)
  return useQuery({
    queryKey: ['item-page', itemId, params],
    queryFn: () => fetchJson<ItemPageResponse>(`/api/items/${itemId}`, params),
    enabled: Number.isInteger(itemId) && ready,
  })
}

// Params for a public read, plus the account when a setting is relative to one. Not ready
// until the accounts list has said which account that is.
function usePublicParams(scope: Scope, params: Record<string, string>, needsAccount: boolean) {
  const accounts = useAccounts()
  const accountId = useEffectiveAccountId(scope)
  return {
    params: needsAccount && accountId !== null ? { ...params, account_id: String(accountId) } : params,
    ready: !needsAccount || scope.accountId !== null || !accounts.isPending,
  }
}

// One account's own use of an item, per hero. The caller passes the resolved account:
// without one there is nothing personal to ask for, so there is no request at all.
export function useItemUse(scope: Scope, itemId: number, accountId: number) {
  const params = { ...populationParams(scope), account_id: String(accountId) }
  return useQuery({
    queryKey: ['item-use', itemId, params],
    queryFn: () => fetchJson<ItemUse>(`/api/items/${itemId}/use`, params),
  })
}

// The scoped account's own skill order on one chosen hero: most common opening
// sequence + first-maxed ability, with a wins/losses split when each side clears
// the floor. hero_id is required, so gate the fetch on it like useItems.
export function useHeroSkillOrder(scope: Scope) {
  const params = scopeParams(scope)
  return useQuery({
    queryKey: ['hero-skill-order', params],
    queryFn: () => fetchJson<HeroSkillOrder>('/api/hero-skill-order', params),
    enabled: scope.heroId !== null,
  })
}

// Continuous-metric performance per hero and overall, each vs a live population
// baseline. Account-wide (no hero_id gate); scope drives the refetch like matchups.
export function usePerformance(scope: Scope) {
  const params = scopeParams(scope)
  return useQuery({
    queryKey: ['performance', params],
    queryFn: () => fetchJson<PerformanceResponse>('/api/performance', params),
  })
}

// Early-game (laning) report: net worth / last hits / denies at the lane-end mark
// per hero and overall, each vs the live population. Same shape as performance.
export function useLaning(scope: Scope) {
  const params = scopeParams(scope)
  return useQuery({
    queryKey: ['laning', params],
    queryFn: () => fetchJson<LaningRow[]>('/api/laning', params),
  })
}

// Performance over time: win rate + continuous metrics as a chronological
// series. The view toggles (rolling vs calendar, the window width, week vs
// month) are UI state, not scope, so they're passed in separately and folded
// into both the request params and the query key (so toggling refetches).
export interface TrendsParams {
  mode: 'rolling' | 'calendar'
  granularity: 'week' | 'month'
  windowGames: number
}

export function useTrends(scope: Scope, opts: TrendsParams) {
  const params = {
    ...scopeParams(scope),
    mode: opts.mode,
    granularity: opts.granularity,
    window_games: String(opts.windowGames),
  }
  return useQuery({
    queryKey: ['trends', params],
    queryFn: () => fetchJson<TrendsResponse>('/api/trends', params),
  })
}

// Death patterns: which enemy heroes kill you most (raw counts + games faced)
// and how your deaths distribute over the game timeline vs a live population
// baseline. Account-wide; scope drives the refetch like performance.
export function useDeathPatterns(scope: Scope) {
  const params = scopeParams(scope)
  return useQuery({
    queryKey: ['death-patterns', params],
    queryFn: () => fetchJson<DeathPatternsResponse>('/api/death-patterns', params),
  })
}

// Under a /player pin the request carries nudge=false, so the server skips its
// discovery-request write: an anonymous visitor's read never writes.
export function useOverview(scope: Scope) {
  const pin = usePlayerPin()
  const params = pin ? { ...scopeParams(scope), nudge: 'false' } : scopeParams(scope)
  return useQuery({
    queryKey: ['overview', params],
    queryFn: () => fetchJson<Overview>('/api/overview', params),
  })
}

// One match's detail, reached by clicking a recent-match row. accountId is the
// "you" perspective (carried from the current scope) so the highlighted player
// and the shown purchases match whichever account's Overview the click came from.
export function useMatchDetail(matchId: number, accountId: number | null) {
  return useQuery({
    queryKey: ['match', matchId, accountId],
    queryFn: () =>
      fetchJson<MatchDetail>(
        `/api/matches/${matchId}`,
        accountId !== null ? { account_id: String(accountId) } : undefined,
      ),
    enabled: Number.isFinite(matchId),
  })
}

export function useImprovement(scope: Scope) {
  const params = scopeParams(scope)
  return useQuery({
    queryKey: ['improvement', params],
    queryFn: () => fetchJson<Improvement>('/api/improvement', params),
  })
}

// Session-index and loss-streak performance for the scoped account.
export function useTilt(scope: Scope) {
  const params = scopeParams(scope)
  return useQuery({
    queryKey: ['tilt', params],
    queryFn: () => fetchJson<TiltResponse>('/api/tilt', params),
  })
}

// Recurring teammates (win rate with) and opponents (win rate against) for the
// scoped account. scopeParams already carries hero_id, so the per-hero baseline
// follows the global "my hero" filter automatically.
export function useRecurringPlayers(scope: Scope) {
  const params = scopeParams(scope)
  return useQuery({
    queryKey: ['recurring-players', params],
    queryFn: () => fetchJson<RecurringPlayersResponse>('/api/recurring-players', params),
  })
}

// The worker's heartbeat. `pollMs` makes a screen follow it: the Accounts screen closely,
// so a fresh import's queue depth moves, and the header pill slowly.
export function useSyncStatus(pollMs: number | false = false, limitMs?: number) {
  return useQuery({
    queryKey: ['sync-status'],
    queryFn: () => fetchJson<SyncStatus>('/api/sync-status'),
    refetchInterval: useBoundedPoll<SyncStatus>(() => pollMs, limitMs),
  })
}

// Onboarding progress for one account, polled while a fresh import ingests: every 5s
// during the short prioritized window, every 15s during the long backfill. `known: 0`
// also keeps the poll going, because the first answer usually comes before the worker
// has looked the account up. Deferred rows can sit for days, so they don't. `enabled`
// gates the fetch until we know which account to ask about (null = none resolved yet).
export function useAccountProgress(accountId: number | null) {
  return useQuery({
    queryKey: ['account-progress', accountId],
    queryFn: () => fetchJson<AccountProgress>(`/api/accounts/${accountId}/progress`),
    enabled: accountId !== null,
    refetchInterval: useBoundedPoll<AccountProgress>((d) => {
      if (d && d.prioritized_pending > 0) return 5000
      return !d || d.known === 0 || d.backfill_pending > 0 ? 15000 : false
    }),
  })
}

// How complete an account's data is, for the coverage line under the printed
// scope (and the last-synced line beside it). Side-effect-free server-side, so
// it is safe on the public /player route. It re-polls every 15s while matches are
// still queued (the drain is working through them) or while a discovery request
// waits for the worker (so the new sync time shows up once it lands);
// waiting/unavailable rows can sit for days, so they don't keep the poll alive.
// `enabled` waits until the account is resolved.
export function useAccountCoverage(accountId: number | null) {
  return useQuery({
    queryKey: ['account-coverage', accountId],
    queryFn: () => fetchJson<AccountCoverage>(`/api/players/${accountId}/coverage`),
    enabled: accountId !== null && Number.isFinite(accountId),
    refetchInterval: useBoundedPoll<AccountCoverage>((d) =>
      (d?.queued ?? 0) > 0 || d?.discovery_requested ? 15000 : false,
    ),
  })
}

// The owner's Refresh (POST, owner-gated server-side): files a discovery request
// for the worker. A 202 means a request now waits in the mailbox, so we mark the
// cached coverage as requested (that's the server's answer, not a guess: the
// queued note shows at once and the 15s poll starts), then refetch to confirm.
export function useRequestRefresh(accountId: number) {
  const qc = useQueryClient()
  const key = ['account-coverage', accountId]
  return useMutation({
    mutationFn: () => postJson<RefreshResult>(`/api/accounts/${accountId}/refresh`),
    onSuccess: () => {
      qc.setQueryData<AccountCoverage>(key, (old) =>
        old ? { ...old, discovery_requested: true } : old,
      )
      qc.invalidateQueries({ queryKey: key })
    },
  })
}

// The dates the scope's preset means right now, for the printed scope. Only the
// account, eras and preset affect it, so the key uses just those. The scope bar
// never unmounts, so without the interval a tab left open would keep printing
// yesterday's dates while newly opened screens fetch today's numbers.
export function useScopeWindow(scope: Scope) {
  const params = scopeParams(scope)
  const key = {
    account_id: params.account_id,
    era_ids: params.era_ids,
    date_window: params.date_window,
  }
  return useQuery({
    queryKey: ['scope-window', key],
    queryFn: () => fetchJson<ScopeWindow>('/api/scope-window', params),
    enabled: scope.dateWindow !== null,
    refetchInterval: 5 * 60 * 1000,
  })
}

// Who the baselines describe when comparing with the bracket above, for the
// printed scope and the baseline headings. Not requested at the default setting.
export function useScopeComparison(scope: Scope) {
  const params = scopeParams(scope)
  return useQuery({
    queryKey: ['scope-comparison', params],
    queryFn: () => fetchJson<ScopeComparison>('/api/scope-comparison', params),
    enabled: scope.compareTo !== null,
  })
}

export function useEras() {
  return useQuery({
    queryKey: ['eras'],
    queryFn: () => fetchJson<ErasResponse>('/api/eras'),
  })
}

// Confirm or dismiss a pending era candidate. A "mutation" is TanStack Query's wrapper for
// a write: it tracks pending/error state and runs onSuccess. Either one changes the era
// list and the pending count (the sync status and Overview's banner). Confirming also
// re-bins every match, so each number that a scope with eras produced is out of date.
function useCandidateMutation(action: 'confirm' | 'dismiss', changed: string[]) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (candidateId: number) =>
      postJson(`/api/eras/candidates/${candidateId}/${action}`),
    onSuccess: () => invalidate(qc, ['eras', 'sync-status', ...changed]),
  })
}

export const useConfirmCandidate = () =>
  useCandidateMutation('confirm', [...SCOPED_QUERIES, 'ranks', 'item-page'])
export const useDismissCandidate = () => useCandidateMutation('dismiss', ['overview'])

// Rank tiers (name + color + derived badge art) for the rank-range selector and the
// printed scope, named for the eras the scope covers. The previous names stay up while a
// new selection loads, so the selector doesn't flash empty. Public, like useItemPage.
export function useRanks(scope: Scope) {
  const { era_ids, date_window } = scopeParams(scope)
  const { params, ready } = usePublicParams(
    scope,
    { ...(era_ids && { era_ids }), ...(date_window && { date_window }) },
    scope.dateWindow === 'since-return',
  )
  return useQuery({
    queryKey: ['ranks', params],
    queryFn: () => fetchJson<Rank[]>('/api/ranks', params),
    enabled: ready,
    placeholderData: keepPreviousData,
  })
}

// ── Authentication ───────────────────────────────────────────────────────────

// The viewer's identity (Steam login state). The account switcher and management
// nav key off this. staleTime: Infinity because login/logout are full-page
// navigations (a Steam redirect; a logout reload), so this refetches on load.
export function useMe() {
  return useQuery({
    queryKey: ['me'],
    queryFn: () => fetchJson<Me>('/api/auth/me'),
    staleTime: Infinity,
  })
}

// The public profile header for the shareable /player/:accountId route (and the
// friendly "not tracked here" fallback). `enabled` guards against a non-numeric
// path param (Number('abc') is NaN): we skip the fetch and let the caller show
// the friendly page. staleTime is generous — a profile name/rank rarely changes
// within a visit.
export function usePlayerProfile(accountId: number) {
  return useQuery({
    queryKey: ['player-profile', accountId],
    queryFn: () => fetchJson<PlayerProfile>(`/api/players/${accountId}/profile`),
    enabled: Number.isFinite(accountId),
    staleTime: 5 * 60 * 1000,
  })
}

// Log out (revoke the session) then hard-reload to the root, so all per-user data
// refetches as anonymous and the cleared cookies take effect. A full reload is the
// simplest correct reset for cookie-based auth.
export function useLogout() {
  return useMutation({
    mutationFn: () => postJson<void>('/api/auth/logout'),
    onSuccess: () => window.location.assign('/'),
  })
}

// Tracked accounts for the ScopeBar's account switcher and the Accounts screen.
// staleTime: Infinity because the list rarely changes within a session; the
// add/rename mutations below invalidate ['accounts'] to force a refetch when it
// does (invalidation overrides staleTime).
export function useAccounts() {
  return useQuery({
    queryKey: ['accounts'],
    queryFn: () => fetchJson<TrackedAccount[]>('/api/accounts'),
    staleTime: Infinity,
  })
}

// The account the current scope actually resolves to: the explicitly chosen one,
// else the self account (what the server defaults to when account_id is absent).
// The progress endpoint is keyed by id and can't take "null = self", so screens
// that show progress resolve the id here first. Returns null until the accounts
// list loads or when there is no self account yet.
export function useEffectiveAccountId(scope: Scope): number | null {
  const accounts = useAccounts()
  if (scope.accountId !== null) return scope.accountId
  return accounts.data?.find((a) => a.is_self)?.account_id ?? null
}

// Import a tracked account (the owner-gated POST /api/accounts). The server only
// records the account and returns 202; the worker ingests later, so on success
// we refresh the accounts list and the sync-status badge (queue depth bumps as
// the worker discovers matches). Mirrors useCandidateMutation's invalidation.
export function useAddAccount() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (body: { account_id: string; display_name?: string }) =>
      postJson<TrackedAccount>('/api/accounts', body),
    onSuccess: () => {
      invalidate(qc, ['accounts', 'sync-status', 'account-progress', 'account-coverage'])
    },
  })
}

// Everywhere a resolved name shows: the accounts list, the header (your own), the
// recurring players and any open match.
const invalidateNames = (qc: QueryClient) =>
  invalidate(qc, ['accounts', 'me', 'recurring-players', 'match'])

// Set a manual label for any account (the owner-gated namer, PUT). Works for
// untracked co-players/opponents too, which is the point.
export function useRenameName() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: ({ accountId, displayName }: { accountId: number; displayName: string }) =>
      putJson<AccountName>(`/api/accounts/${accountId}/name`, { display_name: displayName }),
    onSuccess: () => invalidateNames(qc),
  })
}

// Clear a manual label (DELETE), reverting the name to the Steam persona then the
// bare id. Idempotent server-side, so it is safe even when no label was set.
export function useClearName() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (accountId: number) =>
      deleteJson<AccountName>(`/api/accounts/${accountId}/name`),
    onSuccess: () => invalidateNames(qc),
  })
}

// Make the viewer's own profile private, or public again. The API allows only
// the account's verified Steam owner (403 otherwise). Refetches /me so the menu
// shows the stored state.
export function useSetProfilePrivacy() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: ({ accountId, isPrivate }: { accountId: number; isPrivate: boolean }) =>
      putJson<ProfilePrivacy>(`/api/accounts/${accountId}/privacy`, { private: isPrivate }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ['me'] }),
  })
}

// Per-hero win/loss records (games, Wilson interval, verdict vs the account's
// own overall rate). Feeds the Heroes list and the Overview hero cards; the
// most-played default on /heroes is derived from these rows client-side (a
// sort, not a statistic).
export function useHeroRecords(scope: Scope) {
  const params = scopeParams(scope)
  return useQuery({
    queryKey: ['hero-records', params],
    queryFn: () => fetchJson<HeroRecordsResponse>('/api/hero-records', params),
  })
}

// The heroes the account plays, for the "my hero" perspective picker. Depends
// only on account + game mode, so the key uses just those (not the full scope).
export function usePlayedHeroes(scope: Scope) {
  const params = scopeParams(scope)
  const key = { account_id: params.account_id, game_mode: params.game_mode }
  return useQuery({
    queryKey: ['heroes', key],
    queryFn: () => fetchJson<PlayedHero[]>('/api/heroes', params),
  })
}
