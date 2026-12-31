# Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
```

Local server (needs a Docker API plus pre-pulled images):

```sh
cp .env.example .env
sed -i '' 's/^MCP_TOKEN=.*/MCP_TOKEN='"$(openssl rand -hex 32)"'/' .env
# set RUNNER_IMAGES to images that exist in your local Docker, and DOCKER_PROXY_URL
set -a; . ./.env; set +a
cargo run -- serve             # 127.0.0.1:8798
```

Tests: `tests/mock_docker.rs` (shared) + `tests/docker_mock.rs` drive the job flow against a
mock Docker API on `127.0.0.1:0` (success/exit code, output truncation, timeout+kill,
start failure still deletes, non-zero exit → status `error`); `tests/dispatch.rs` runs the MCP
tools; `tests/http.rs` covers 401s, `GET`/`DELETE /mcp` → 405, `/v1/images`, openapi; `tests/
store.rs` covers the ledger; `tests/config.rs` covers the fail-closed `RUNNER_IMAGES` parse.
Unit tests in `src/validate.rs`, `src/spec.rs`, `src/tar.rs` cover every rule and the spec
invariants. No real Docker needed, no network.

Add a tool in three places: `tool_defs()` (schema), `dispatch_inner()` (handler), `API.md` +
`README.md`. Keep `tool_defs()` as the only tool list so `/openapi.json` stays in sync.

Dependency updates: `cargo update`, rerun tests + `cargo audit`; Dependabot opens weekly PRs.

Conventions: see the suite `docs/CONVENTIONS.md`. No secrets in repo or tests.
