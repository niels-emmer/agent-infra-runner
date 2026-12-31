# Decision log — runner

## 2026-12-31 — initial design

- **What it is.** A sandbox executor: one command in a clean, disposable container, result
  returned synchronously. Use cases: verify behaviour on a clean base image; run an untrusted
  snippet without touching the host. Rejected: a long-running job queue/pool (v1 is synchronous
  with a timeout).
- **Docker access via a dedicated, write-capable, containers-only socket proxy sidecar**
  (`CONTAINERS=1`, `POST=1`, socket mounted `ro`, no published ports, private
  `agent-infra-runner-net`). The runner never mounts the host socket itself; every other Docker
  section (images, volumes, networks, exec, …) stays default-deny. The runner can create
  containers by design — containment is enforced by the fixed spec, not by Docker API limits.
- **The container spec is a pure, fixed function** (`spec::build_container_spec`) that never
  accepts raw Docker JSON from a caller: `NetworkMode: none`, `CapDrop: ["ALL"]`,
  `SecurityOpt: ["no-new-privileges"]`, `Memory`/`NanoCpus`/`PidsLimit` from env caps,
  `Tmpfs: /tmp`, `User: 10001:10001`, `WorkingDir: /work`, `Entrypoint:
  [cmd[0]]`, `Cmd: cmd[1..]`. No binds, no ports, no privileged, no cap_add, no devices, no
  extra hosts; unit tests assert their absence on the built JSON.
- **Image allowlist is required and fail-closed** (`RUNNER_IMAGES`, exact match). Images are
  pre-pulled by the operator: the runner never pulls (no registry access assumed; no surprise
  pulls under load).
- **stdin is materialised as a file `/work/.runner-stdin`**, not an attach/hijack stream. The
  socket proxy does not carry hijacked connections reliably, and `Create` with
  `OpenStdin`/`AttachStdin` would need an interactive upgrade. Documented in API/README/HELP.
  Rejected: implementing hijacked attach (proxy fragility) and dropping stdin support.
- **File map → tar archive** (`PUT /containers/{id}/archive?path=/`) built with the `tar` crate;
  entries owned by 10001:10001 (directory 0755, files 0644), paths strictly relative with no
  `.`/`..` segments. Rejected: mounting a host directory (defeats the no-mount rule) and
  echoing files through a shell (no shell, quoting risk).
- **Flow and resource control**: create → archive → start → poll inspect every 200 ms (interval
  injectable for tests) → kill on deadline → single non-followed logs GET with 8-byte-frame
  demux → exit code from inspect → **delete always** (including on start failure). Output is
  capped at `RUN_MAX_OUTPUT_BYTES` keeping the start (`truncated: true`); `exit_code` may be
  null when `timed_out`.
- **Ledger with no content:** SQLite `runs` row holds `{id, owner, image, cmd(JSON), status,
  exit_code, timed_out, duration_ms, output_bytes, created_at}`; stdout/stderr are never
  stored. `status` = `timeout` | `ok` (exit 0) | `error`.
- **Client**: `agent_infra_kit::simple_http` (blocking, plain HTTP) wrapped in
  `tokio::task::spawn_blocking` for the Docker proxy calls (atlas uses the same client);
  no TLS needed on the private network. `base64 = "0.22"` alongside rmcp's 0.23 in the lockfile
  (rmcp pulls 0.23 transitively) is accepted — two versions of a pure encoding crate is cheaper
  than rewriting against an unreleased API.
- **`RUNNER_IMAGES` unset/empty refuses to start** (fail closed) rather than starting with an
  empty allowlist and rejecting every job; the error names the variable and shows an example.
- **CLI**: `images`, `run` (`--file local:container`, `--stdin file`, `--env K=V`, `--timeout`,
  `--owner`), `runs` are thin HTTP clients over `/v1`.

## 2026-12-31 — fix: drop `LogConfig: none` so container logs are readable

- **Bug found in live verification:** a run returned `stdout` containing
  `{"message":"configured logging driver does not support reading"}` — Docker cannot serve
  `GET /containers/{id}/logs` for a container created with the `none` logging driver.
- **Fix:** omit `LogConfig` from `build_container_spec` so the daemon default applies
  (json-file with the host's `max-size 10m, max-file 3` rotation). The container is deleted
  after the run, so the log files go with it; host-side rotation bounds a runaway producer.
- **Test:** the spec invariant test now asserts `HostConfig` carries no `LogConfig` key.
  Re-verified live: `run` on `alpine:latest` returns the real stdout/stderr and exit code.

## 2026-12-31 — fix: decode HTTP chunked responses from the Docker proxy

- **Bug found in live verification:** `run` returned stdout shifted by four bytes with a trailing
  `\r\n0\r\n\r\n`. Docker's `GET /containers/{id}/logs` responds `Transfer-Encoding: chunked`
  (through the socket proxy too); `raw_http` took everything after the header terminator as the
  body without decoding chunk framing.
- **Fix:** `raw_http` now parses the response headers — chunked bodies go through
  `decode_chunked` (chunk extensions tolerated; malformed bodies error), and a `Content-Length`
  header truncates the buffer to its declared length.
- **Tests:** `decode_chunked_removes_framing_and_terminator`, and
  `chunked_log_stream_survives_decode_then_demux` (chunked, split-mid-frame body → demux →
  correct stdout/stderr). Re-verified live after redeploy.
