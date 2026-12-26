# Deployment — homeserver

Target: `homeserver` (`ssh homeserver`, 192.168.101.252, user `zaph0d`, amd64).
Compose dir: `/home/zaph0d/docker/agent-infra-blackbox/`.
URL: `http://192.168.101.252:8793` — LAN only, never behind nginx-proxy-manager.

## Build

Verified 2026-12-26 the host reaches docker.io/crates.io/GitHub → build natively on the host:

```sh
rsync -a --delete --include '.env.example' --exclude '.env' --exclude '.env.*' \
  --exclude '.git' --exclude 'target' ./ homeserver:/home/zaph0d/docker/agent-infra-blackbox/
ssh homeserver 'cd /home/zaph0d/docker/agent-infra-blackbox && docker build -t agent-infra-blackbox:latest . && docker compose up -d --no-build'
```

Fallback: build `linux/amd64` on the Mac, `docker save | gzip`, rsync, `docker load`.

## Host `.env`

`/home/zaph0d/docker/agent-infra-blackbox/.env` (mode 600, created once):

```
MCP_TOKEN=<64 hex from `openssl rand -hex 32`>
PORT=8793
PUBLIC_BASE_URL=http://192.168.101.252:8793
```

## What runs

- `agent-infra-blackbox`, image `agent-infra-blackbox:latest`, port `192.168.101.252:${PORT:-8793}:8793`.
- Volume `agent-infra-blackbox-data:/data` (SQLite). Network `agent-infra-blackbox-net`.
- Hardening: uid 10001, read_only, tmpfs /tmp 64 MB, cap_drop ALL, no-new-privileges, mem 256m, pids 128, healthcheck, log rotation.
- Stateless besides `/data`; no sidecars, no host mounts.

## Feeding it data from the Mac

The sync CLIs read the Mac's local `opencode.db` / git repos, but a Rust binary on the Mac cannot POST to a LAN IP (dual-homed routing quirk; curl works). So dump payloads and push them with curl:

```sh
export BLACKBOX_MCP_TOKEN=...    # from ~/.config/opencode/agent-infra.env
BASE=http://192.168.101.252:8793
blackbox sync-git ~/repositories/agent-infra --dry-run \
  | while IFS= read -r line; do curl -fsS -X POST "$BASE/v1/changes" -H "Authorization: Bearer $BLACKBOX_MCP_TOKEN" -H 'Content-Type: application/json' -d "$line" >/dev/null && echo .; done
blackbox sync-opencode --host mac --dry-run \
  | while IFS= read -r line; do curl -fsS -X POST "$BASE/v1/runs" -H "Authorization: Bearer $BLACKBOX_MCP_TOKEN" -H 'Content-Type: application/json' -d "$line" >/dev/null && echo .; done
```

Both are idempotent upserts, so re-running is safe. (Alternative: copy the binary + a DB snapshot to the host and run sync there.)

## Verification checklist

```sh
ssh homeserver 'docker ps --filter name=agent-infra-blackbox --format "{{.Names}} {{.Status}} {{.Ports}}"'
ssh homeserver 'ss -tlnp | grep 8793'                    # 192.168.101.252:8793 only
curl -fsS http://192.168.101.252:8793/healthz
curl -s -o /dev/null -w '%{http_code}\n' -X POST http://192.168.101.252:8793/mcp -H 'Content-Type: application/json' -d '{}'   # 401
```

With the token: `initialize` + `tools/list` (7 tools); `record_change` + `runs`/`changes`/`cost`/`timeline`/`who_touched` round-trip; `/openapi.json` 200.

## Rollback

Record previous image id, `docker tag <prev> agent-infra-blackbox:latest && docker compose up -d --no-build`. Schema additive-only.
