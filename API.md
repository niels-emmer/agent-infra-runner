# runner — Agent API

Machine-readable spec: `GET /openapi.json` (bearer token required; includes `x-mcp-tools` with JSON Schemas for every tool).

- **Base URL (LAN):** `http://192.0.2.10:8798`
- **MCP endpoint:** `POST http://192.0.2.10:8798/mcp` (MCP Streamable HTTP, stateless, JSON-RPC 2.0, JSON responses)
- **Auth:** `Authorization: Bearer $RUNNER_MCP_TOKEN` on every path except `GET /healthz`
- **Liveness:** `GET /healthz` → `{"status":"ok","version":"0.1.0","uptime_s":123}` (no auth)

## Connect

OpenCode (`opencode.json`, under `mcp.servers`):

```json
{
  "mcp": {
    "servers": {
      "runner": {
        "type": "remote",
        "url": "http://192.0.2.10:8798/mcp",
        "headers": { "Authorization": "Bearer {env:RUNNER_MCP_TOKEN}" },
        "disabled": false
      }
    }
  }
}
```

Token file: `~/.config/opencode/agent-infra.env` (`RUNNER_MCP_TOKEN=...`, mode 600, sourced from `~/.zshenv`).

Generic MCP Streamable HTTP client: URL `http://192.0.2.10:8798/mcp`, header `Authorization: Bearer <token>`, protocol `2025-06-18`, transport `streamable-http`, no session handling needed.

### Raw JSON-RPC examples

The Streamable HTTP transport needs `Accept: application/json, text/event-stream`; a request without it is answered `406`.

```sh
TOKEN="$RUNNER_MCP_TOKEN"
BASE="http://192.0.2.10:8798"
ACCEPT='Accept: application/json, text/event-stream'

# initialize
curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"agent","version":"1.0"}}}'

# tools/list
curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'

# tools/call — images (allowlist + limits)
curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"images","arguments":{}}}'

# tools/call — run a command in a clean image
curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"run","arguments":{"image":"debian:bookworm-slim","cmd":["sh","-c","echo hello from the sandbox; id"],"timeout_seconds":30}}}'
```

## Tools

When to call these (the usage contract): [AGENT-USAGE.md](AGENT-USAGE.md) — also mirrored in the MCP server `instructions` and each tool description.

Every tool returns `structuredContent` plus the same JSON in `content[0].text`.

### `help`
No arguments. Returns the usage guide (`{"help":"..."}`).

### `images`
No arguments. Returns `{"allowed": ["debian:bookworm-slim", …], "defaults": {"timeout_seconds", "max_timeout_seconds", "max_output_bytes", "max_files", "max_file_bytes", "memory_mb", "cpus", "pids"}}`.

### `run`
| Arg | Type | Notes |
| --- | --- | --- |
| `image` | string | required; exact match in the allowlist, else `image_not_allowed` (error lists the allowed images) |
| `cmd` | string[] | required; argv, 1–100 items, each 1–4096 chars, no control characters; no shell (`Entrypoint = cmd[0]`, `Cmd = cmd[1..]`) |
| `stdin` | string | optional, ≤ 1 MiB; written to `/work/.runner-stdin` inside the container |
| `env` | object | optional, ≤ 50 entries, keys `^[A-Z_][A-Z0-9_]{0,63}$`, values ≤ 4096 chars, no NUL; never inherits the host env |
| `files` | object | optional, ≤ 20 entries, path → base64; relative paths only (`[A-Za-z0-9._/-]`, no `.`/`..` segments, ≤ 200 chars), total decoded ≤ 2 MiB; materialised under `/work` |
| `timeout_seconds` | integer | optional; default `RUN_DEFAULT_TIMEOUT_SECONDS`, capped at `RUN_MAX_TIMEOUT_SECONDS` |
| `owner` | string | optional; 1–100 chars, recorded in the ledger |

Returns `{"run_id", "image", "exit_code", "timed_out", "truncated", "duration_ms", "stdout", "stderr"}`. `exit_code` may be null when `timed_out` is true. `truncated` is true when stdout/stderr were capped at `RUN_MAX_OUTPUT_BYTES` (the start is kept). The container is always deleted after the run, including on error or timeout.

### `list_runs`
`owner?`, `since?` (epoch seconds), `status?` (`ok|error|timeout`), `limit?` (default 50, max 200). Returns `{"runs": [ledger row…], "count": N}` newest first. Ledger row: `{run_id, owner, image, cmd, status, exit_code, timed_out, duration_ms, output_bytes, created_at}`. **No stdout/stderr is stored.**

### `get_run`
`run_id` (required). Returns one ledger row, or an error `run not found`.

## REST API (bearer)

```sh
# run synchronously
curl -fsS -X POST "$BASE/v1/runs" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"image":"alpine:3.20","cmd":["sh","-c","echo hi; exit 3"],"timeout_seconds":20,"owner":"agent-1"}'

# ledger / images
curl -fsS "$BASE/v1/runs?owner=agent-1&status=ok&limit=20" -H "Authorization: Bearer $TOKEN"
curl -fsS "$BASE/v1/runs/<run_id>" -H "Authorization: Bearer $TOKEN"
curl -fsS "$BASE/v1/images" -H "Authorization: Bearer $TOKEN"
```

Errors are `{"error":"…"}` (400 validation, 401 unauthorized, 404 unknown run_id).

## Limits / errors

- Image allowlist: `RUNNER_IMAGES` (required). `image_not_allowed` lists the allowed images.
- Run limits: timeout default/cap, `RUN_MAX_OUTPUT_BYTES`, `RUN_MAX_FILES`/`RUN_MAX_FILES_BYTES`, `RUN_MAX_ENV`, `RUN_MEMORY_MB`, `RUN_CPUS`, `RUN_PIDS`.
- Validation errors: machine-readable `{"error":"…"}` in `structuredContent` / JSON body.
- Unknown tool → `isError: true` with `{"error":"unknown tool: …"}`.
