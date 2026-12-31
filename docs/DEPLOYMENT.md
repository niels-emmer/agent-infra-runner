# Deployment — office-pc

Target: `office-pc` (`ssh office-pc`, `192.168.101.251`, user `niels`, Linux amd64).

Placeholders in public docs: `server` = host alias, `deploy` = deploy user, `192.0.2.10` = host
LAN IP. Compose dir: `/home/niels/docker/agent-infra-runner/`.
URL: `http://192.168.101.251:8798` — LAN only, never behind nginx-proxy-manager.

## Build and pre-pull images

```sh
# 1. Runner image, built on the Mac for linux/amd64
docker buildx build --platform linux/amd64 -t agent-infra-runner:latest --load .
docker save agent-infra-runner:latest | gzip > /tmp/agent-infra-runner.tar.gz
rsync -a --exclude '.env' --exclude '.env.*' ./ server:/home/niels/docker/agent-infra-runner/
rsync -a /tmp/agent-infra-runner.tar.gz server:/tmp/
ssh server 'docker load -i /tmp/agent-infra-runner.tar.gz'

# 2. Allowlisted images must exist on the host (the runner never pulls)
ssh server 'docker pull debian:bookworm-slim'      # plus whatever else is in RUNNER_IMAGES
# 3. Sidecar image (already present with the atlas/seer stacks)
ssh server 'docker image inspect ghcr.io/tecnativa/docker-socket-proxy:0.3.0'

# 4. Start
ssh server 'cd /home/niels/docker/agent-infra-runner && docker compose up -d --no-build'
```

## What runs

- **`agent-infra-runner`** (image `agent-infra-runner:latest`): port
  `${LAN_IP:-192.168.101.251}:${PORT:-8798}:8798` (LAN IP only), own bridge
  `agent-infra-runner-net`, volume `agent-infra-runner-data` → `/data` (SQLite ledger),
  non-root uid 10001, `read_only: true`, tmpfs `/tmp` 64 MB, `cap_drop: ALL`,
  `no-new-privileges`, `mem_limit: 512m`, `pids_limit: 128`, `cpus: 1.0`, healthcheck
  `runner healthcheck`.
- **`agent-infra-runner-dockerproxy`** (`ghcr.io/tecnativa/docker-socket-proxy:0.3.0`):
  `CONTAINERS=1`, `POST=1` (containers endpoints only; everything else defaults to deny),
  `/var/run/docker.sock:/var/run/docker.sock:ro`, no published ports, `mem_limit: 128m`,
  `pids_limit: 64`, same network. It cannot run with a read-only rootfs (its entrypoint
  writes its own config).
- **Note:** the runner creates sibling containers directly on the host Docker daemon. They are
  short-lived (always deleted) and capped; `docker ps -a --filter name=agent-infra-runner-`
  shows any left over after a crash.

## Host `.env`

`/home/niels/docker/agent-infra-runner/.env` (mode 600, gitignored, created once, never rsynced):

```
MCP_TOKEN=<64 hex from `openssl rand -hex 32`>
LAN_IP=192.168.101.251
PORT=8798
PUBLIC_BASE_URL=http://192.168.101.251:8798
RUNNER_IMAGES=debian:bookworm-slim,alpine:3.20
```

## Verification checklist

```sh
ssh server 'docker ps --filter name=agent-infra-runner --format "{{.Names}} {{.Status}} {{.Ports}}"'
ssh server 'docker inspect agent-infra-runner --format "user={{.Config.User}} read_only={{.HostConfig.ReadonlyRootfs}} cap_drop={{.HostConfig.CapDrop}} sec={{.HostConfig.SecurityOpt}}"'
ssh server 'ss -tlnp | grep 8798'                    # LAN IP only
curl -fsS http://192.168.101.251:8798/healthz
curl -s -o /dev/null -w '%{http_code}\n' -X POST http://192.168.101.251:8798/mcp -H 'Content-Type: application/json' -d '{}'   # 401
```

With the token: `initialize` + `tools/list` (5 tools), `images` shows the allowlist, a real
`run` on an allowlisted image returns `exit_code`/`stdout`/`stderr`, and `docker ps -a` shows
no leftover `agent-infra-runner-*` container.

## Rollback

`docker tag <prev-image-id> agent-infra-runner:latest && cd /home/niels/docker/agent-infra-runner && docker compose up -d --no-build`.
The 0.1.0 SQLite schema is additive-only, so rollback needs no migration.
