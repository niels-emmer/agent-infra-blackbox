# blackbox — Agent API

Machine-readable spec: `GET /openapi.json` (bearer token required; includes `x-mcp-tools`).
When-to-use rules for agents: [AGENT-USAGE.md](AGENT-USAGE.md) (mirrored in MCP `instructions` and tool descriptions).

- **Base URL (LAN):** `http://192.0.2.10:8793`
- **MCP endpoint:** `POST http://192.0.2.10:8793/mcp` (MCP Streamable HTTP, stateless, JSON-RPC 2.0, JSON responses)
- **Auth:** `Authorization: Bearer $BLACKBOX_MCP_TOKEN` on every path except `GET /healthz`
- **Liveness:** `GET /healthz` → `{"status":"ok","version":"0.1.0","uptime_s":123}` (no auth)

## Connect

OpenCode (`opencode.json`, `mcp.servers`):

```json
{
  "mcp": {
    "servers": {
      "blackbox": {
        "type": "remote",
        "url": "http://192.0.2.10:8793/mcp",
        "headers": { "Authorization": "Bearer {env:BLACKBOX_MCP_TOKEN}" },
        "disabled": false
      }
    }
  }
}
```

Token file: `~/.config/opencode/agent-infra.env` (`BLACKBOX_MCP_TOKEN=...`).

### Raw JSON-RPC examples

```sh
TOKEN="$BLACKBOX_MCP_TOKEN"
BASE="http://192.0.2.10:8793"
ACCEPT='Accept: application/json, text/event-stream'

curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"agent","version":"1.0"}}}'

curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'

# recent runs
curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"cost","arguments":{"since":0}}}'
```

## Record shapes

Run: `{id, run_uid, actor, host, harness, session_id, model, status, started_at, ended_at, tokens_in, tokens_out, cost_usd, tool_calls, summary, meta}`.
`sync-opencode` derives `status` from the OpenCode session: `archived` (`time_archived`), else the `idle_outcome` verbatim (currently `succeeded` / `failed` / `interrupted`), else `idle` (`time_idle`), else `open` when updated within the last 24 h, else `ended` (legacy `session` rows and sessions predating idle tracking).

Change: `{id, change_uid, kind, repo, ref, sha, actor, is_ai, title, summary, url, at, meta}`.

## Tools

### `help`
No args → `{"help":"..."}`.

### `runs`
`actor?`, `harness?`, `since?` (epoch seconds), `status?`, `limit?` (default 100, cap 500).
Returns `{"runs":[run…], "count":N}` — newest first (`started_at` or `created_at`).

### `changes`
`repo?`, `since?`, `kind?` (`commit` | `pr` | `ci` | `deploy` | `note`), `limit?` (default 100, cap 500).
Returns `{"changes":[change…], "count":N}` — newest first.

### `cost`
`since?`, `actor?` → `{"runs":N, "tokens_in":N, "tokens_out":N, "cost_usd":F, "by_actor":[{actor, runs, tokens_in, tokens_out, cost_usd}…]}`.

### `who_touched`
`path` (required), `since?` → `{"path":"…", "changes":[{change_uid, repo, sha, actor, title, at, files}…], "count":N}`.
Matches exact path, directory prefix (`path/…`), or substring against each commit's `meta.files`.

### `timeline`
`since?`, `limit?` (default 50, cap 200) → `{"items":[…], "count":N}` newest first. Each item is either `{type:"run", at, run_uid, actor, harness, title}` or `{type:"change", at, change_uid, kind, repo, title}`.

### `record_change`
`kind` (required), `repo?`, `ref?`, `sha?`, `actor?`, `is_ai?`, `title?`, `summary?`, `url?`, `at?` (epoch seconds, default now), `meta?` (object, ≤16 KB), `change_uid?`.
Returns the stored change. `change_uid` defaults to `<kind>:<repo>:<sha>` when `sha` is given, else `manual:<uuid>`.

## REST API (bearer)

```sh
# upsert a run
curl -fsS -X POST "$BASE/v1/runs" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"run_uid":"opencode:mac:ses_x","actor":"orchestrator","harness":"opencode","started_at":1798300000,"tokens_in":1200,"tokens_out":300,"cost_usd":0.05,"summary":"did a thing"}'

# upsert a change
curl -fsS -X POST "$BASE/v1/changes" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"kind":"deploy","repo":"agent-infra","actor":"Niels","title":"blackbox up","at":1798300000}'

# list / query (all GET, all bearer)
curl -fsS "$BASE/v1/runs?actor=orchestrator&harness=opencode&since=0&limit=20" -H "Authorization: Bearer $TOKEN"
curl -fsS "$BASE/v1/changes?repo=agent-infra&kind=commit&since=0" -H "Authorization: Bearer $TOKEN"
curl -fsS "$BASE/v1/cost?since=0" -H "Authorization: Bearer $TOKEN"
curl -fsS "$BASE/v1/timeline?limit=20" -H "Authorization: Bearer $TOKEN"
curl -fsS "$BASE/v1/who-touched?path=docs/PLAN.md" -H "Authorization: Bearer $TOKEN"
```

## Limits / errors

- Body cap 1 MiB. `meta` cap 16 384 bytes. Text fields reject control characters (except `\n`, `\r`, `\t`); lengths: run_uid ≤200, title ≤500, summary ≤4000 (change) / ≤500 (run), repo/ref ≤200, url ≤500, actor/host ≤100.
- Validation errors → `{"error":"…"}` (400 / `isError: true` in MCP). Unknown tool → `isError: true`.
