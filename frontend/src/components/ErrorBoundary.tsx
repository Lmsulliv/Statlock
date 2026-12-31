import { Component, type ReactNode } from 'react'

// Catches an error thrown while rendering, which would otherwise blank the whole app.
// React only offers this to class components. `resetKey` is the current path: moving to
// another page clears the message.
export class ErrorBoundary extends Component<
  { resetKey?: string; children: ReactNode },
  { failed: boolean }
> {
  state = { failed: false }

  static getDerivedStateFromError() {
    return { failed: true }
  }

  componentDidUpdate(previous: { resetKey?: string }) {
    if (this.state.failed && previous.resetKey !== this.props.resetKey) {
      this.setState({ failed: false })
    }
  }

  render() {
    if (!this.state.failed) return this.props.children
    return (
      <div className="state-msg state-error" role="alert">
        <p>Something went wrong while showing this page.</p>
        <button type="button" className="btn" onClick={() => window.location.reload()}>
          Reload
        </button>
      </div>
    )
  }
}
