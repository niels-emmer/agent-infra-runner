# Threat model — runner

Scope: a LAN-only, single-bearer-token sandbox executor that runs one command in a disposable
container on the host Docker daemon via a write-capable, containers-only socket proxy.

## Assets
- The bearer token — **grants the ability to run arbitrary commands** in the allowlisted images
  on the host, within the configured container caps.
- The host Docker daemon (the write-capable proxy is the sharp edge).
- The allowlisted images on the host (must be trusted; runner does not verify them).
- The run ledger (`/data/runner.db`): who ran what, exit code, duration — no output content.
- The host and other containers (must not be reachable from a run).

## Trust boundaries
- Internet ↔ LAN: not exposed; compose binds only the host LAN IP, no NPM/public.
- Any LAN host ↔ runner: bearer token required on every path except `/healthz`.
- runner ↔ Docker API: through the dedicated `dockerproxy` sidecar (`CONTAINERS=1`, `POST=1`)
  on the private `agent-infra-runner-net`; the host socket is mounted only into the sidecar.
- Job container ↔ host: fixed spec — `NetworkMode: none`, `CapDrop: ALL`,
  `no-new-privileges`, no binds, no ports, no devices, `User: 10001:10001`, `Tmpfs: /tmp`,
  memory/nano-cpus/pids limits, timeout + kill.
- Runner container ↔ host: non-root uid 10001, read-only rootfs, cap_drop ALL,
  no-new-privileges, own bridge network, single `/data` volume.

## STRIDE

| Threat | Vector | Mitigation |
| --- | --- | --- |
| Spoofing | Stolen/leaked bearer token | Random 256-bit token (`openssl rand -hex 32`); never logged; constant-time compare; token in host `.env` + client env file (0600). Single shared token — AR-1. |
| Tampering | Malicious job trying to escape the sandbox | Fixed pure spec (unit-tested invariants): no binds/ports/privileged/cap_add/devices/extra hosts; all caps dropped; no-new-privileges; network none; non-root uid inside; caller-supplied Docker JSON is never accepted. |
| Tampering | Uploading files outside `/work` | Path rules: relative only, `[A-Za-z0-9._/-]`, no `.`/`..` segments, no empty segments, ≤200 chars; total decoded ≤2 MiB and ≤20 files; tar entries re-derived from validated paths. |
| Tampering | Arg/env injection (`cmd` run through a shell) | No shell: `Entrypoint = [cmd[0]]`, `Cmd = cmd[1..]`; `cmd` items reject control characters; `env` keys/values restricted; host env never inherited. |
| Repudiation | Who ran what? | Ledger row per run (`owner` self-declared, image, cmd, status, exit code, duration); `owner` is not authenticated — AR-1. stdout/stderr are not recorded. |
| Information disclosure | Job output containing secrets | Ledger never stores stdout/stderr; request logs never carry bodies; callers are told not to put secrets in `cmd`/`env`/`files`/`stdin` (AGENT-USAGE). `cmd` is recorded — reminder in docs. |
| Denial of service | Fork bomb / memory / CPU hog / infinite loop | `PidsLimit`, `Memory`, `NanoCpus`, timeout + `kill` on deadline, output cap, always-delete cleanup; host-side caps for the runner container (512m mem, 128 pids, 1 cpu) and the proxy (128m, 64 pids). |
| Denial of service | Container-registry pull storms | The runner never pulls images; runs are restricted to the pre-pulled allowlist. |
| Elevation of privilege | Compromised runner process using the Docker socket | The runner does not hold the socket; its only Docker access is the proxy, which is limited to container endpoints (no images/volumes/networks/exec/socket-glue). The code path that builds Docker requests is narrow and driven only by validated fields. |
| Elevation of privilege | Leftover containers after crash | Containers are always deleted (cleanup path, including error/timeout); a leftover is visible via `docker ps -a --filter name=agent-infra-runner-` and is itself network-none/hardened. |
| SSRF | Caller-controlled URL | None: `DOCKER_PROXY_URL` is fixed from env; no URLs are accepted from callers. |

## Accepted risks

- **AR-1 — One shared bearer token, self-declared `owner`:** any token holder can run commands in
  the allowlisted images and see the ledger. Accepted for v1 (trusted local agents); per-agent
  tokens/capabilities are Keyward's job.
- **AR-2 — A compromised runner process can still create containers via the write-capable proxy,
  but only on the containers endpoints.** The spec is fixed and tested, so the escape would be
  at the Docker API level (e.g. abusing container-create fields the code never sets). Mitigated
  by code review, the narrow code path, the pinned proxy image, the private network, and the
  absence of published ports on the proxy. Residual risk depends on the proxy's own policy
  remaining `CONTAINERS=1` only.
- **AR-3 — Images are trusted as-is.** Whatever is inside an allowlisted image runs. Operators
  must pull and pin only images they trust; no signature verification in v1.
- **AR-4 — No global concurrency limit on runs.** Each run is capped individually; a token
  holder can still serialise many runs (bounded by the client timeout). Accepted for v1.
- **AR-5 — `cmd` is stored in the ledger.** It is not a secret store: callers must not pass
  secrets on the command line (documented).

## Residual
No per-agent authorisation, no image signature verification, no queue/fairness, no stdout/stderr
persistence (so no post-run log archaeology).
