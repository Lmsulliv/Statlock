# Slice rules

These apply to every feature slice. CLAUDE.md still applies in full; this file adds the loop for one slice and the limits on its scope.

## Order of work

1. Baseline. Run the checks below before changing anything and note any failures that already exist, so they are not confused with failures this slice causes.
2. Read. Read the spec sections and code the prompt names. The prompt's notes about the code came from a quick read and may be wrong or out of date. Where they disagree with what you find, trust the code and tell me.
3. Propose, then stop. In chat only, give me: the spec amendment (which doc, which section, the wording of each new acceptance scenario), the files you expect to touch, any schema or API contract change, and anything in the prompt you would do differently or think is a mistake. Then wait for my go-ahead. Do not edit files before it.
4. Build. Write the spec amendment, then a failing test for each new acceptance scenario, then the implementation.
5. Check. From the repo root: cargo test --workspace. In frontend/: npm run typecheck, then npm test. Fix anything this slice broke. If a test looks wrong, tell me instead of changing it to pass.
6. Report. Give the PR-style summary CLAUDE.md asks for, plus: every file changed, each new acceptance scenario with the test that covers it, how I can see the change in the running app, and a list headed Not done / noticed.
7. Leave everything uncommitted. No git add, commit, push, stash, or branch changes. I review the diff and commit myself.

## Scope

- Build what the prompt's In scope list names and nothing else. The Out of scope list is work planned for another slice, so leave it alone even where it is adjacent or easy.
- A bug or improvement you find outside the slice goes in Not done / noticed. Do not fix it here.
- No refactors, renames, or file moves beyond what the slice needs. Match the pattern already used in the file you are editing.
- No new runtime dependencies. If the slice seems to need one, stop and ask.
- A slice that is turning out much larger than its prompt suggests is a reason to stop and tell me, with a proposal for how to split it.

## Project constraints that matter most here

- Statistics math goes in crates/stats with its own tests. The API passes results through and the frontend renders them without computing anything.
- Schema changes are a new numbered file in db/migrations/, registered in crates/tracker/src/migrate.rs (each step runs in one transaction, so no BEGIN or COMMIT in the file), and documented in docs/data-model.md in the same slice. Migrations are additive unless I agree otherwise.
- Any deadlock-api field, endpoint, or parameter that is not already in docs/api-findings.md needs a spike and an api-findings entry before code depends on it. A spike is a small Rust program in crates/spikes/examples/ (copy get.rs) that sends every request through `spikes::get`, so the shared rate limit holds; never call an HTTP library directly. Run it alone with `cargo run -p spikes --example <name>`, from the folder the worker runs in or with DEADLOCK_STATE_DIR set to the worker's; anything built with tests refuses live addresses. The Python programs in spikes/ are kept as records. Tell me before running a spike that makes live requests, and say how many requests it will make.
- The web process never calls the external API. Only the ingestion worker does.
- The presentation rules in docs/presentation-spec.md apply to every number this slice adds: a sample size is visible, the scope that produced it is printed, colour means significance and never magnitude, and an unknown value is null and never rendered as zero.
- New API fields are additive. Do not rename or remove fields that existing screens read.