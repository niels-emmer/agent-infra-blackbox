# Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
```

Local server + sync smoke (loopback works from Rust on this Mac; LAN IPs do not):

```sh
cp .env.example .env
sed -i '' 's/^MCP_TOKEN=.*/MCP_TOKEN='"$(openssl rand -hex 32)"'/' .env
set -a; . ./.env; set +a
PORT=18793 BIND_HOST=127.0.0.1 DB_PATH=/tmp/blackbox-localtest.db cargo run -- serve &

# dry-run shows the payloads (safe, no token needed)
cargo run -- sync-git ~/repositories/agent-infra --dry-run | head -2

# real sync to the local server
BLACKBOX_BASE_URL=http://127.0.0.1:18793 cargo run -- sync-git ~/repositories/agent-infra
BLACKBOX_BASE_URL=http://127.0.0.1:18793 cargo run -- sync-opencode --host mac --since "$(( $(date +%s) - 7*86400 ))"

curl -s "http://127.0.0.1:18793/v1/cost" -H "Authorization: Bearer $MCP_TOKEN" | jq
```

Caveat: Rust binaries launched from this Mac's shell cannot reach LAN IPs (dual-homed routing quirk; python/curl work), so the sync CLI cannot POST straight to the homeserver — use `--dry-run` piped to `curl` (see `docs/DEPLOYMENT.md`).

Tests: `tests/store.rs` (run upsert + filters, cost aggregation, change upsert + uid derivation + validation incl. multi-line bodies vs terminal escapes, who_touched matching, timeline merge), `tests/sync.rs` (OpenCode DB fixture covering both `session` and `session_v2` + tool counts + payloads, `file:` URI path guard, helper parsers, temp git repo fixture), `tests/dispatch.rs` (tool surface, record→query round-trip + structured errors).

Add a tool in `tool_defs()` + `dispatch_inner()`, update API.md/README.

Conventions: suite `docs/CONVENTIONS.md`. No secrets in repo or tests.
