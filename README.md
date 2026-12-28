# blackbox

Agent run & change ledger for AI agents. The durable record of **what agents did, changed, and cost**: OpenCode sessions synced as run records, git commits and PRs/CI/deploys recorded as changes — so you can ask "what ran today", "what did this cost", "who touched `docs/PLAN.md`", "show me the timeline" without digging through shells or logs.

One small Rust service. MCP over Streamable HTTP (`POST /mcp`) + HTTP API + CLI sync helpers (`sync-opencode`, `sync-git`). LAN-only, bearer-token protected, no UI.

Part of the [agent-infra](https://github.com/niels-emmer/agent-infra) suite.

Examples use `192.0.2.10` as a placeholder for your server's LAN address.

## Tools (MCP)

| Tool | What it does |
| --- | --- |
| `help` | Onboarding and usage guide. |
| `runs(actor?, harness?, since?, status?, limit?)` | Agent runs newest first → `{runs, count}`. `since` = epoch seconds; limit default 100 (cap 500). |
| `changes(repo?, since?, kind?, limit?)` | Commits / PRs / CI / deploys / notes newest first → `{changes, count}`. Kinds: `commit`, `pr`, `ci`, `deploy`, `note`. |
| `cost(since?, actor?)` | Totals `{runs, tokens_in, tokens_out, cost_usd, by_actor}` — per-actor breakdown. |
| `who_touched(path, since?)` | Commits whose recorded files match `path` (exact, directory prefix, or substring) → `{path, changes, count}`. |
| `timeline(since?, limit?)` | Merged runs + changes newest first → `{items, count}`. Limit default 50 (cap 200). |
| `record_change(kind, repo?, ref?, sha?, actor?, is_ai?, title?, summary?, url?, at?, meta?, change_uid?)` | Record a PR / CI result / deploy / note. Idempotent by `change_uid` or `<kind>:<repo>:<sha>`. |

## Sync helpers (CLI)

- `blackbox sync-opencode [--host mac] [--db ~/.local/share/opencode/opencode.db] [--since <epoch>]` — reads OpenCode's SQLite (`session` + `session_v2`, read-only) and upserts each session as a run, with token/cost/tool-call counts (`run_uid = opencode:<host>:<session_id>`). Status comes from the session: `archived` (`time_archived`), else the `idle_outcome` verbatim (currently `succeeded` / `failed` / `interrupted`), else `idle` (`time_idle`), else `open` when updated within the last 24 h, else `ended` (legacy `session` rows and sessions predating idle tracking).
- `blackbox sync-git <repo> [--repo-name name] [--since <epoch>] [--limit 200]` — reads `git log` (newest first) and upserts each commit as a `commit` change (`change_uid = commit:<repo>:<sha>`, `is_ai` from an `[ai]` marker, `meta.files` from `git show --name-only`).

Both re-run idempotently and post to `BLACKBOX_BASE_URL` (default `http://127.0.0.1:$PORT`) with the bearer token (`BLACKBOX_MCP_TOKEN` or `MCP_TOKEN`/`MCP_TOKEN_FILE`). `--dry-run` prints the payloads.

## HTTP endpoints

| Method & path | Auth | Purpose |
| --- | --- | --- |
| `GET /healthz` | none (the only open path) | `{"status":"ok","version":"0.1.0","uptime_s":N}` |
| `POST /mcp` | Bearer | MCP Streamable HTTP (stateless, JSON-RPC 2.0) |
| `GET /openapi.json`, `GET /` | Bearer | OpenAPI 3.1 + `x-mcp-tools`; service info |
| `GET/POST /v1/runs` · `GET/POST /v1/changes` | Bearer | Ingest + list |
| `GET /v1/cost` · `GET /v1/timeline` · `GET /v1/who-touched?path=…` | Bearer | Queries |

Full contract: [API.md](API.md).

## Stack

Rust 1.91 · axum 0.8 · rmcp 3.17 · rusqlite (bundled SQLite, WAL) · clap · shared [`agent-infra-kit`](https://github.com/niels-emmer/agent-infra/tree/main/kit). One container, one SQLite file.

## Configuration

| Variable | Default | Notes |
| --- | --- | --- |
| `MCP_TOKEN` / `MCP_TOKEN_FILE` | — (required) | Bearer token; `MCP_TOKEN_FILE` wins; fail-closed. |
| `LAN_IP` | `192.0.2.10` | Host LAN address the compose port binding publishes on; override in `.env`. |
| `PORT` | `8793` | Container listen port; compose maps `${PORT:-8793}` on `LAN_IP`. |
| `BIND_HOST` | `0.0.0.0` | Keep `0.0.0.0` in the container; LAN-only is enforced by compose `ports:`. |
| `PUBLIC_BASE_URL` | `http://192.0.2.10:8793` | Advertised in `/openapi.json`. |
| `DB_PATH` | `/data/blackbox.db` | SQLite path (volume `agent-infra-blackbox-data`). |
| `BLACKBOX_BASE_URL` | `http://127.0.0.1:$PORT` | CLI sync target. |
| `BLACKBOX_MCP_TOKEN` | — | CLI token fallback when `MCP_TOKEN` is unset. |

## Install into your agent

See [INSTALL.md](INSTALL.md). When-to-use rules for agents: [AGENT-USAGE.md](AGENT-USAGE.md). Or:

```json
{
  "mcp": { "servers": { "blackbox": {
    "type": "remote",
    "url": "http://192.0.2.10:8793/mcp",
    "headers": { "Authorization": "Bearer {env:BLACKBOX_MCP_TOKEN}" },
    "disabled": false
  } } }
}
```

## CLI

```sh
blackbox serve | healthcheck | version
blackbox sync-opencode [--host mac] [--db /path/opencode.db] [--since <epoch>] [--base-url URL] [--dry-run]
blackbox sync-git <repo> [--repo-name name] [--since <epoch>] [--limit N] [--base-url URL] [--dry-run]
```

## Testing

`cargo test` — 16 tests: store (5: run upsert + filters, cost aggregation, change upsert + uid derivation + validation, who_touched, timeline), sync (7: OpenCode fixture with both tables + tool counts + payload + status derivation, URI-path guard, legacy/partial-column fallbacks, helpers, git repo fixture), dispatch (4: tool surface, usage-contract trigger phrases in instructions/tool descriptions, help `When to use`, record→query round-trip + errors). CI: fmt, clippy `-D warnings`, tests, release build, `cargo audit` (one allowed unmaintained warning: `chrono`, transitive via `rmcp`).

## Deploy

Server LAN-only on `192.0.2.10:8793` (`docs/DEPLOYMENT.md`).

## Licence

MIT — see [LICENSE](LICENSE).
