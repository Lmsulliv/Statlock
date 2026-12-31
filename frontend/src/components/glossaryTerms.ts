// The four words every screen leans on, each defined once. The header's Glossary
// panel lists them all, and the interval bar's tooltip reuses its entry.
export const GLOSSARY = {
  verdict: {
    term: 'Verdict',
    meaning:
      'Our call on whether your number really differs from the baseline. Strength or ' +
      'Weakness means your whole interval sits on one side of it. Possible is a ' +
      'hint that isn’t confirmed. Gray means we can’t tell.',
  },
  interval: {
    term: 'Interval (CI)',
    meaning:
      'The range we’re 95% confident your true number falls in. More games make it narrower.',
  },
  baseline: {
    term: 'Baseline',
    meaning:
      'What your number is compared with. In most tables that is how other players did; on ' +
      'your hero list, hero records, sessions and recurring players it is your own overall ' +
      'win rate. Other players’ numbers are weighted to the heroes and eras you played, and ' +
      'their game count is what that mix is worth. In tables, ↑ means your number is above it and ↓ below it.',
  },
  scope: {
    term: 'Scope',
    meaning:
      'Which games are counted: the account, dates, ranks and other filters in the bar ' +
      'under the header. Change it and the numbers change with it.',
  },
}
