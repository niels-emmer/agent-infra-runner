//! HTTP surface tests: auth 401, openapi paths + tool schemas, /v1/images, /healthz.

mod mock_docker;

use agent_infra_kit::sqlite::Db;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use mock_docker::{start_mock, MockState};
use runner::app::{build_router, build_state};
use runner::config::Limits;
use runner::store::Store;
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

const TOKEN: &str = "test-token-0123456789";

fn limits() -> Limits {
    Limits {
        images: vec!["alpine:3.20".into()],
        default_timeout_seconds: 60,
        max_timeout_seconds: 300,
        max_output_bytes: 262_144,
        max_files: 20,
        max_files_bytes: 2_097_152,
        max_env: 50,
        memory_mb: 512,
        cpus: 1.0,
        pids: 128,
    }
}

async fn app() -> (axum::Router, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path().join("runner.db")).unwrap();
    let store = Arc::new(Store::new(db).unwrap());
    let (base, _state) = start_mock(MockState::default()).await;
    let state = build_state(
        store,
        Arc::new(limits()),
        base,
        Duration::from_millis(5),
        TOKEN.to_string(),
        "http://192.0.2.10:8798",
    );
    (build_router(state), dir)
}

async fn get(app: &axum::Router, path: &str, auth: bool) -> (StatusCode, serde_json::Value) {
    let mut req = Request::builder().uri(path).method("GET");
    if auth {
        req = req.header("authorization", format!("Bearer {TOKEN}"));
    }
    let resp = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

#[tokio::test]
async fn healthz_is_open_and_everything_else_needs_a_bearer() {
    let (app, _dir) = app().await;
    let (status, body) = get(&app, "/healthz", false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");

    for path in ["/", "/openapi.json", "/v1/images", "/v1/runs"] {
        let (status, body) = get(&app, path, false).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(body["error"], "unauthorized");
    }
}

#[tokio::test]
async fn openapi_lists_paths_and_tool_schemas() {
    let (app, _dir) = app().await;
    let (status, doc) = get(&app, "/openapi.json", true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(doc["openapi"], "3.1.0");
    assert_eq!(doc["info"]["title"], "runner");
    for path in [
        "/healthz",
        "/mcp",
        "/v1/runs",
        "/v1/runs/{id}",
        "/v1/images",
    ] {
        assert!(doc["paths"][path].is_object(), "missing path {path}");
    }
    let tools = doc["x-mcp-tools"].as_array().expect("x-mcp-tools");
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names, vec!["help", "images", "run", "list_runs", "get_run"]);
    let run = tools.iter().find(|t| t["name"] == "run").unwrap();
    assert!(run["inputSchema"]["properties"]["image"].is_object());
    assert!(run["inputSchema"]["properties"]["cmd"].is_object());
}

#[tokio::test]
async fn images_endpoint_returns_allowlist_and_defaults() {
    let (app, _dir) = app().await;
    let (status, body) = get(&app, "/v1/images", true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["allowed"][0], "alpine:3.20");
    assert_eq!(body["defaults"]["timeout_seconds"], 60);
}
