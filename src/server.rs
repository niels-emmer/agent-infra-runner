//! MCP server implementation for runner (rmcp `ServerHandler` + tool dispatch).

use crate::config::Limits;
use crate::docker::{run_job, RunOptions};
use crate::store::Store;
use crate::validate::validate_job;
use agent_infra_kit::args::{self, Args};
use agent_infra_kit::mcp::{err_json, ok_json, schema, tool};
use rmcp::model::*;
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData, ServerHandler};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

pub const HELP: &str = r#"# runner — sandbox executor

Run one command in a clean, disposable container and return exit code, stdout and stderr.

## When to use
- To verify behaviour on a clean base image (does this install/run on debian:bookworm-slim?).
- To run an untrusted or isolated snippet without touching the host.
- NOT for long-lived services, network access, or anything needing host files — the container has no network and no mounts.

## Tool flow
1. `images()` — the allowed images and the run limits (timeout, output, files, memory, cpus, pids).
2. `run(image, cmd, stdin?, env?, files?, timeout_seconds?, owner?)` — run one command.
   - `image` must be an exact match in `images().allowed` (else `image_not_allowed`).
   - `cmd` is an argv array (no shell); `env` is a string map; `files` maps relative paths to base64 content.
   - `stdin` is written to the file `/work/.runner-stdin` inside the container (read it there; there is no attach stream).
   - Returns `{run_id, image, exit_code, timed_out, truncated, duration_ms, stdout, stderr}`.
3. `list_runs(owner?, since?, status?, limit?)` — the ledger, newest first (no stdout/stderr stored).
4. `get_run(run_id)` — one ledger row.
5. `help` — this guide.

## Rules
- The container has no network (`NetworkMode: none`), all caps dropped, no-new-privileges, no binds, no ports, no devices.
- `timeout_seconds` defaults to the configured default and is capped at the max; on deadline the container is killed (`timed_out: true`).
- Output is capped at `max_output_bytes` (`truncated: true`, the start is kept).
- The container is always deleted after the run, even on error.
- Never put secrets in `cmd`, `env`, `files` or `stdin` — they are visible to the container and recorded in the ledger (`cmd` only).

## REST (same bearer token)
- `POST /v1/runs` · `GET /v1/runs?owner=&since=&status=&limit=` · `GET /v1/runs/{id}` · `GET /v1/images`
- `GET /healthz` (open) · `GET /openapi.json`
"#;

#[derive(Clone)]
pub struct RunnerServer {
    pub store: Arc<Store>,
    pub limits: Arc<Limits>,
    pub docker_proxy_url: Arc<String>,
    pub poll_interval: Duration,
}

impl RunnerServer {
    pub fn new(
        store: Arc<Store>,
        limits: Arc<Limits>,
        docker_proxy_url: String,
        poll_interval: Duration,
    ) -> Self {
        Self {
            store,
            limits,
            docker_proxy_url: Arc::new(docker_proxy_url),
            poll_interval,
        }
    }

    /// Tool definitions — shared by `tools/list` and `/openapi.json`.
    pub fn tool_defs() -> Vec<Tool> {
        vec![
            tool(
                "help",
                "Return the onboarding and usage guide for runner.",
                schema(json!({}), &[]),
            ),
            tool(
                "images",
                "Use BEFORE run to see the allowed images and the run limits (timeout, output, files, memory, cpus, pids).",
                schema(json!({}), &[]),
            ),
            tool(
                "run",
                "Use to verify behaviour on a clean base image or run an untrusted snippet in isolation. Run one command in a clean, disposable container (no network, no mounts, caps dropped) and return exit code, stdout and stderr. `image` must be in images().allowed; `cmd` is an argv array (no shell); `stdin` is written to /work/.runner-stdin; the container is always deleted.",
                schema(
                    json!({
                        "image": {"type": "string", "description": "Exact image name from images().allowed, e.g. debian:bookworm-slim"},
                        "cmd": {"type": "array", "items": {"type": "string"}, "description": "argv array, 1-100 items, no control characters, no shell"},
                        "stdin": {"type": "string", "description": "Optional UTF-8 written to /work/.runner-stdin (<= 1 MiB)"},
                        "env": {"type": "object", "additionalProperties": {"type": "string"}, "description": "Optional env map, keys ^[A-Z_][A-Z0-9_]{0,63}$"},
                        "files": {"type": "object", "additionalProperties": {"type": "string"}, "description": "Optional map of relative path -> base64 content, materialised under /work"},
                        "timeout_seconds": {"type": "integer", "description": "Optional, default RUN_DEFAULT_TIMEOUT_SECONDS, capped at RUN_MAX_TIMEOUT_SECONDS"},
                        "owner": {"type": "string", "description": "Optional owner recorded in the ledger (<= 100 chars)"}
                    }),
                    &["image", "cmd"],
                ),
            ),
            tool(
                "list_runs",
                "Use to inspect the run ledger (newest first, no stdout/stderr stored) with optional filters.",
                schema(
                    json!({
                        "owner": {"type": "string"},
                        "since": {"type": "integer", "description": "Unix epoch seconds; only runs created at or after"},
                        "status": {"type": "string", "enum": ["ok", "error", "timeout"]},
                        "limit": {"type": "integer", "description": "Max rows, default 50 (cap 200)"}
                    }),
                    &[],
                ),
            ),
            tool(
                "get_run",
                "Use to fetch one ledger row by run_id (the run_id returned by run).",
                schema(json!({"run_id": {"type": "string"}}), &["run_id"]),
            ),
        ]
    }

    fn arg_err(e: String) -> anyhow::Error {
        anyhow::anyhow!(e)
    }

    /// Dispatch a tool call. Public so integration tests can exercise it directly.
    pub async fn dispatch(&self, name: &str, args: &Args) -> CallToolResult {
        match self.dispatch_inner(name, args).await {
            Ok(value) => ok_json(value),
            Err(err) => err_json(err.to_string()),
        }
    }

    async fn dispatch_inner(&self, name: &str, args: &Args) -> anyhow::Result<Value> {
        match name {
            "help" => Ok(json!({ "help": HELP })),
            "images" => Ok(json!({
                "allowed": self.limits.images,
                "defaults": {
                    "timeout_seconds": self.limits.default_timeout_seconds,
                    "max_timeout_seconds": self.limits.max_timeout_seconds,
                    "max_output_bytes": self.limits.max_output_bytes,
                    "max_files": self.limits.max_files,
                    "max_file_bytes": self.limits.max_files_bytes,
                    "memory_mb": self.limits.memory_mb,
                    "cpus": self.limits.cpus,
                    "pids": self.limits.pids
                }
            })),
            "run" => {
                let job = validate_job(args, &self.limits)?;
                let opts = RunOptions::new(job.timeout_seconds, self.poll_interval);
                let result = run_job(&self.docker_proxy_url, &job, &self.limits, &opts).await?;
                let output_bytes = (result.stdout.len() + result.stderr.len()) as i64;
                self.store.record(
                    &result.run_id,
                    job.owner.as_deref(),
                    &job.image,
                    &job.cmd,
                    result.timed_out,
                    result.exit_code,
                    result.duration_ms,
                    output_bytes,
                )?;
                Ok(result.to_json())
            }
            "list_runs" => {
                let owner = args::opt_str(args, "owner").map_err(Self::arg_err)?;
                let since = args::opt_u64(args, "since")
                    .map_err(Self::arg_err)?
                    .map(|v| v as i64);
                let status = args::opt_str(args, "status").map_err(Self::arg_err)?;
                let limit = args::opt_u64(args, "limit").map_err(Self::arg_err)?;
                self.store
                    .list(owner.as_deref(), since, status.as_deref(), limit)
            }
            "get_run" => {
                let run_id = args::require_str(args, "run_id").map_err(Self::arg_err)?;
                match self.store.get(&run_id)? {
                    Some(row) => Ok(row),
                    None => Err(anyhow::anyhow!("run not found: {run_id}")),
                }
            }
            other => Err(anyhow::anyhow!("unknown tool: {other}")),
        }
    }
}

impl ServerHandler for RunnerServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("runner", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Sandbox executor for agents. Call `help` first. Use to verify behaviour on a clean base image or run an untrusted snippet in isolation: `images()` shows the allowed images and limits, then `run(image, cmd, stdin?, env?, files?, timeout_seconds?, owner?)` runs one command in a clean, disposable container (no network, no mounts, caps dropped) and returns exit code, stdout and stderr. `stdin` is written to /work/.runner-stdin. The container is always deleted; output is capped and the run is recorded in the ledger (no stdout/stderr).",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(Self::tool_defs()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        let result = self.dispatch(&request.name, &args).await;
        Ok(result.into())
    }
}
