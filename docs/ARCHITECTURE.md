# Architecture

```
agents ──POST /mcp | /v1/runs | /v1/changes (bearer)──▶ axum app (src/app.rs)
                                                          ├─ /healthz (open)
                                                          ├─ /openapi.json · /
                                                          └─ /mcp · /v1/runs · /v1/changes · /v1/cost · /v1/timeline · /v1/who-touched
                                                                        │
                                                           BlackboxServer::dispatch (src/server.rs)
                                                                        │
                                                           Store (src/store.rs) → SQLite /data/blackbox.db
                                                                        ▲
   CLI sync (src/main.rs + src/sync.rs) ── POST /v1/runs · /v1/changes ──┘
     ├─ sync-opencode: opencode.db (read-only; session + session_v2, tool counts)
     └─ sync-git <repo>: git log + git show --name-only
```

- **Store**: `runs(id, run_uid UNIQUE, actor, host, harness, session_id, model, status, started_at, ended_at, tokens_in, tokens_out, cost_usd, tool_calls, summary, meta)` and `changes(id, change_uid UNIQUE, kind CHECK IN (commit,pr,ci,deploy,note), repo, ref, sha, actor, is_ai, title, summary, url, at, meta)`. Upserts are `INSERT … ON CONFLICT(uid) DO UPDATE` under the single `Db` mutex.
- **Queries**: `runs`/`changes` filter with bound `?N IS NULL OR col = ?N` predicates, newest first, `limit` capped; `cost` sums tokens/cost with a `GROUP BY actor`; `who_touched` reads up to 2000 commit rows, parses `meta.files`, and matches exact path, directory prefix or substring.
- **Timeline**: fetch up to `limit` runs and `limit` changes, merge-sort by `(at, id)` desc, truncate to `limit`.
- **Sync**: `opencode_runs` opens the SQLite DB `SQLITE_OPEN_READ_ONLY`, reads both `session` (v1) and `session_v2`, normalises the JSON model field to `provider/id`, counts tool calls from `session_part.type='tool'` (v2) and `part.data.type='tool'` (v1). `git_log` runs `git log -n <limit> --format=%H%x1f%an%x1f%at%x1f%s%x1f%b%x1e` and `git show --name-only` per commit; `is_ai` is true when `[ai]` appears (case-insensitive) in subject or body.
- **OpenAPI**: `tool_defs()` feeds both `tools/list` and `x-mcp-tools`.
