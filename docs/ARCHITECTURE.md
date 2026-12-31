# Architecture

```
agent client ──POST /mcp (bearer)──┐
CLI / script ──/v1 (bearer)────────┤  axum app (src/app.rs)
                                   ├─ /healthz  (open)
                                   ├─ /openapi.json, /  (bearer)
                                   ├─ /v1/runs, /v1/runs/{id}, /v1/images  (bearer)
                                   └─ /mcp  →  StreamableHttpService<RunnerServer>  (rmcp)
                                                    │
                                              RunnerServer::dispatch  (src/server.rs)
                                                    │
                         validate (src/validate.rs) → Job
                                                    │
                         spec (src/spec.rs)   +   tar (src/tar.rs)   → docker::run_job (src/docker.rs)
                                                    │
                                     docker-socket-proxy sidecar (CONTAINERS=1, POST=1)
                                                    │
                                              Docker Engine API
                                                    │
                                     SQLite ledger /data/runner.db (no stdout/stderr)
```

- **Job flow (`src/docker.rs`).** `create` (`POST /containers/create?name=agent-infra-runner-<short>`)
  → `PUT /containers/{id}/archive?path=/` when `files`/`stdin` are present → `start` → poll
  `GET /containers/{id}/json` every `poll_interval` until `State.Running == false` or the
  deadline (then `POST /containers/{id}/kill?signal=KILL`, `timed_out: true`) → `GET
  /containers/{id}/logs?stdout=1&stderr=1` and demultiplex (8-byte frames) into stdout/stderr
  with the byte cap → `exit_code` from `State.ExitCode` → **`DELETE /containers/{id}?force=1&v=0`
  on every path, including errors**.
- **Pure pieces.** `validate::validate_job` turns MCP args into a `Job`; `spec::build_container_spec`
  returns the fixed Docker JSON (unit-tested for absence of binds/ports/privileged/cap_add/
  devices); `tar::build_work_tar` builds the `/work` archive (entries owned 10001:10001, plus
  `/work/.runner-stdin` when stdin is given).
- **stdin is a file.** No attach/hijack stream is opened through the socket proxy; stdin is
  materialised as `/work/.runner-stdin` inside the container.
- **Ledger (`src/store.rs`).** One SQLite database at `/data/runner.db`; `runs` rows hold
  summary only (`id, owner, image, cmd, status, exit_code, timed_out, duration_ms,
  output_bytes, created_at`). stdout/stderr are never stored.
- **MCP.** The stateless rmcp `StreamableHttpService` gets a fresh `RunnerServer` per request
  (sharing the store, limits, proxy URL); the bearer check runs in the axum handler; `GET`/
  `DELETE /mcp` → 405. `tool_defs()` is the single source for `tools/list` and `x-mcp-tools`.
- **CLI.** `serve`/`healthcheck`/`version` are local; `images`/`run`/`runs` are thin HTTP
  clients over `/v1` (the CLI `run` reads `--file`/`--stdin` locals and posts the JSON job).
