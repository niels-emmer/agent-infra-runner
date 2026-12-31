# Install runner into your agent

## Ask your agent

Copy this prompt (replace `192.0.2.10` with your server's LAN address):

```
Install the agent-infra runner MCP server for me.

Read these first:
- https://raw.githubusercontent.com/niels-emmer/agent-infra-runner/main/INSTALL.md
- https://raw.githubusercontent.com/niels-emmer/agent-infra-runner/main/API.md
- https://raw.githubusercontent.com/niels-emmer/agent-infra-runner/main/AGENT-USAGE.md

Server: http://192.0.2.10:8798/mcp  (MCP Streamable HTTP)
Auth:   Authorization: Bearer $RUNNER_MCP_TOKEN   (token in ~/.config/opencode/agent-infra.env)

Add it to my OpenCode MCP config as mcp.servers.runner (type remote), then verify
with initialize + tools/list and call the `help` tool. Tell me what it can do.

Then make the usage rules always-on: copy the block from AGENT-USAGE.md into my
agent's global instructions. For OpenCode, write it to
`~/.config/opencode/instructions/agent-infra-runner.md` and add that path to the
`instructions` array in `~/.config/opencode/opencode.json`. For other hosts, append
the delimited block to my global `AGENTS.md` (or `CLAUDE.md` for Claude Code),
replacing any existing block between the `agent-infra:runner:start`/`agent-infra:runner:end`
markers. Confirm the instruction file is loaded and call `help`.
```

## Manual steps

1. On the Mac, make sure the token is in `~/.config/opencode/agent-infra.env` (mode 600):
   `RUNNER_MCP_TOKEN=<the host MCP_TOKEN>`.
   `~/.zshenv` sources `agent-infra.env` (`set -a; . …; set +a`) so the OpenCode service sees it.
2. Add to `~/.config/opencode/opencode.json` under `mcp.servers`:

   ```json
   "runner": {
     "type": "remote",
     "url": "http://192.0.2.10:8798/mcp",
     "headers": { "Authorization": "Bearer {env:RUNNER_MCP_TOKEN}" },
     "disabled": false
   }
   ```

3. Restart the OpenCode service from a fresh shell (`opencode service restart`) when convenient — the
   running session is unaffected by config edits until then.
4. Verify:

   ```sh
   curl -fsS http://192.0.2.10:8798/healthz
   curl -s -o /dev/null -w '%{http_code}\n' -X POST http://192.0.2.10:8798/mcp -H 'Content-Type: application/json' -d '{}'   # 401
   ```

   Then `initialize` + `tools/list` with the bearer token (see API.md) should list 5 tools.

5. Ask your agent to call `images()` to see the allowlist and limits, then a trivial `run`.
6. Install the usage rules so the agent uses runner for clean-image checks:
   - **OpenCode:** copy the block from `AGENT-USAGE.md` to `~/.config/opencode/instructions/agent-infra-runner.md` and add that path to the `instructions` array in `~/.config/opencode/opencode.json`.
   - **Other hosts:** append the delimited block (`agent-infra:runner:start` … `agent-infra:runner:end`) to your global `AGENTS.md` (or `CLAUDE.md` for Claude Code), replacing any existing block between the markers.

## Notes for agents

- Only `GET /healthz` is unauthenticated.
- Token is sent as `Authorization: Bearer …`; never log it.
- Tool list: `help`, `images`, `run`, `list_runs`, `get_run`.
- **Images must be pre-pulled on the host and listed in `RUNNER_IMAGES`** (`docker pull <image>`); the runner never pulls and the service refuses to start with an empty allowlist.
- The run needs the `dockerproxy` sidecar (`CONTAINERS=1`, `POST=1`) on the runner's private network — see `docs/DEPLOYMENT.md`. Never mount the host socket into the runner.
- The container has no network (`NetworkMode: none`) — no installs from a registry. `stdin` arrives as the file `/work/.runner-stdin`.
- Usage contract: `AGENT-USAGE.md` (mirrored in MCP `instructions` and tool descriptions).

## Offboarding (removing the service)

1. **OpenCode:** remove `mcp.servers.runner` from `~/.config/opencode/opencode.json`; delete the `RUNNER_MCP_TOKEN` line from `~/.config/opencode/agent-infra.env`; restart the OpenCode service.
2. **NanoClaw:** `ncl groups config remove-mcp-server --id <group-id> --name runner`; delete `runner.token` from the group folder; sync `container.json`; restart the group.
3. **Keyward:** remove the `runner` backend from `KEYWARD_BACKENDS` and delete `/run/secrets/runner_token`; restart keyward. Scoped principals that reference `runner:*` or `runner:<tool>` are revoked or updated.
4. **Atlas:** unregister the service (`DELETE /v1/services/{id}`).
5. **Host:** `cd /home/deploy/docker/agent-infra-runner && docker compose down`; delete the deploy dir; `docker volume rm agent-infra-runner-data`; `docker rmi agent-infra-runner:latest` (keep the socket-proxy image if another stack uses it).
6. **Usage rules:** delete `~/.config/opencode/instructions/agent-infra-runner.md` and its path from the `instructions` array in `~/.config/opencode/opencode.json`, or delete the `agent-infra:runner:start` … `agent-infra:runner:end` block from your global `AGENTS.md` / `CLAUDE.md`.
7. **Bookkeeping:** remove the rows from gbrain `notes/home-lan-services` and the `agent-infra-runner` entry from the environment snapshot.
