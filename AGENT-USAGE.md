<!-- agent-infra:runner:start -->
# runner — when your agent should use it

runner is a sandbox executor: one command in a clean, disposable container — network-none, capability-less, memory/CPU/PID-capped, killed at a timeout — returning exit code, stdout and stderr. This block is the always-on usage contract — copy it into your agent's global instructions (see [INSTALL.md](INSTALL.md)).

## When to use

- To verify behaviour on a **clean base image** (does this script/command work on debian:bookworm-slim, not just my laptop?) or to run an **untrusted or isolated snippet** without touching the host.
- NOT for long-lived services, network access or anything needing host files — the container has no network and no mounts.
- Always check `images()` first: `image` must be an exact match in the operator's allowlist.

## Tool flow

1. `images()` — the allowed images and the run limits (timeout, output, files, memory, cpus, pids).
2. `run(image, cmd, stdin?, env?, files?, timeout_seconds?, owner?)` — run one command: `cmd` is an argv array (no shell); `env` is a literal string map (never the host environment); `files` maps relative paths to base64 content, materialised under `/work`; `stdin` is written to `/work/.runner-stdin` (read it there — there is no attach stream); `timeout_seconds` defaults to the config default and is capped at the max.
3. `list_runs(owner?, since?, status?, limit?)` — the ledger, newest first (no stdout/stderr stored).
4. `get_run(run_id)` — one ledger row.
5. `help` — the full guide.

## Rules

- The container has no network (`NetworkMode: none`), all caps dropped, no-new-privileges, no binds, no ports, no devices.
- `exit_code` may be null when `timed_out: true`; `truncated: true` means output was capped (the start is kept).
- Never put secrets in `cmd`, `env`, `files` or `stdin` — the container sees them, and `cmd` is recorded in the ledger.
- `image_not_allowed` lists the allowed images — do not try to circumvent the allowlist.

## If runner is not connected

Say runner is unavailable and do not pretend to have run anything. Fall back to a local command only when the user accepts that it runs on the host, and report the gap.
<!-- agent-infra:runner:end -->
