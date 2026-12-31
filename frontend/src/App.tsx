import { NavLink, Route, Routes, matchPath, useLocation } from 'react-router-dom'
import { useCanEditEras, useCanManage } from './api/useCanManage'
import { AuthControls } from './components/AuthControls'
import { ErrorBoundary } from './components/ErrorBoundary'
import { Glossary } from './components/Glossary'
import { HeaderMenu } from './components/HeaderMenu'
import { NotFound } from './components/NotFound'
import { RedirectWithScope } from './components/RedirectWithScope'
import { NeedsAccount } from './components/SignedOutLanding'
import { SyncIndicator } from './components/SyncIndicator'
import { parseId } from './format'
import { PlayerProvider, useBasePath, withBasePath, type PlayerPin } from './player/PlayerContext'
import { PlayerGate } from './player/PlayerGate'
import { ScopeBar } from './scope/ScopeBar'
import { Accounts } from './screens/Accounts'
import { Eras } from './screens/Eras'
import { Heroes } from './screens/heroes/Heroes'
import { Improvement } from './screens/Improvement'
import { Insights } from './screens/insights/Insights'
import { ItemPage } from './screens/ItemPage'
import { Items } from './screens/Items'
import { MatchDetail } from './screens/MatchDetail'
import { Overview } from './screens/Overview'
import { Performance } from './screens/performance/Performance'

// Six tabs a first-time visitor can navigate cold. Management (the Accounts
// importer and Era manager) lives behind the header gear, not in the nav.
// Only Overview needs `end`: the other tabs light up for their sub-paths
// (/heroes/all, /items/500, /performance/laning, /insights/deaths) via prefix matching.
const NAV = [
  { to: '/', label: 'Overview', end: true },
  { to: '/heroes', label: 'Heroes', end: false },
  { to: '/items', label: 'Items', end: false },
  { to: '/performance', label: 'Performance', end: false },
  { to: '/insights', label: 'Insights', end: false },
  { to: '/improvement', label: 'Improvement', end: false },
]

export function App() {
  const { pathname } = useLocation()
  // A /player/:accountId/* path pins the app to that account and switches to the
  // public, read-only face (see PlayerContext). Any other path is the normal
  // owner-facing app (pin === null).
  const match = matchPath('/player/:accountId/*', pathname)
  const pin: PlayerPin | null = match
    ? { accountId: parseId(match.params.accountId), basePath: `/player/${match.params.accountId}` }
    : null

  return (
    <PlayerProvider pin={pin}>
      <AppChrome pin={pin} />
    </PlayerProvider>
  )
}

// The Heroes tab is the one screen with three columns (hero list, detail, and
// the section rail) and two wide data tables inside the middle one. At the
// app's usual 1100px cap the tables have ~550px to work with and scroll
// sideways at every viewport, which no amount of column trimming fixes. This
// gives that tab, and only that tab, room to lay its tables out flat.
// Path-based rather than a prop so it also covers /heroes/all and the
// /player/:id/heroes public mount.
const isWideScreen = (pathname: string) => /(^|\/)heroes(\/|$)/.test(pathname)

function AppChrome({ pin }: { pin: PlayerPin | null }) {
  const pinned = pin !== null
  // Carry the scope query string across navigation, so switching screens keeps
  // the active scope (and the URL stays bookmarkable on every screen).
  const { search, pathname } = useLocation()
  const base = useBasePath()

  return (
    <div className={isWideScreen(pathname) ? 'app app-wide' : 'app'}>
      {/* Soft light-green frame; purely decorative, never intercepts clicks. */}
      <div className="vignette" aria-hidden="true" />
      <header className="app-header">
        <div className="app-title">Deadlock Stat Tracker</div>
        <nav className="app-nav">
          {NAV.map((n) => (
            <NavLink
              key={n.to}
              to={{ pathname: withBasePath(base, n.to), search }}
              end={n.end}
              className={({ isActive }) => (isActive ? 'nav-link active' : 'nav-link')}
            >
              {n.label}
            </NavLink>
          ))}
        </nav>
        <div className="header-tools">
          <SyncIndicator />
          <Glossary />
          {/* No management surfaces on a public profile: the gear menu and login
              controls stay off under a pin (the API enforces writes regardless). */}
          {!pinned && <HeaderMenu />}
          {!pinned && <AuthControls />}
        </div>
      </header>

      {/* A /player address without a real id has no account to print a scope for. */}
      {!Number.isNaN(pin?.accountId) && <ScopeBar />}

      <main className="app-main">
        {/* Two mounts of the same screen table. The public profile route wraps it
            in PlayerGate (profile header + not-tracked fallback); everything else
            is the normal app. Descendant <Routes> in ScreenRoutes match the splat
            remainder, so one relative table serves both. */}
        <ErrorBoundary resetKey={pathname}>
          <Routes>
            {/* The two screens a private or untracked profile doesn't blank: the item list,
                and what an item does and who buys it, are not about the account. */}
            <Route
              path="/player/:accountId/items"
              element={
                <PlayerGate publicContent={<Items />}>
                  <Items />
                </PlayerGate>
              }
            />
            <Route
              path="/player/:accountId/items/:itemId"
              element={
                <PlayerGate publicContent={<ItemPage publicOnly />}>
                  <ItemPage />
                </PlayerGate>
              }
            />
            <Route
              path="/player/:accountId/*"
              element={
                <PlayerGate>
                  <ScreenRoutes />
                </PlayerGate>
              }
            />
            <Route path="/*" element={<ScreenRoutes />} />
          </Routes>
        </ErrorBoundary>
      </main>

      {/* Data-source attribution; deliberately on every screen, public or not. */}
      <footer className="app-footer">
        Data from{' '}
        <a href="https://deadlock-api.com" target="_blank" rel="noreferrer">
          deadlock-api.com
        </a>
        . Not affiliated with Valve.
      </footer>
    </div>
  )
}

// The screen route table, with paths RELATIVE to the current base so it serves
// both the normal app (mounted at "/*") and the public profile (mounted at
// "/player/:accountId/*") from one definition. React Router matches a descendant
// <Routes> against the parent splat remainder, so the same relative paths work
// under either mount.
function ScreenRoutes() {
  const canManage = useCanManage()
  const canEditEras = useCanEditEras()
  return (
    <Routes>
      <Route path="matches/:matchId" element={<MatchDetail />} />
      <Route path="items" element={<Items />} />
      <Route path="items/:itemId" element={<ItemPage />} />

      {/* The screens about one account. */}
      <Route element={<NeedsAccount />}>
        <Route path="" element={<Overview />} />
        <Route path="heroes" element={<Heroes />} />
        <Route path="heroes/all" element={<Heroes allHeroes />} />
        <Route path="performance" element={<Performance segment="overall" />} />
        <Route path="performance/laning" element={<Performance segment="laning" />} />
        <Route path="performance/trends" element={<Performance segment="trends" />} />
        <Route path="insights" element={<Insights />} />
        <Route path="insights/:section" element={<Insights />} />
        <Route path="improvement" element={<Improvement />} />
      </Route>

      {/* Legacy routes from the ten-tab layout redirect into the new structure,
          carrying the scope query string (and, under a pin, the base path) so old
          bookmarks and shared links keep rendering the same data. */}
      <Route path="matchups" element={<RedirectWithScope to="/heroes/all" />} />
      <Route path="laning" element={<RedirectWithScope to="/performance/laning" />} />
      <Route path="trends" element={<RedirectWithScope to="/performance/trends" />} />
      <Route path="deaths" element={<RedirectWithScope to="/insights/deaths" />} />
      <Route path="tilt" element={<RedirectWithScope to="/insights/sessions" />} />
      <Route path="recurring-players" element={<RedirectWithScope to="/insights/players" />} />

      {/* Management screens: the routes aren't registered unless the viewer can
          manage, or for the eras is the admin (never under a pin), so the Accounts
          importer and Era manager aren't reachable by URL either. The API still
          enforces the gate on every write. */}
      {canManage && <Route path="accounts" element={<Accounts />} />}
      {canEditEras && <Route path="eras" element={<Eras />} />}
      <Route path="*" element={<NotFound />} />
    </Routes>
  )
}
