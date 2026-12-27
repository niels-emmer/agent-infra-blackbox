# Install blackbox into your agent

## Ask your agent

Copy this prompt (replace `192.0.2.10` with your server's LAN address):

```
Install the agent-infra blackbox MCP server for me.

Read these first:
- https://raw.githubusercontent.com/niels-emmer/agent-infra-blackbox/main/INSTALL.md
- https://raw.githubusercontent.com/niels-emmer/agent-infra-blackbox/main/API.md

Server: http://192.0.2.10:8793/mcp  (MCP Streamable HTTP)
Auth:   Authorization: Bearer $BLACKBOX_MCP_TOKEN   (token in ~/.config/opencode/agent-infra.env)

Add it to my OpenCode MCP config as mcp.servers.blackbox (type remote), then verify
with initialize + tools/list and call the `help` tool. Tell me what it can do.
```

## Manual steps

1. On the Mac, ensure `BLACKBOX_MCP_TOKEN=<host MCP_TOKEN>` is in `~/.config/opencode/agent-infra.env` (mode 600; sourced from `~/.zshenv`).
2. Add to `~/.config/opencode/opencode.json` under `mcp.servers`:

   ```json
   "blackbox": {
     "type": "remote",
     "url": "http://192.0.2.10:8793/mcp",
     "headers": { "Authorization": "Bearer {env:BLACKBOX_MCP_TOKEN}" },
     "disabled": false
   }
   ```

3. Restart the OpenCode service from a fresh shell when convenient (`opencode service restart`).
4. Verify:

   ```sh
   curl -fsS http://192.0.2.10:8793/healthz
   curl -s -o /dev/null -w '%{http_code}\n' -X POST http://192.0.2.10:8793/mcp -H 'Content-Type: application/json' -d '{}'   # 401
   ```

   Then `initialize` + `tools/list` with the bearer token lists 7 tools.

5. Ask your agent to call `help`, `cost`, and `timeline`.

## Feeding it data

From a checkout with the CLI (or the release binary):

```sh
export BLACKBOX_BASE_URL=http://192.0.2.10:8793
export BLACKBOX_MCP_TOKEN="$BLACKBOX_MCP_TOKEN"

# your OpenCode sessions as runs
blackbox sync-opencode --host mac

# a repo's commits as changes (idempotent; safe to re-run)
blackbox sync-git ~/repositories/agent-infra
```

## Notes for agents

- Only `GET /healthz` is unauthenticated.
- Tool list: `help`, `runs`, `changes`, `cost`, `who_touched`, `timeline`, `record_change`.
- Runs are upserted by `run_uid`; changes by `change_uid` or `<kind>:<repo>:<sha>`.
- `meta.files` is what `who_touched` searches — keep it a JSON array of repo-relative paths.
- `since` everywhere is epoch **seconds**.

## Offboarding (removing the service)

1. **OpenCode:** remove `mcp.servers.blackbox` from `~/.config/opencode/opencode.json`; delete the `BLACKBOX_MCP_TOKEN` line from `~/.config/opencode/agent-infra.env`; restart the OpenCode service.
2. **NanoClaw:** `ncl groups config remove-mcp-server --id <group-id> --name blackbox`; delete `blackbox.token` from the group folder; sync `container.json`; restart the group.
3. **Keyward:** remove the `blackbox` backend from `KEYWARD_BACKENDS` and delete `/run/secrets/blackbox_token`; restart keyward. Scoped principals that reference `blackbox:*` or `blackbox:<tool>` are revoked or updated.
4. **Atlas:** unregister the service (`DELETE /v1/services/{id}`).
5. **Host:** `cd /home/deploy/docker/agent-infra-blackbox && docker compose down`; delete the deploy dir; `docker volume rm agent-infra-blackbox-data` (the ledger); `docker rmi agent-infra-blackbox:latest`. Stop any scheduled `sync-opencode` / `sync-git` runs on the operator machine.
6. **Bookkeeping:** remove the rows from gbrain `notes/home-lan-services` and the `agent-infra-blackbox` entry from the environment snapshot.
