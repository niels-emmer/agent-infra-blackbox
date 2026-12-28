# Decision log — blackbox

## 2026-12-28 — agent usage contract (three layers)

- **Three layers, no cross-service coupling:** (1) MCP server `instructions`, tool descriptions and the `help` text carry the when-to-use triggers for every host that connects — universal, no install step; (2) `AGENT-USAGE.md` (a delimited `agent-infra:blackbox:start`/`end` block) plus the `INSTALL.md` prompt install the same rules as always-on global instructions (OpenCode `instructions` array file, or appended to `AGENTS.md`/`CLAUDE.md`), so the agent knows when to call the service before it has seen a tool description; (3) the repo's docs (`README.md`, `API.md`, `AGENTS.md`) point at it. Rejected: a shared cross-service contract file or a kit-level constant (couples five repos' release cadence for prose); relying on tool descriptions alone (an agent only sees them after deciding to look at the tool). Tests in `tests/dispatch.rs` assert the trigger phrases so the layers cannot drift.

## 2026-12-28 — run status from session idle state

- **`sync-opencode` status:** previously every non-archived session was written `open` even though `ended_at` was set (all 96 synced runs showed `open`). `session_v2` records how a run ended: `idle_outcome` (`succeeded` / `failed` / `interrupted`) and `time_idle`. Status now follows `time_archived` → `archived`, else `idle_outcome` verbatim (truncated to 40), else `time_idle` → `idle`, else `open` only when `time_updated` is within 24 h, otherwise `ended`. The 24 h fallback covers the ~963 pre-Sep-2026 sessions (and all legacy `session` rows) that predate idle tracking — leaving them `open` would falsely show them as live runs. Columns are probed with `PRAGMA table_info`. Rejected: inferring "ended" from `ended_at` alone (always set) or collapsing outcomes to `done` (loses failure/interrupt signal). Resync is idempotent and rewrites existing rows' status.

## 2026-12-26 — initial design

- **Two tables, upsert by uid:** `runs` keyed by `run_uid` (`opencode:<host>:<session_id>`), `changes` keyed by `change_uid` (`<kind>:<repo>:<sha>` when a sha is given, else `manual:<uuid>`). Makes every sync and `record_change` idempotent. Rejected: append-only event log (signalhub already does that); a separate table per change kind.
- **Change kinds:** `commit`, `pr`, `ci`, `deploy`, `note` enforced by a CHECK constraint. Runs and changes are queried separately (`runs`, `changes`) plus a merged `timeline`.
- **OpenCode sync:** read the SQLite DB directly, read-only (`SQLITE_OPEN_READ_ONLY`), from both `session` (v1) and `session_v2`; tool-call counts from `session_part.type='tool'` (v2) and `part.data.type='tool'` (v1, JSON extract); model normalised from JSON `{providerID,id}` to `provider/id`; timestamps ms → s. Only metadata leaves the machine — no message content. Rejected: parsing log files or calling the OpenCode API.
- **Git sync:** `sync-git <repo>` runs `git log` with `%H%x1f…%x1e` record separators and `git show --name-only` for files; `is_ai` is `[ai]` in subject/body; repo name from `origin` remote else directory name. Files go into `meta.files` which `who_touched` searches.
- **Control characters:** validation rejects control chars except `\n`, `\r`, `\t`. First smoke run caught multi-line commit bodies being rejected (`char::is_control` is true for newline) — fixed in the validator with a test asserting multi-line accepted and ESC rejected.
- **Cost:** `cost(since?, actor?)` sums runs with a per-actor `GROUP BY`; tokens_in/out and cost_usd only (no time-bucketed series in v1).
- **MCP surface:** `help`, `runs`, `changes`, `cost`, `who_touched`, `timeline`, `record_change` (7).
- **Kit:** `agent-infra-kit` `kit-v0.1.2` (`simple_http` used by the sync CLIs); container rust 1.91 → debian-bookworm-slim, uid 10001, read_only, cap_drop ALL, LAN-only bind; port 8793.
- **Mac routing quirk:** Rust binaries from the Mac shell cannot reach LAN IPs (dual-homed routing), so the sync CLIs cannot POST directly to the server from here; deployment docs document `--dry-run` piped to curl. Loopback sync verified locally.

## 2026-12-26 — security audit + verification

@security-auditor: **PASSED** — no blocking findings. Auth on every route except `GET /healthz` (fail-closed token, `MCP_TOKEN_FILE` wins, constant-time compare), all SQL bound (dynamic SQL only constant column lists), control-char/length/`meta` caps, 1 MiB body cap, `git` invoked without a shell, `opencode.db` opened read-only, container hardening, CI read-only permissions + cargo audit.

Advisories (non-blocking): rmcp `streamable_config(&[])` disables the Host check (LAN-only; a DNS-rebinding browser would still need the bearer token); REST `json_or_error` passes validation/SQLite messages to clients; `sync-opencode --db` accepted `file:` URIs — **fixed**: bundled SQLite is compiled with `SQLITE_USE_URI`, so the path is now explicitly rejected if it starts with `file:` (test `db_path_is_not_treated_as_a_uri`); SHA passed to `git show` comes from `%H` hex; `meta` stored unvalidated (≤16 KB); tag-pinned CI actions and base image tags.

Smoke caught a real bug before deploy: `char::is_control` is true for `\n`, so multi-line commit bodies were rejected — validator now allows `\n \r \t` and still rejects terminal escapes (test added).

Local smoke (loopback): healthz, 7 tools, sync-git agent-infra (7 commits, all `is_ai`), sync-opencode (95 runs, 7 days) both idempotent on re-run; cost totals, timeline merge, who_touched all correct. Deployed on server 192.0.2.10:8793; seeded via `--dry-run` piped to curl (Rust cannot reach LAN IPs from the Mac shell).
