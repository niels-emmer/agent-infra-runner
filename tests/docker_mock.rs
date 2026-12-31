//! Job-flow integration tests against the mock Docker API.

mod mock_docker;

use agent_infra_kit::sqlite::Db;
use mock_docker::{frame, start_mock, MockState};
use runner::config::Limits;
use runner::docker::{run_job, RunOptions};
use runner::store::Store;
use runner::validate::Job;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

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

fn job() -> Job {
    Job {
        image: "alpine:3.20".into(),
        cmd: vec!["sh".into(), "-c".into(), "echo hi".into()],
        env: BTreeMap::new(),
        files: BTreeMap::new(),
        stdin: None,
        timeout_seconds: 60,
        owner: Some("alice".into()),
    }
}

fn opts() -> RunOptions {
    RunOptions::new(5, Duration::from_millis(5))
}

fn methods(state: &mock_docker::Shared) -> Vec<String> {
    state
        .lock()
        .unwrap()
        .calls
        .iter()
        .map(|c| format!("{} {}", c.method, c.path))
        .collect()
}

#[tokio::test]
async fn success_path_demuxes_stdout_and_stderr() {
    let mut logs = frame(1, b"hello ");
    logs.extend(frame(2, b"oops"));
    logs.extend(frame(1, b"world"));
    let (base, state) = start_mock(MockState {
        logs,
        exit_code: 0,
        ..Default::default()
    })
    .await;

    let result = run_job(&base, &job(), &limits(), &opts()).await.unwrap();
    assert_eq!(result.exit_code, Some(0));
    assert!(!result.timed_out);
    assert!(!result.truncated);
    assert_eq!(result.stdout, "hello world");
    assert_eq!(result.stderr, "oops");
    assert_eq!(result.image, "alpine:3.20");

    let calls = methods(&state);
    assert!(calls.iter().any(|c| c == "POST /containers/create"));
    assert!(calls
        .iter()
        .any(|c| c == "POST /containers/mock-container-id/start"));
    assert!(calls
        .iter()
        .any(|c| c == "GET /containers/mock-container-id/json"));
    assert!(calls
        .iter()
        .any(|c| c == "GET /containers/mock-container-id/logs"));
    assert!(calls
        .iter()
        .any(|c| c == "DELETE /containers/mock-container-id"));

    // The create body is the fixed spec, not caller JSON.
    let body = state.lock().unwrap().create_body.clone().unwrap();
    assert_eq!(body["HostConfig"]["NetworkMode"], "none");
    assert!(body["HostConfig"].get("Binds").is_none());
}

#[tokio::test]
async fn logs_are_truncated_keeping_the_start() {
    let mut logs = frame(1, b"0123456789");
    logs.extend(frame(2, b"abcdefghij"));
    let (base, _state) = start_mock(MockState {
        logs,
        exit_code: 0,
        ..Default::default()
    })
    .await;
    let mut l = limits();
    l.max_output_bytes = 5;
    let result = run_job(&base, &job(), &l, &opts()).await.unwrap();
    assert!(result.truncated);
    assert_eq!(result.stdout, "01234");
    assert_eq!(result.stderr, "");
}

#[tokio::test]
async fn timeout_kills_and_still_deletes() {
    let (base, state) = start_mock(MockState {
        exit_on_poll: 0, // never exits
        ..Default::default()
    })
    .await;
    let result = run_job(&base, &job(), &limits(), &opts()).await.unwrap();
    assert!(result.timed_out);
    assert_eq!(result.exit_code, None);
    let calls = methods(&state);
    assert!(calls
        .iter()
        .any(|c| c == "POST /containers/mock-container-id/kill"));
    assert!(calls
        .iter()
        .any(|c| c == "DELETE /containers/mock-container-id"));
}

#[tokio::test]
async fn start_failure_still_deletes() {
    let (base, state) = start_mock(MockState {
        start_status: 500,
        ..Default::default()
    })
    .await;
    let err = run_job(&base, &job(), &limits(), &opts())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("start"));
    let calls = methods(&state);
    assert!(calls
        .iter()
        .any(|c| c == "DELETE /containers/mock-container-id"));
}

#[tokio::test]
async fn non_zero_exit_is_recorded_as_error() {
    let (base, _state) = start_mock(MockState {
        exit_code: 3,
        ..Default::default()
    })
    .await;
    let result = run_job(&base, &job(), &limits(), &opts()).await.unwrap();
    assert_eq!(result.exit_code, Some(3));
    assert!(!result.timed_out);

    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path().join("runner.db")).unwrap();
    let store = Store::new(db).unwrap();
    store
        .record(
            &result.run_id,
            Some("alice"),
            &result.image,
            &job().cmd,
            result.timed_out,
            result.exit_code,
            result.duration_ms,
            0,
        )
        .unwrap();
    let row = store.get(&result.run_id).unwrap().unwrap();
    assert_eq!(row["status"], "error");
    assert_eq!(row["exit_code"], 3);
}

#[tokio::test]
async fn files_and_stdin_are_uploaded_as_a_tar() {
    let (base, state) = start_mock(MockState::default()).await;
    let mut j = job();
    j.files.insert("a.txt".into(), b"hello".to_vec());
    j.stdin = Some("stdin-data".into());
    let _ = run_job(&base, &j, &limits(), &opts()).await.unwrap();
    let archive = state
        .lock()
        .unwrap()
        .archive
        .clone()
        .expect("archive uploaded");
    let mut ar = tar::Archive::new(archive.as_slice());
    let names: Vec<String> = ar
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().to_string_lossy().to_string())
        .collect();
    assert!(names.contains(&"work/a.txt".to_string()));
    assert!(names.contains(&"work/.runner-stdin".to_string()));
    let calls = methods(&state);
    assert!(calls
        .iter()
        .any(|c| c == "PUT /containers/mock-container-id/archive"));
}

#[tokio::test]
async fn no_files_means_no_archive_upload() {
    let (base, state) = start_mock(MockState::default()).await;
    let _ = run_job(&base, &job(), &limits(), &opts()).await.unwrap();
    assert!(state.lock().unwrap().archive.is_none());
    let calls = methods(&state);
    assert!(!calls.iter().any(|c| c.contains("/archive")));
}

#[allow(dead_code)]
fn _unused(_: Value, _: Arc<()>) {}
