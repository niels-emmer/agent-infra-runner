# Security

## Reporting

Report suspected vulnerabilities privately via GitHub's "Report a vulnerability" (Security → Advisories) rather than a public issue.

## Model

runner is a **LAN-only** sandbox execution service, bearer-token protected. **The token grants the ability to run commands** in the operator-allowlisted images on the host, inside disposable containers capped by memory/CPU/PID/timeout/output limits with no network and no mounts. Threat model: [docs/threat-models/runner.md](docs/threat-models/runner.md).

- Do not expose the service to the public internet.
- **The Docker socket lives only in the `dockerproxy` sidecar** (`CONTAINERS=1`, `POST=1`), reachable only on the private `agent-infra-runner-net`; never mount the socket into the runner itself.
- The runner never forwards caller-supplied Docker JSON: the container spec is built by a pure, tested function (`src/spec.rs`) with **no binds, no ports, no privileged, no cap_add, no devices, network none, all caps dropped, no-new-privileges**.
- Never put secrets in `cmd`, `env`, `files` or `stdin` — they are visible to the container and `cmd` is recorded in the ledger.
- Images are operator-controlled and must be pre-pulled (`docker pull`); the runner never pulls.
- Never commit `.env` or tokens. Tokens in the repo are only ever test fixtures.
- Container: non-root uid 10001, read-only rootfs, `cap_drop: ALL`, `no-new-privileges`, own Docker network.
