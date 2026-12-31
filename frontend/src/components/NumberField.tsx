import { useEffect, useState } from 'react'

// A whole-number input that can be typed in normally. Typing edits a local draft, so a
// half-typed number is neither rejected nor requested. Blur or Enter commits it, clamped;
// an empty field goes back to the current value.
export function NumberField({
  value,
  min,
  max = Infinity,
  onCommit,
  id,
  className,
}: {
  value: number
  min: number
  max?: number
  onCommit: (next: number) => void
  id?: string
  className?: string
}) {
  const [draft, setDraft] = useState(String(value))
  // The value can also change from outside, for example with the browser's Back button.
  useEffect(() => setDraft(String(value)), [value])

  const commit = () => {
    const typed = Math.round(Number(draft))
    const next =
      draft.trim() === '' || !Number.isFinite(typed)
        ? value
        : Math.min(max, Math.max(min, typed))
    setDraft(String(next))
    if (next !== value) onCommit(next)
  }
  return (
    <input
      type="number"
      id={id}
      className={className}
      min={min}
      max={Number.isFinite(max) ? max : undefined}
      step={1}
      value={draft}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === 'Enter') commit()
      }}
    />
  )
}
