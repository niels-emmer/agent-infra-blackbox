# Threat model — blackbox

Scope: a LAN-only, bearer-token-protected ledger of agent runs (OpenCode session metadata) and changes (commits, PRs, CI, deploys, notes), with CLI sync helpers reading a local OpenCode SQLite DB and git repos.

## Assets
- The bearer token (full read/write over the ledger).
- Run records (session titles, directories, model, token/cost totals) and change records (commit messages, file lists, PR/CI/deploy notes) — internal operational data.
- Spend/token numbers used for cost reporting.
- Availability (ledger DB).

## Trust boundaries
- Internet ↔ LAN: not exposed; compose binds `192.168.101.252:8793` only, no NPM.
- Agents / CLIs ↔ blackbox: bearer on every path except `GET /healthz`; fail-closed token; constant-time compare.
- Local machine ↔ CLI: `sync-opencode` opens `opencode.db` read-only and uploads only session metadata/titles/counts — never message content. `sync-git` runs `git log`/`git show` on the named repo.
- Container ↔ host: non-root uid 10001, read_only rootfs, cap_drop ALL, no-new-privileges.

## STRIDE

| Threat | Vector | Mitigation |
| --- | --- | --- |
| Spoofing | Unauthorized ingest or read | Bearer required on every route except `/healthz`; constant-time compare; fail-closed token; 0600 env files. |
| Tampering | Forged run/change records by a token holder | Single token is the trust anchor; upserts are idempotent by `run_uid`/`change_uid`; `is_ai`/`actor` are client-declared. No integrity signing — AR-1. |
| Repudiation | Who recorded what | Records store `actor`/`host`/`harness`/`at` as declared by the client; no per-agent identities — AR-1. |
| Information disclosure | Ledger read by non-holders; secrets in records | Token gated; never logged; CLI uploads session metadata only (title, directory, model, token/cost counters, tool-call count) — no message bodies, no prompts. DB content may still be sensitive — AR-3. |
| Denial of service | Huge payloads, huge meta, expensive queries | Body cap 1 MiB; `meta` ≤16 384 bytes; `limit` caps (500/200); `who_touched` scans at most 2000 commit rows; `mem_limit`/`pids_limit`/`cpus`. No rate limit — AR-2. |
| Elevation | — | No shell/file endpoints; no dynamic SQL (bound parameters only; dynamic `IN` not used here — fixed `?N IS NULL OR col = ?N` predicates); container isolated. |

## Accepted risks
- **AR-1** — single shared bearer token; `actor`, `is_ai` and `cost_usd` are client-declared, so the ledger is accurate for honest clients, not adversarial ones.
- **AR-2** — no rate limiting; a token holder can grow the DB and CPU with syncs/queries (bounded by container limits and the 2000-row `who_touched` scan).
- **AR-3** — run summaries include OpenCode session titles and directory paths; commit `meta.files` lists repo paths. The DB is INTERNAL data; no encryption at rest beyond the host's volume.
- **AR-4** — token/cost figures come from OpenCode's own accounting at sync time; not billing-grade, and a session is re-upserted with its latest values on each sync.
- **AR-5** — `sync-git` executes `git` with the repo path and SHAs read from git's own output (hex); no shell interpolation, no user-supplied `--format`. `sync-opencode --db` rejects `file:` URIs (bundled SQLite is built with SQLITE_USE_URI, so a URI would otherwise resolve to another path/mode).
- **AR-6** — no retention/prune; growth is bounded by real runs/commits because upserts are idempotent.
- **AR-7** — `who_touched` loads up to 2000 commit rows and parses `meta` JSON in memory per call (LAN-scale acceptable).

## Residual
No per-agent auth, no rate limiting, no encryption at rest, no retention policy, no integrity signatures.
