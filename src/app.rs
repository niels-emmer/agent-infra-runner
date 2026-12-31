//! HTTP + MCP router for runner: /healthz, /openapi.json, /mcp and the /v1 REST API.

use crate::config::Limits;
use crate::docker::{run_job, RunOptions};
use crate::server::RunnerServer;
use crate::store::Store;
use crate::validate::validate_job;
use agent_infra_kit::args::Args;
use agent_infra_kit::http;
use agent_infra_kit::mcp::RequestAuth;
use agent_infra_kit::openapi::build_openapi;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{any, get};
use axum::{middleware, Router};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::StreamableHttpService;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tower::Service;
use tower_http::limit::RequestBodyLimitLayer;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<Store>,
    pub limits: Arc<Limits>,
    pub docker_proxy_url: Arc<String>,
    pub poll_interval: Duration,
    pub token: Arc<String>,
    pub started: Instant,
    pub openapi: Arc<Value>,
    pub mcp: StreamableHttpService<RunnerServer, LocalSessionManager>,
}

/// Build the state (openapi document, MCP service) from the store, limits and token.
pub fn build_state(
    store: Arc<Store>,
    limits: Arc<Limits>,
    docker_proxy_url: String,
    poll_interval: Duration,
    token: String,
    public_base_url: &str,
) -> AppState {
    let server_store = store.clone();
    let server_limits = limits.clone();
    let server_proxy = docker_proxy_url.clone();
    let mcp = StreamableHttpService::new(
        move || {
            Ok(RunnerServer::new(
                server_store.clone(),
                server_limits.clone(),
                server_proxy.clone(),
                poll_interval,
            ))
        },
        Arc::new(LocalSessionManager::default()),
        http::streamable_config(&[]),
    );
    let openapi = build_openapi(
        "runner",
        VERSION,
        "Sandbox executor for agents. MCP (Streamable HTTP, JSON-RPC 2.0) at POST /mcp; everything except GET /healthz requires a bearer token. The x-mcp-tools extension lists the MCP tools and their JSON Schemas.",
        public_base_url,
        &RunnerServer::tool_defs(),
        api_paths(),
    );
    AppState {
        store,
        limits,
        docker_proxy_url: Arc::new(docker_proxy_url),
        poll_interval,
        token: Arc::new(token),
        started: Instant::now(),
        openapi: Arc::new(openapi),
        mcp,
    }
}

/// Build the axum application.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/openapi.json", get(openapi_handler))
        .route("/", get(root))
        .route("/mcp", any(mcp_handler))
        .route("/v1/runs", get(list_runs).post(create_run))
        .route("/v1/runs/{id}", get(get_run))
        .route("/v1/images", get(images))
        .layer(RequestBodyLimitLayer::new(1024 * 1024))
        .layer(middleware::from_fn(http::security_headers))
        .with_state(state)
}

fn api_paths() -> Value {
    json!({
        "/v1/runs": {
            "get": {
                "summary": "List runs (query: owner, since, status, limit)",
                "responses": {"200": {"description": "Run list"}, "401": {"description": "Unauthorized"}}
            },
            "post": {
                "summary": "Run one command: {image, cmd, stdin?, env?, files?, timeout_seconds?, owner?}",
                "responses": {"200": {"description": "Run result"}, "400": {"description": "Invalid request"}, "401": {"description": "Unauthorized"}}
            }
        },
        "/v1/runs/{id}": {
            "get": {"summary": "Get one run by id", "responses": {"200": {"description": "Run"}, "404": {"description": "Not found"}}}
        },
        "/v1/images": {
            "get": {"summary": "Allowed images and run limits", "responses": {"200": {"description": "Images and defaults"}}}
        }
    })
}

async fn healthz(State(st): State<AppState>) -> Json<Value> {
    Json(http::health_json(VERSION, st.started.elapsed()))
}

async fn openapi_handler(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    Json((*st.openapi).clone()).into_response()
}

async fn root(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    Json(json!({
        "service": "runner",
        "version": VERSION,
        "description": "Sandbox executor for agents",
        "docs": "https://github.com/niels-emmer/agent-infra-runner/blob/main/API.md",
        "mcp": "/mcp",
        "openapi": "/openapi.json",
        "health": "/healthz"
    }))
    .into_response()
}

async fn mcp_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    mut req: axum::extract::Request,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    req.extensions_mut()
        .insert(RequestAuth("default".to_string()));
    let mut service = st.mcp.clone();
    match service.call(req).await {
        Ok(resp) => resp.into_response(),
        Err(err) => {
            tracing::error!(%err, "mcp service error");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "internal error"})),
            )
                .into_response()
        }
    }
}

fn json_or_error(result: anyhow::Result<Value>) -> Response {
    match result {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

fn bad_request(message: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({"error": message}))).into_response()
}

fn args_from_body(body: &Value) -> Result<Args, Response> {
    body.as_object()
        .cloned()
        .ok_or_else(|| bad_request("request body must be a JSON object"))
}

async fn create_run(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    let args = match args_from_body(&body) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let job = match validate_job(&args, &st.limits) {
        Ok(job) => job,
        Err(err) => return bad_request(&err.to_string()),
    };
    let opts = RunOptions::new(job.timeout_seconds, st.poll_interval);
    let result = match run_job(&st.docker_proxy_url, &job, &st.limits, &opts).await {
        Ok(result) => result,
        Err(err) => {
            tracing::error!(%err, "run failed");
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": err.to_string()})),
            )
                .into_response();
        }
    };
    let output_bytes = (result.stdout.len() + result.stderr.len()) as i64;
    if let Err(err) = st.store.record(
        &result.run_id,
        job.owner.as_deref(),
        &job.image,
        &job.cmd,
        result.timed_out,
        result.exit_code,
        result.duration_ms,
        output_bytes,
    ) {
        tracing::error!(%err, "ledger record failed");
    }
    (StatusCode::OK, Json(result.to_json())).into_response()
}

#[derive(Deserialize)]
struct ListQuery {
    owner: Option<String>,
    since: Option<i64>,
    status: Option<String>,
    limit: Option<u64>,
}

async fn list_runs(
    State(st): State<AppState>,
    Query(q): Query<ListQuery>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    json_or_error(
        st.store
            .list(q.owner.as_deref(), q.since, q.status.as_deref(), q.limit),
    )
}

async fn get_run(
    State(st): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    match st.store.get(&id) {
        Ok(Some(value)) => (StatusCode::OK, Json(value)).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "run not found"})),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(%err, "get_run failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "internal error"})),
            )
                .into_response()
        }
    }
}

async fn images(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    Json(json!({
        "allowed": st.limits.images,
        "defaults": {
            "timeout_seconds": st.limits.default_timeout_seconds,
            "max_timeout_seconds": st.limits.max_timeout_seconds,
            "max_output_bytes": st.limits.max_output_bytes,
            "max_files": st.limits.max_files,
            "max_file_bytes": st.limits.max_files_bytes,
            "memory_mb": st.limits.memory_mb,
            "cpus": st.limits.cpus,
            "pids": st.limits.pids
        }
    }))
    .into_response()
}
