# Changelog

## [Unreleased]

- `sync-opencode`: derive run `status` from the OpenCode session — `archived`, the
  `idle_outcome` (`succeeded` / `failed` / `interrupted`), `idle`, `open` (updated within
  24 h, no end marker), else `ended` — instead of marking every non-archived session
  `open`. Legacy `session` rows without idle fields become `ended`.

## [0.1.0] — 2026-12-26

- Initial release: runs + changes ledger in SQLite; 7 MCP tools (`help`, `runs`, `changes`, `cost`,
  `who_touched`, `timeline`, `record_change`); REST `/v1/runs`, `/v1/changes`, `/v1/cost`,
  `/v1/timeline`, `/v1/who-touched`; OpenAPI + `x-mcp-tools`; CLI with `sync-opencode` and
  `sync-git`; hardened container.
