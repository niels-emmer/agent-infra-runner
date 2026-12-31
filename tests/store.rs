//! Run-ledger integration tests against a real SQLite database (no mocks).

use agent_infra_kit::sqlite::Db;
use runner::store::{status_for, Store};

fn new_store() -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Db::open(dir.path().join("runner.db")).expect("open db");
    (Store::new(db).expect("store"), dir)
}

fn cmd() -> Vec<String> {
    vec!["sh".into(), "-c".into(), "echo hi".into()]
}

#[test]
fn status_mapping() {
    assert_eq!(status_for(true, None), "timeout");
    assert_eq!(status_for(true, Some(0)), "timeout");
    assert_eq!(status_for(false, Some(0)), "ok");
    assert_eq!(status_for(false, Some(1)), "error");
    assert_eq!(status_for(false, None), "error");
}

#[test]
fn record_get_and_list_filters() {
    let (store, _dir) = new_store();
    store
        .record(
            "run-1",
            Some("alice"),
            "alpine:3.20",
            &cmd(),
            false,
            Some(0),
            12,
            5,
        )
        .unwrap();
    store
        .record(
            "run-2",
            Some("bob"),
            "alpine:3.20",
            &cmd(),
            false,
            Some(2),
            20,
            7,
        )
        .unwrap();
    store
        .record(
            "run-3",
            Some("alice"),
            "debian:bookworm-slim",
            &cmd(),
            true,
            None,
            300,
            0,
        )
        .unwrap();

    let row = store.get("run-1").unwrap().unwrap();
    assert_eq!(row["status"], "ok");
    assert_eq!(row["owner"], "alice");
    assert_eq!(row["cmd"], serde_json::json!(["sh", "-c", "echo hi"]));
    assert!(row.get("stdout").is_none());
    assert!(row.get("stderr").is_none());

    let all = store.list(None, None, None, None).unwrap();
    assert_eq!(all["count"], 3);

    let alice = store.list(Some("alice"), None, None, None).unwrap();
    assert_eq!(alice["count"], 2);

    let errors = store.list(None, None, Some("error"), None).unwrap();
    assert_eq!(errors["count"], 1);
    assert_eq!(errors["runs"][0]["run_id"], "run-2");

    let timeouts = store.list(None, None, Some("timeout"), None).unwrap();
    assert_eq!(timeouts["count"], 1);

    let limited = store.list(None, None, None, Some(1)).unwrap();
    assert_eq!(limited["count"], 1);

    let future = store.list(None, Some(i64::MAX), None, None).unwrap();
    assert_eq!(future["count"], 0);

    assert!(store.list(None, None, Some("bogus"), None).is_err());
    assert!(store.get("missing").unwrap().is_none());
}
