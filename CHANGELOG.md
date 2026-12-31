# Changelog

## [0.1.0] — 2026-12-31

- Initial release: sandbox executor — one command per clean, disposable, allowlisted container
  through a write-capable containers-only Docker socket-proxy sidecar; fixed hardened spec
  (network none, caps dropped, no-new-privileges, memory/CPU/PID caps, timeout + kill, output
  caps), `/work` file map + stdin file, always-delete cleanup, SQLite run ledger (no
  stdout/stderr); five MCP tools (`help`, `images`, `run`, `list_runs`, `get_run`); REST
  `/v1/runs`, `/v1/runs/{id}`, `/v1/images`; CLI; hardened container + proxy sidecar.
