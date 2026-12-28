<!-- agent-infra:blackbox:start -->
# blackbox — when your agent should use it

blackbox is the durable ledger of what agents did, changed and cost. Runs and commits sync automatically every 15 min; **you** supply the signals it cannot infer.

## When to use

- **After opening/merging a PR, a CI result, a deploy, or a notable decision/note:** call `record_change(kind=pr|ci|deploy|note, repo, ref?, sha?, url?, title, summary, is_ai, ...)`. After a deploy, record `kind=deploy` with the URL and health result.
- **Before asking "what ran / what changed / what did it cost / who touched this path":** query `runs`, `changes`, `cost`, `who_touched(path)`, `timeline` instead of guessing or digging through shells and logs.
- **Do not** record runs or commits manually — they sync automatically every 15 min.

## Flow

1. Call `help` once to see the tool surface.
2. Do the work (PR, CI, deploy, decision).
3. `record_change` the signal it cannot infer.
4. Before answering a "what ran / changed / cost / who touched" question, query the ledger first.

## Rules

- Set `is_ai: true` for AI-authored work.
- `record_change` is idempotent by `change_uid` (or `<kind>:<repo>:<sha>`); safe to re-run.
- Never put secrets, tokens or personal data in `title`, `summary` or `meta`.
- Runs and commits sync automatically every 15 min; do not record those manually.

## If blackbox is not connected

Say blackbox is unavailable; do not invent ledger data.
<!-- agent-infra:blackbox:end -->
