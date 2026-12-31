//! A tiny mock Docker Engine API on a random localhost port. Records every call and
//! simulates create / archive / start / inspect / logs / delete.

#![allow(dead_code)] // shared by several test binaries, each using a different subset

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post, put};
use axum::Router;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub struct Call {
    pub method: String,
    pub path: String,
    pub query: String,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct MockState {
    pub calls: Vec<Call>,
    pub create_body: Option<Value>,
    pub archive: Option<Vec<u8>>,
    pub inspect_polls: usize,
    /// Flip to exited on this poll (1-based). 0 = never exits (timeout path).
    pub exit_on_poll: usize,
    pub exit_code: i64,
    pub start_status: u16,
    pub logs: Vec<u8>,
}

impl Default for MockState {
    fn default() -> Self {
        Self {
            calls: Vec::new(),
            create_body: None,
            archive: None,
            inspect_polls: 0,
            exit_on_poll: 2,
            exit_code: 0,
            start_status: 204,
            logs: Vec::new(),
        }
    }
}

pub type Shared = Arc<Mutex<MockState>>;

pub fn frame(stream: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = vec![stream, 0, 0, 0];
    v.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    v.extend_from_slice(payload);
    v
}

fn record(state: &Shared, method: &str, path: &str, query: &str, body: &[u8]) {
    state.lock().unwrap().calls.push(Call {
        method: method.to_string(),
        path: path.to_string(),
        query: query.to_string(),
        body: body.to_vec(),
    });
}

async fn create(
    State(state): State<Shared>,
    Query(q): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    record(
        &state,
        "POST",
        "/containers/create",
        &format!("{q:?}"),
        &body,
    );
    let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    state.lock().unwrap().create_body = Some(parsed);
    (
        StatusCode::CREATED,
        axum::Json(json!({"Id": "mock-container-id"})),
    )
        .into_response()
}

async fn archive(
    State(state): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    record(
        &state,
        "PUT",
        &format!("/containers/{id}/archive"),
        &format!("{q:?}"),
        &body,
    );
    state.lock().unwrap().archive = Some(body.to_vec());
    StatusCode::OK.into_response()
}

async fn start(State(state): State<Shared>, Path(id): Path<String>) -> Response {
    record(&state, "POST", &format!("/containers/{id}/start"), "", &[]);
    let status = state.lock().unwrap().start_status;
    StatusCode::from_u16(status)
        .unwrap_or(StatusCode::NO_CONTENT)
        .into_response()
}

async fn inspect(State(state): State<Shared>, Path(id): Path<String>) -> Response {
    record(&state, "GET", &format!("/containers/{id}/json"), "", &[]);
    let mut s = state.lock().unwrap();
    s.inspect_polls += 1;
    let poll = s.inspect_polls;
    let running = s.exit_on_poll == 0 || poll < s.exit_on_poll;
    let exit_code = if running { 0 } else { s.exit_code };
    axum::Json(json!({"State": {"Running": running, "ExitCode": exit_code}})).into_response()
}

async fn kill(
    State(state): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    record(
        &state,
        "POST",
        &format!("/containers/{id}/kill"),
        &format!("{q:?}"),
        &[],
    );
    StatusCode::NO_CONTENT.into_response()
}

async fn logs(State(state): State<Shared>, Path(id): Path<String>) -> Response {
    record(&state, "GET", &format!("/containers/{id}/logs"), "", &[]);
    let bytes = state.lock().unwrap().logs.clone();
    let mut resp = Response::new(axum::body::Body::from(bytes));
    resp.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/vnd.docker.raw-stream"),
    );
    resp
}

async fn delete(
    State(state): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    record(
        &state,
        "DELETE",
        &format!("/containers/{id}"),
        &format!("{q:?}"),
        &[],
    );
    StatusCode::NO_CONTENT.into_response()
}

async fn fallback(State(state): State<Shared>, req: axum::extract::Request) -> Response {
    let method = req.method().to_string();
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    record(&state, &method, &path, &query, &[]);
    StatusCode::NOT_FOUND.into_response()
}

/// Start the mock on a random localhost port; returns (base_url, shared state).
pub async fn start_mock(state: MockState) -> (String, Shared) {
    let shared: Shared = Arc::new(Mutex::new(state));
    let app = Router::new()
        .route("/containers/create", post(create))
        .route("/containers/{id}/archive", put(archive))
        .route("/containers/{id}/start", post(start))
        .route("/containers/{id}/json", get(inspect))
        .route("/containers/{id}/kill", post(kill))
        .route("/containers/{id}/logs", get(logs))
        .route("/containers/{id}", any(delete))
        .fallback(fallback)
        .with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), shared)
}

#[allow(dead_code)]
fn _headers(_: HeaderMap) {}
