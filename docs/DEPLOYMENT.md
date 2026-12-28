# Deployment — server

Target: `server` (`ssh server`, 192.0.2.10, user `deploy`, amd64).

Placeholders: `server` = host alias, `deploy` = deploy user, `192.0.2.10` = host LAN IP.
Compose dir: `/home/deploy/docker/agent-infra-blackbox/`.
URL: `http://192.0.2.10:8793` — LAN only, never behind nginx-proxy-manager.

## Build

Verified 2026-12-26 the host reaches docker.io/crates.io/GitHub → build natively on the host:

```sh
rsync -a --delete --include '.env.example' --exclude '.env' --exclude '.env.*' \
  --exclude '.git' --exclude 'target' ./ server:/home/deploy/docker/agent-infra-blackbox/
ssh server 'cd /home/deploy/docker/agent-infra-blackbox && docker build -t agent-infra-blackbox:latest . && docker compose up -d --no-build'
```

Fallback: build `linux/amd64` on the Mac, `docker save | gzip`, rsync, `docker load`.

## Host `.env`

`/home/deploy/docker/agent-infra-blackbox/.env` (mode 600, created once):

```
MCP_TOKEN=<64 hex from `openssl rand -hex 32`>
LAN_IP=192.0.2.10
PORT=8793
PUBLIC_BASE_URL=http://192.0.2.10:8793
```

## What runs

- `agent-infra-blackbox`, image `agent-infra-blackbox:latest`, port `192.0.2.10:${PORT:-8793}:8793`.
- Volume `agent-infra-blackbox-data:/data` (SQLite). Network `agent-infra-blackbox-net`.
- Hardening: uid 10001, read_only, tmpfs /tmp 64 MB, cap_drop ALL, no-new-privileges, mem 256m, pids 128, healthcheck, log rotation.
- Stateless besides `/data`; no sidecars, no host mounts.

## Feeding it data from the Mac

The sync CLIs read the Mac's local `opencode.db` / git repos, but a Rust binary on the Mac cannot POST to a LAN IP (dual-homed routing quirk; curl works). So dump payloads and push them with curl:

```sh
export BLACKBOX_MCP_TOKEN=...    # from ~/.config/opencode/agent-infra.env
BASE=http://192.0.2.10:8793
blackbox sync-git ~/repositories/agent-infra --dry-run \
  | while IFS= read -r line; do curl -fsS -X POST "$BASE/v1/changes" -H "Authorization: Bearer $BLACKBOX_MCP_TOKEN" -H 'Content-Type: application/json' -d "$line" >/dev/null && echo .; done
blackbox sync-opencode --host mac --dry-run \
  | while IFS= read -r line; do curl -fsS -X POST "$BASE/v1/runs" -H "Authorization: Bearer $BLACKBOX_MCP_TOKEN" -H 'Content-Type: application/json' -d "$line" >/dev/null && echo .; done
```

Both are idempotent upserts, so re-running is safe. (Alternative: copy the binary + a DB snapshot to the host and run sync there.)

**Loopback relay (no more curl gymnastics).** The dual-homed Mac cannot reach LAN IPs from
Bun or Rust directly, but it can reach loopback. A small loopback TCP relay
(`~/.config/opencode/scripts/lan-relay.mjs`, LaunchAgent `com.nemmer.lan-relay`,
`127.0.0.1:18793 → 192.168.101.252:8793` for blackbox) gives both OpenCode's MCP client
and the sync CLI a working endpoint: pass `--base-url http://127.0.0.1:18793`. The
scheduled Mac sync (LaunchAgent `com.nemmer.blackbox-sync`) uses that relay.

## Verification checklist

```sh
ssh server 'docker ps --filter name=agent-infra-blackbox --format "{{.Names}} {{.Status}} {{.Ports}}"'
ssh server 'ss -tlnp | grep 8793'                    # 192.0.2.10:8793 only
curl -fsS http://192.0.2.10:8793/healthz
curl -s -o /dev/null -w '%{http_code}\n' -X POST http://192.0.2.10:8793/mcp -H 'Content-Type: application/json' -d '{}'   # 401
```

With the token: `initialize` + `tools/list` (7 tools); `record_change` + `runs`/`changes`/`cost`/`timeline`/`who_touched` round-trip; `/openapi.json` 200.

## Rollback

Record previous image id, `docker tag <prev> agent-infra-blackbox:latest && docker compose up -d --no-build`. Schema additive-only.
