const GIVE_UP_MS = 10_000
const USER_INPUT = ['wheel', 'touchstart', 'pointerdown', 'keydown']

// Scrolls to a section, and again each time the page changes height: the sections above
// it load later and push it down. Stops as soon as the user does anything, so it never
// fights them. Returns the function that stops it.
export function scrollWhileLoading(target: HTMLElement): () => void {
  // Optional call: jsdom (the test runner's DOM) doesn't implement it.
  const scroll = () => target.scrollIntoView?.({ block: 'start' })
  scroll()
  if (typeof ResizeObserver === 'undefined') return () => {}

  const observer = new ResizeObserver(scroll)
  // Not <body>: it is as tall as the window, whatever the page holds.
  observer.observe(target.closest('.app') ?? document.body)
  const stop = () => {
    observer.disconnect()
    clearTimeout(timer)
    USER_INPUT.forEach((name) => window.removeEventListener(name, stop))
  }
  const timer = setTimeout(stop, GIVE_UP_MS)
  USER_INPUT.forEach((name) => window.addEventListener(name, stop, { passive: true }))
  return stop
}
