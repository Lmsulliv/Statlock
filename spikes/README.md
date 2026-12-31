# Old API spikes

Throwaway Python programs that checked how deadlock-api behaves. What they found is in
docs/api-findings.md, which names the spike behind each finding.

Most need only Python's standard library. They make live requests, one every five
seconds at most (`_api.py`), and must not run while the worker does. Spikes 13, 14 and
15 also import the old Python backend: see scripts/README.md for how to get it.

These are historical: they are not maintained and need not run. New spikes are written
in Rust, in crates/spikes (docs/slice-rules.md).
