# runner — working contract

Sandbox executor for agents: run one command in a clean, disposable container (allowlisted images only; network none; caps dropped; memory/CPU/PID/timeout/output caps) through a **write-capable, containers-only** Docker socket-proxy sidecar. **MCP over Streamable HTTP + HTTP API, LAN-only, bearer-token protected.** No UI, no user accounts.

Suite context: `agent-infra` (https://github.com/niels-emmer/agent-infra) — shared conventions in its `docs/CONVENTIONS.md`; shared crate `agent-infra-kit` pinned in `Cargo.toml`.

## Commands

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
cargo run -- serve          # needs MCP_TOKEN (>=16 chars) AND RUNNER_IMAGES; PORT (default 8798), DB_PATH, DOCKER_PROXY_URL
```

## Architecture map

- `src/validate.rs` — job validation: exact image allowlist match, `cmd` argv rules, `env`/`files`/`stdin`/`owner` limits (`Job` struct).
- `src/spec.rs` — `build_container_spec`: the **pure, fixed** container spec (no binds/ports/privileged/cap_add/devices, network none, caps dropped, no-new-privileges, memory/nano-cpus/pids, Tmpfs /tmp, User 10001:10001, WorkingDir /work).
- `src/tar.rs` — builds the `/work` tar archive (`files` + `/work/.runner-stdin`), entries owned by 10001:10001.
- `src/docker.rs` — the job flow against the Docker proxy: create → optional archive PUT → start → poll inspect → kill on deadline → logs demux → **always** delete; `RunOptions` holds injectable poll interval/timeout.
- `src/store.rs` — SQLite run ledger (`runs`), `status_for`, `list`/`get`/`insert`; never stores stdout/stderr.
- `src/server.rs` — `RunnerServer` (rmcp `ServerHandler`), `tool_defs()` (shared with OpenAPI), `HELP`, dispatch.
- `src/app.rs` — axum router: `/healthz` (open), `/openapi.json` + `/mcp` + `/` (bearer), `/v1/runs` GET/POST, `/v1/runs/{id}`, `/v1/images`; `GET`/`DELETE /mcp` → 405.
- `src/config.rs` — env config (`PORT`, `BIND_HOST`, `PUBLIC_BASE_URL`, `DB_PATH`, `DOCKER_PROXY_URL`, required `RUNNER_IMAGES`, run limits).
- `src/main.rs` — clap CLI: `serve`, `healthcheck`, `version`, HTTP client subcommands (`images`, `run`, `runs`).
- `tests/` — `docker_mock.rs` (job flow against a mock Docker API), `dispatch.rs`, `http.rs`, `store.rs`, `config.rs`, `mock_docker.rs` (shared mock).

## Invariants / traps

- **Bearer on everything except `GET /healthz`**. `MCP_TOKEN_FILE` wins over `MCP_TOKEN`; fail-closed; constant-time compare.
- **`RUNNER_IMAGES` is required**: unset/empty → the service refuses to start (fail closed). Image match is exact; `image_not_allowed` lists the allowed images. Images must be pre-pulled; the runner never pulls.
- **The container spec is a pure function and must stay fixed.** No `Binds`, `PortBindings`, `Privileged`, `CapAdd`, `Devices`, `ExtraHosts`; `NetworkMode: none`; `CapDrop: ["ALL"]`; `SecurityOpt: ["no-new-privileges"]`; `Tmpfs: {"/tmp": ...}`; **no `LogConfig`** — the daemon default is required so `GET /containers/{id}/logs` can read the output (`none` returns "logging driver does not support reading"). A unit test asserts these invariants on the built JSON. Never accept raw Docker JSON from a caller.
- **The Docker socket lives only in the `dockerproxy` sidecar** (`CONTAINERS=1`, `POST=1`, read-only mount, no published ports, private `agent-infra-runner-net`). The runner never mounts the socket itself.
- **`stdin` is a file (`/work/.runner-stdin`)**, not an attach/hijack stream — the proxy does not carry hijacked connections. Documented in API/README/HELP.
- **The container is always deleted** (cleanup path) even on start failure/timeout; on deadline `kill` is called and `timed_out: true`; `exit_code` may be null then.
- **Output caps**: stdout+stderr capped at `RUN_MAX_OUTPUT_BYTES` (`truncated: true`, start kept); logs are read with a single non-followed `GET /logs` after exit (demux of the 8-byte multiplexed frames).
- **The ledger never stores stdout/stderr** — only `{id, owner, image, cmd, status, exit_code, timed_out, duration_ms, output_bytes, created_at}`. `status` = `timeout` | `ok` (exit 0) | `error`.
- Never log tokens, Authorization headers, query strings or bodies.
- **Agent usage contract stays in sync:** MCP `instructions`, `HELP`, tool descriptions and `AGENT-USAGE.md` carry the same when-to-use triggers; change them together.
- `API.md`/`README.md`/`CHANGELOG.md` stay true in the same change that alters a tool, arg or endpoint.
- Commit messages: `[ai]` + lifecycle report for non-trivial changes. Do not commit `.env`.

## Deploy (summary — full runbook in `docs/DEPLOYMENT.md`)

Host `server` (`ssh server`, `192.0.2.10`, user `deploy`); deploy dir `/home/deploy/docker/agent-infra-runner/`. Two containers on `agent-infra-runner-net`: `agent-infra-runner` (mem 512m) and `agent-infra-runner-dockerproxy` (`ghcr.io/tecnativa/docker-socket-proxy:0.3.0`, `CONTAINERS=1`, `POST=1`, `/var/run/docker.sock:ro`, no published ports). Pre-pull the allowlisted images on the host (`docker pull <image>`); build the runner image on the Mac for `linux/amd64`, ship + load, `docker compose up -d --no-build`. Host `.env` (600): `MCP_TOKEN`, `LAN_IP`, `PORT=8798`, `PUBLIC_BASE_URL`, `RUNNER_IMAGES`, optional `RUN_*` limits.

## Pointers

- API contract: `API.md` · Install prompt: `INSTALL.md` · Agent usage: `AGENT-USAGE.md` · Decisions: `docs/decision-log.md`
- Threat model: `docs/threat-models/runner.md`
- Suite conventions: https://github.com/niels-emmer/agent-infra/blob/main/docs/CONVENTIONS.md
