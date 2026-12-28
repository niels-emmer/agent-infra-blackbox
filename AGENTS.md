# blackbox — working contract

Agent run & change ledger for agents: runs (OpenCode sessions), changes (commits/PRs/CI/deploys/notes), cost aggregation, path attribution, merged timeline; CLI sync helpers for OpenCode's SQLite DB and git repos. **MCP over Streamable HTTP + HTTP API, LAN-only, bearer-token protected.** No UI.

Suite context: `agent-infra` (https://github.com/niels-emmer/agent-infra); shared crate `agent-infra-kit` pinned in `Cargo.toml`.

## Commands

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
cargo run -- serve          # needs MCP_TOKEN (>=16 chars); PORT default 8793
```

CLI: `sync-opencode [--host …] [--db …] [--since …] [--base-url …] [--dry-run]` · `sync-git <repo> [--repo-name …] [--since …] [--limit N] [--base-url …] [--dry-run]` · `healthcheck` · `version`.

## Architecture map

- `src/store.rs` — SQLite `runs` + `changes` tables; `upsert_run` (by `run_uid`), `upsert_change` (by `change_uid` or `<kind>:<repo>:<sha>`), `list_runs`, `list_changes`, `cost` (totals + per-actor), `who_touched` (matches `meta.files`: exact / prefix / substring), `timeline` (merged, sorted). Text validation rejects control chars except `\n \r \t`; `meta` ≤ 16 KB.
- `src/server.rs` — `BlackboxServer` (rmcp `ServerHandler`), 7 tools (`help`, `runs`, `changes`, `cost`, `who_touched`, `timeline`, `record_change`); `INSTRUCTIONS` (MCP server instructions), `HELP` text, `tool_defs()` descriptions.
- `AGENT-USAGE.md` — the agent usage contract (when to call `record_change`, when to query the ledger), wrapped in `agent-infra:blackbox:start`/`end` markers so hosts can install it as always-on instructions.
- `src/sync.rs` — `git_log` (`git log --format=%H%x1f…`, files via `git show --name-only`), `commit_to_change` (`is_ai` from `[ai]` in subject/body), `opencode_runs` (read-only SQLite: `session` + `session_v2`, tool counts from `session_part.type` / `part.data.type`; status from `time_archived` / `idle_outcome` / `time_idle`, else `open` within 24 h or `ended`), `parse_model` (`{providerID,id}` JSON → `provider/id`), payload serialisers.
- `src/app.rs` — axum router: `/healthz` (open), `/openapi.json`, `/`, `/mcp`, `/v1/runs`, `/v1/changes`, `/v1/cost`, `/v1/timeline`, `/v1/who-touched` (bearer). 1 MiB body cap; security headers.
- `src/config.rs` — env config (`PORT`, `BIND_HOST`, `PUBLIC_BASE_URL`, `DB_PATH`, token).
- `src/main.rs` — clap CLI + `serve`.
- Tests: `tests/store.rs` (5), `tests/sync.rs` (7), `tests/dispatch.rs` (4).

## Invariants / traps

- **Bearer on everything except `GET /healthz`.** `MCP_TOKEN_FILE` wins; fail-closed; constant-time compare.
- **Validation:** control chars rejected EXCEPT `\n`, `\r`, `\t` — commit bodies are multi-line (allowing `\n` was a real bug fixed by a test). Terminal escapes (`ESC`) still rejected.
- `meta` ≤ 16 384 bytes; body cap 1 MiB; `limit` default 100 cap 500 (runs/changes), 50 cap 200 (timeline); `who_touched` scans up to 2000 commit rows.
- Idempotency is by upsert: `run_uid` (PK unique), `change_uid` (`<kind>:<repo>:<sha>` when sha given; `manual:<uuid>` for notes without one).
- `opencode_runs` rejects `file:` URIs (bundled SQLite has SQLITE_USE_URI) and opens the DB `SQLITE_OPEN_READ_ONLY`; supports both `session` (v1) and `session_v2`; `started_at`/`ended_at` are `time_created`/`time_updated` ms → seconds. Model column can be JSON `{providerID,id,variant}` or plain.
- CLI token: `MCP_TOKEN`/`MCP_TOKEN_FILE`, else `BLACKBOX_MCP_TOKEN`; base URL: `--base-url`, `BLACKBOX_BASE_URL`, else `http://127.0.0.1:$PORT`.
- Local testing: loopback (`127.0.0.1`) works from Rust on this Mac; LAN IPs do not (dual-homed routing quirk; curl works). So the sync CLI cannot POST directly to the server from the Mac — seed the deployed service with `blackbox sync-git … --dry-run` (or `sync-opencode --dry-run`) piped to `curl` per line. See `docs/DEPLOYMENT.md`.
- Never log tokens/headers/bodies. Start scripts/README/API.md must stay true; update them in the same change that alters a tool, arg or endpoint.
- **Usage contract stays in sync:** MCP server `instructions`, tool descriptions, `HELP` and `AGENT-USAGE.md` carry the same when-to-use triggers; change them together (tests in `tests/dispatch.rs` assert the trigger phrases).

## Deploy (summary — full runbook in `docs/DEPLOYMENT.md`)

Server (`ssh server`, 192.0.2.10, user `deploy`, internet available 2026-12-26): rsync repo (no `.env`), `docker build -t agent-infra-blackbox:latest .`, `docker compose up -d --no-build`. Host `.env`: `MCP_TOKEN`, `PORT=8793`, `PUBLIC_BASE_URL`. LAN-only bind `192.0.2.10:8793:8793`.

## Pointers

- API contract: `API.md` · Install prompt: `INSTALL.md` · Agent usage: `AGENT-USAGE.md` · Decisions: `docs/decision-log.md`
- Threat model: `docs/threat-models/blackbox.md`
- Suite conventions: https://github.com/niels-emmer/agent-infra/blob/main/docs/CONVENTIONS.md
