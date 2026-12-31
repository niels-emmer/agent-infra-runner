# runner

Sandbox executor for AI agents. Run one command in a clean, disposable container and get back exit code, stdout and stderr. Images come from an operator allowlist; each run is network-none, capability-less, memory/CPU/PID-capped and killed at a timeout. Optional stdin and a small file map are materialised under `/work`, the container is always deleted, and every run lands in a small ledger.

One small Rust service. MCP server over Streamable HTTP (`POST /mcp`) plus an HTTP API. LAN-only, bearer-token protected, no UI, no user accounts.

Part of the [agent-infra](https://github.com/niels-emmer/agent-infra) suite.

Examples use `192.0.2.10` as a placeholder for your server's LAN address.

## Why

Verifying a command or a script on your laptop's carefully grown environment proves very little, and running something you do not trust there is worse. runner gives you a clean base image, no network, no host access and no leftovers — the container is gone when the call returns.

The container has **no network**: there are no package installs from a registry. The image must already contain what the command needs, and the base must be in the operator's `RUNNER_IMAGES` allowlist (images are pre-pulled on the host; runner never pulls).

## Tools (MCP)

| Tool | What it does |
| --- | --- |
| `help` | Onboarding and usage guide. |
| `images()` | `{allowed: [...], defaults: {timeout_seconds, max_timeout_seconds, max_output_bytes, max_files, max_file_bytes, memory_mb, cpus, pids}}`. |
| `run(image, cmd, stdin?, env?, files?, timeout_seconds?, owner?)` | Run one command in a disposable container. `cmd` is an argv array (no shell); `env` is a literal string map; `files` maps relative paths to base64 content; `stdin` is written to `/work/.runner-stdin`. Returns `{run_id, image, exit_code, timed_out, truncated, duration_ms, stdout, stderr}`. |
| `list_runs(owner?, since?, status?, limit?)` | Ledger rows, newest first (default 50, max 200). No stdout/stderr stored. |
| `get_run(run_id)` | One ledger row. |

**When to use:** to verify behaviour on a clean base image, or to run an untrusted/isolated snippet without touching the host — check `images()` first; `image` must match the allowlist exactly. The always-on contract is [AGENT-USAGE.md](AGENT-USAGE.md) (mirrored in the MCP `instructions` and tool descriptions).

## HTTP endpoints

| Method & path | Auth | Purpose |
| --- | --- | --- |
| `GET /healthz` | none (the only open path) | `{"status":"ok","version":"0.1.0","uptime_s":N}` |
| `POST /mcp` | `Authorization: Bearer <token>` | MCP Streamable HTTP (JSON-RPC 2.0, stateless) |
| `GET /openapi.json` | Bearer | OpenAPI 3.1 + `x-mcp-tools` |
| `GET /` | Bearer | Service info JSON |
| `POST /v1/runs` | Bearer | Run one job synchronously (JSON job body) |
| `GET /v1/runs` | Bearer | Ledger list (`?owner=&since=&status=&limit=`) |
| `GET /v1/runs/{id}` | Bearer | One ledger row |
| `GET /v1/images` | Bearer | Allowlist + limits |

The full agent-facing contract is in [API.md](API.md).

## Isolation

- Fixed container spec (pure function, unit-tested): `NetworkMode: none`, `CapDrop: ALL`, `SecurityOpt: no-new-privileges`, `Memory` / `NanoCpus` / `PidsLimit` from env, `Tmpfs: /tmp`, `User: 10001:10001`, `WorkingDir: /work` (daemon-default logging so the log endpoint is readable; the container is deleted after the run). **No binds, no ports, no privileged, no cap_add, no devices, no extra hosts.**
- `Entrypoint: [cmd[0]]`, `Cmd: cmd[1..]` — no shell interpretation.
- Docker access goes through a dedicated socket-proxy sidecar (`CONTAINERS=1`, `POST=1`) on the runner's private network; the runner never forwards caller-supplied Docker JSON.
- On timeout the container is killed; on every path (success or error) the container is deleted.

## Stack

Rust 1.91 · axum 0.8 · rmcp 3.17 (MCP Streamable HTTP) · rusqlite (bundled SQLite, WAL) · tar · base64 · shared [`agent-infra-kit`](https://github.com/niels-emmer/agent-infra/tree/main/kit). One container + a socket-proxy sidecar; one SQLite ledger.

## Quick start (local)

```sh
cp .env.example .env           # set MCP_TOKEN=$(openssl rand -hex 32) and RUNNER_IMAGES=...
set -a; . ./.env; set +a
cargo run -- serve             # http://127.0.0.1:8798
curl -fsS http://127.0.0.1:8798/healthz
```

Fails closed: no `MCP_TOKEN` / `MCP_TOKEN_FILE` (≥ 16 chars) or no `RUNNER_IMAGES` → exits.

## Configuration

| Variable | Default | Notes |
| --- | --- | --- |
| `MCP_TOKEN` / `MCP_TOKEN_FILE` | — (required) | Bearer token; `MCP_TOKEN_FILE` wins; fail-closed. |
| `RUNNER_IMAGES` | — (required) | Comma-separated allowlist of pre-pulled image references, exact match. Fail-closed when empty. |
| `LAN_IP` | `192.0.2.10` | Host LAN address the compose port binding publishes on; override in `.env`. |
| `PORT` | `8798` | Container listen port; compose maps `${PORT:-8798}` on `LAN_IP`. |
| `BIND_HOST` | `0.0.0.0` | Keep `0.0.0.0` in the container; LAN-only is enforced by compose `ports:`. |
| `PUBLIC_BASE_URL` | `http://192.0.2.10:8798` | Advertised in `/openapi.json`. |
| `DB_PATH` | `/data/runner.db` | SQLite ledger (volume `agent-infra-runner-data`). |
| `DOCKER_PROXY_URL` | `http://dockerproxy:2375` | Write-capable containers-only socket proxy sidecar. |
| `RUN_DEFAULT_TIMEOUT_SECONDS` | `60` | Default per-run timeout. |
| `RUN_MAX_TIMEOUT_SECONDS` | `300` | Cap on `timeout_seconds`. |
| `RUN_MAX_OUTPUT_BYTES` | `262144` | Cap on returned stdout+stderr text. |
| `RUN_MAX_FILES` | `20` | Max entries in `files`. |
| `RUN_MAX_FILES_BYTES` | `2097152` | Max total decoded bytes in `files`. |
| `RUN_MAX_ENV` | `50` | Max entries in `env`. |
| `RUN_MEMORY_MB` | `512` | Memory limit (cap 2048). |
| `RUN_CPUS` | `1.0` | CPU limit (clamp 0.1–4.0). |
| `RUN_PIDS` | `128` | PID limit. |

## Install into your agent

See [INSTALL.md](INSTALL.md) — it has the copy-paste prompt to give your agent. Or:

```json
{
  "mcp": { "servers": { "runner": {
    "type": "remote",
    "url": "http://192.0.2.10:8798/mcp",
    "headers": { "Authorization": "Bearer {env:RUNNER_MCP_TOKEN}" },
    "disabled": false
  } } }
}
```

## CLI

```sh
runner serve | healthcheck | version
runner images
runner run <image> <cmd...> [--file <local>:<container-path>]... [--stdin <file>] [--env K=V]... [--timeout N] [--owner O]
runner runs [--owner O] [--limit N]
```

The HTTP commands use `RUNNER_BASE_URL` (default `http://127.0.0.1:$PORT`) and the token from `MCP_TOKEN`/`MCP_TOKEN_FILE`.

## Testing

`cargo test` — 33 tests: validation rules for image/cmd/env/files/stdin/owner, tar round-trip, `build_container_spec` isolation invariants, the run ledger, and job-flow tests against a mock Docker API (success, logs truncation, timeout + kill, start failure still deletes, non-zero exit), HTTP surface tests (401, openapi, `/v1/images`, `/healthz`), MCP dispatch tests (all 5 tools, usage-contract trigger phrases) and config fail-closed tests.

## Deploy

Server LAN-only on `192.0.2.10:8798`; the compose stack runs runner plus a `ghcr.io/tecnativa/docker-socket-proxy:0.3.0` sidecar (`CONTAINERS=1`, `POST=1`, socket mounted `ro`, no published ports) on `agent-infra-runner-net`. Pre-pull the allowlisted images on the host. Build the `linux/amd64` image on the Mac and ship it (`docs/DEPLOYMENT.md`).

## Licence

MIT — see [LICENSE](LICENSE).
