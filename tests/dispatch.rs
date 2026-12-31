//! MCP dispatch-layer integration tests (real SQLite, mock Docker API).

mod mock_docker;

use agent_infra_kit::sqlite::Db;
use mock_docker::{frame, start_mock, MockState};
use rmcp::model::CallToolResult;
use rmcp::ServerHandler;
use runner::config::Limits;
use runner::server::{RunnerServer, HELP};
use runner::store::Store;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

fn limits() -> Limits {
    Limits {
        images: vec!["alpine:3.20".into(), "debian:bookworm-slim".into()],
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

fn as_args(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

fn structured(result: CallToolResult) -> Value {
    result
        .structured_content
        .unwrap_or_else(|| json!({"error": "no structured content"}))
}

async fn server_with_mock(
    state: MockState,
) -> (RunnerServer, mock_docker::Shared, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Db::open(dir.path().join("runner.db")).expect("open db");
    let store = Arc::new(Store::new(db).expect("store"));
    let (base, shared) = start_mock(state).await;
    let server = RunnerServer::new(store, Arc::new(limits()), base, Duration::from_millis(5));
    (server, shared, dir)
}

#[test]
fn tool_defs_cover_the_public_surface() {
    let names: BTreeSet<String> = RunnerServer::tool_defs()
        .iter()
        .map(|t| t.name.to_string())
        .collect();
    let expected: BTreeSet<String> = ["help", "images", "run", "list_runs", "get_run"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(names, expected);
}

#[test]
fn usage_contract_triggers_are_present() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path().join("runner.db")).unwrap();
    let store = Arc::new(Store::new(db).unwrap());
    let server = RunnerServer::new(
        store,
        Arc::new(limits()),
        "http://127.0.0.1:1".into(),
        Duration::from_millis(5),
    );
    let instructions = server
        .get_info()
        .instructions
        .expect("server instructions set");
    for phrase in [
        "clean base image",
        "untrusted snippet",
        "no network",
        "always deleted",
        "/work/.runner-stdin",
    ] {
        assert!(
            instructions.contains(phrase),
            "instructions missing {phrase:?}: {instructions}"
        );
    }

    let defs = RunnerServer::tool_defs();
    let desc = |name: &str| {
        defs.iter()
            .find(|t| t.name == name)
            .and_then(|t| t.description.as_deref())
            .unwrap_or("")
            .to_string()
    };
    assert!(desc("run").contains("clean base image"));
    assert!(desc("run").contains("untrusted snippet"));
    assert!(desc("run").contains("/work/.runner-stdin"));
    assert!(desc("images").contains("BEFORE run"));
    assert!(desc("list_runs").contains("ledger"));
    assert!(desc("get_run").contains("run_id"));

    assert!(HELP.contains("## When to use"));
    assert!(HELP.contains("## Tool flow"));
    assert!(HELP.contains("## Rules"));
    assert!(HELP.contains("clean base image"));
    assert!(HELP.contains("no network"));
}

#[tokio::test]
async fn dispatch_help_and_images() {
    let (server, _state, _dir) = server_with_mock(MockState::default()).await;

    let help = structured(server.dispatch("help", &as_args(json!({}))).await);
    assert!(help["help"].as_str().unwrap_or("").contains("runner"));

    let images = structured(server.dispatch("images", &as_args(json!({}))).await);
    assert_eq!(images["allowed"][0], "alpine:3.20");
    assert_eq!(images["defaults"]["timeout_seconds"], 60);
    assert_eq!(images["defaults"]["max_timeout_seconds"], 300);
    assert_eq!(images["defaults"]["max_output_bytes"], 262_144);
    assert_eq!(images["defaults"]["max_files"], 20);
    assert_eq!(images["defaults"]["max_file_bytes"], 2_097_152);
    assert_eq!(images["defaults"]["memory_mb"], 512);
    assert_eq!(images["defaults"]["cpus"], 1.0);
    assert_eq!(images["defaults"]["pids"], 128);
}

#[tokio::test]
async fn dispatch_run_records_ledger_and_get_run() {
    let mut logs = frame(1, b"hi\n");
    logs.extend(frame(2, b"warn\n"));
    let (server, _state, _dir) = server_with_mock(MockState {
        logs,
        exit_code: 0,
        ..Default::default()
    })
    .await;

    let result = structured(
        server
            .dispatch(
                "run",
                &as_args(json!({
                    "image": "alpine:3.20",
                    "cmd": ["sh", "-c", "echo hi"],
                    "owner": "alice"
                })),
            )
            .await,
    );
    assert_eq!(result["exit_code"], 0);
    assert_eq!(result["stdout"], "hi\n");
    assert_eq!(result["stderr"], "warn\n");
    assert_eq!(result["timed_out"], false);
    let run_id = result["run_id"].as_str().unwrap().to_string();

    let row = structured(
        server
            .dispatch("get_run", &as_args(json!({"run_id": run_id})))
            .await,
    );
    assert_eq!(row["status"], "ok");
    assert_eq!(row["owner"], "alice");
    assert_eq!(row["image"], "alpine:3.20");
    assert_eq!(row["cmd"], json!(["sh", "-c", "echo hi"]));
    assert!(row.get("stdout").is_none());
    assert!(row.get("stderr").is_none());

    let listed = structured(server.dispatch("list_runs", &as_args(json!({}))).await);
    assert_eq!(listed["count"], 1);
    let filtered = structured(
        server
            .dispatch("list_runs", &as_args(json!({"owner": "bob"})))
            .await,
    );
    assert_eq!(filtered["count"], 0);
}

#[tokio::test]
async fn dispatch_run_rejects_disallowed_image() {
    let (server, _state, _dir) = server_with_mock(MockState::default()).await;
    let result = server
        .dispatch(
            "run",
            &as_args(json!({"image": "ubuntu:24.04", "cmd": ["echo", "hi"]})),
        )
        .await;
    assert_eq!(result.is_error, Some(true));
    let body = structured(result);
    let err = body["error"].as_str().unwrap_or("");
    assert!(err.contains("image_not_allowed"), "{err}");
    assert!(err.contains("alpine:3.20"), "{err}");
}

#[tokio::test]
async fn dispatch_unknown_tool_and_bad_args_are_structured_errors() {
    let (server, _state, _dir) = server_with_mock(MockState::default()).await;
    let unknown = server.dispatch("nope", &as_args(json!({}))).await;
    assert_eq!(unknown.is_error, Some(true));
    assert!(structured(unknown)["error"]
        .as_str()
        .unwrap_or("")
        .contains("unknown tool"));

    let bad = structured(
        server
            .dispatch("run", &as_args(json!({"image": "alpine:3.20"})))
            .await,
    );
    assert!(bad["error"].as_str().unwrap_or("").contains("cmd"));

    let missing = structured(
        server
            .dispatch("get_run", &as_args(json!({"run_id": "nope"})))
            .await,
    );
    assert!(missing["error"]
        .as_str()
        .unwrap_or("")
        .contains("not found"));
}
