//! Docker Engine API client for the runner, talking to the write-capable socket-proxy
//! sidecar (`CONTAINERS=1`, `POST=1`).
//!
//! The runner never forwards caller-supplied Docker JSON: the create body comes from
//! [`crate::spec::build_container_spec`] and the archive from [`crate::tar::build_work_tar`].
//! JSON calls go through `agent_infra_kit::simple_http` (blocking) inside
//! `tokio::task::spawn_blocking`; the two binary calls (tar upload, log stream) use a
//! tiny local HTTP/1.1 helper because the kit client is JSON-only.

use crate::config::Limits;
use crate::spec::build_container_spec;
use crate::tar::build_work_tar;
use crate::validate::Job;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// Injectable timing for the job loop (tests use tiny values).
#[derive(Debug, Clone)]
pub struct RunOptions {
    pub poll_interval: Duration,
    pub timeout: Duration,
}

impl RunOptions {
    pub fn new(timeout_seconds: u64, poll_interval: Duration) -> Self {
        Self {
            poll_interval,
            timeout: Duration::from_secs(timeout_seconds),
        }
    }
}

/// Result of one job (the JSON returned to the caller).
#[derive(Debug, Clone)]
pub struct RunResult {
    pub run_id: String,
    pub image: String,
    pub exit_code: Option<i64>,
    pub timed_out: bool,
    pub truncated: bool,
    pub duration_ms: i64,
    pub stdout: String,
    pub stderr: String,
}

impl RunResult {
    pub fn to_json(&self) -> Value {
        json!({
            "run_id": self.run_id,
            "image": self.image,
            "exit_code": self.exit_code,
            "timed_out": self.timed_out,
            "truncated": self.truncated,
            "duration_ms": self.duration_ms,
            "stdout": self.stdout,
            "stderr": self.stderr
        })
    }
}

/// Run one job against the Docker proxy. Always deletes the container in a cleanup path.
pub async fn run_job(
    proxy_url: &str,
    job: &Job,
    limits: &Limits,
    opts: &RunOptions,
) -> Result<RunResult> {
    let proxy = proxy_url.trim_end_matches('/').to_string();
    let spec = build_container_spec(job, limits);
    let tar = build_work_tar(job)?;
    let run_id = uuid::Uuid::new_v4().to_string();
    let started = Instant::now();
    let image = job.image.clone();
    let max_output_bytes = limits.max_output_bytes;
    let opts = opts.clone();
    let run_id_for_task = run_id.clone();

    let outcome = tokio::task::spawn_blocking(move || {
        run_job_blocking(
            &proxy,
            &spec,
            tar.as_deref(),
            &run_id_for_task,
            &opts,
            max_output_bytes,
        )
    })
    .await
    .map_err(|e| anyhow!("job task failed: {e}"))?;

    let (exit_code, timed_out, stdout, stderr, truncated) = outcome?;
    Ok(RunResult {
        run_id,
        image,
        exit_code,
        timed_out,
        truncated,
        duration_ms: started.elapsed().as_millis() as i64,
        stdout,
        stderr,
    })
}

type JobOutcome = (Option<i64>, bool, String, String, bool);

fn run_job_blocking(
    proxy: &str,
    spec: &Value,
    tar: Option<&[u8]>,
    run_id: &str,
    opts: &RunOptions,
    max_output_bytes: usize,
) -> Result<JobOutcome> {
    let short: String = run_id.chars().take(12).collect();
    let name = format!("agent-infra-runner-{short}");

    // 1. create
    let create_url = format!("{proxy}/containers/create?name={name}");
    let created = simple_http_json("POST", &create_url, Some(spec))?;
    let container_id = created
        .get("Id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("docker create returned no Id"))?
        .to_string();

    // Everything after create must delete the container, even on error.
    let result = (|| -> Result<JobOutcome> {
        // 2. upload the /work archive if there is one
        if let Some(tar) = tar {
            let archive_url = format!("{proxy}/containers/{container_id}/archive?path=/");
            let resp = raw_http("PUT", &archive_url, Some("application/x-tar"), tar)
                .map_err(|e| anyhow!("docker archive upload failed: {e}"))?;
            if !(200..300).contains(&resp.status) {
                bail!("docker archive upload returned HTTP {}", resp.status);
            }
        }

        // 3. start
        let start_url = format!("{proxy}/containers/{container_id}/start");
        let started = agent_infra_kit::simple_http::request("POST", &start_url, None, None)
            .map_err(|e| anyhow!("docker start failed: {e}"))?;
        if !(200..300).contains(&started.status) {
            bail!("docker start returned HTTP {}", started.status);
        }

        // 4. poll inspect until not running or deadline
        let deadline = Instant::now() + opts.timeout;
        let mut timed_out = false;
        let mut exit_code: Option<i64> = None;
        loop {
            let inspect_url = format!("{proxy}/containers/{container_id}/json");
            let inspect = simple_http_json("GET", &inspect_url, None)?;
            let running = inspect
                .get("State")
                .and_then(|s| s.get("Running"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !running {
                exit_code = inspect
                    .get("State")
                    .and_then(|s| s.get("ExitCode"))
                    .and_then(Value::as_i64);
                break;
            }
            if Instant::now() >= deadline {
                timed_out = true;
                break;
            }
            std::thread::sleep(opts.poll_interval);
        }

        // 5. on deadline: kill
        if timed_out {
            let kill_url = format!("{proxy}/containers/{container_id}/kill?signal=KILL");
            let _ = agent_infra_kit::simple_http::request("POST", &kill_url, None, None);
        }

        // 6. logs (demux the 8-byte-frame multiplexed stream)
        let logs_url = format!("{proxy}/containers/{container_id}/logs?stdout=1&stderr=1");
        let logs = raw_http("GET", &logs_url, None, &[])
            .map_err(|e| anyhow!("docker logs failed: {e}"))?;
        let (stdout, stderr, truncated) = demux_logs(&logs.body, max_output_bytes);

        Ok((exit_code, timed_out, stdout, stderr, truncated))
    })();

    // 7. always delete
    let delete_url = format!("{proxy}/containers/{container_id}?force=1&v=0");
    let _ = agent_infra_kit::simple_http::request("DELETE", &delete_url, None, None);

    result
}

fn simple_http_json(method: &str, url: &str, body: Option<&Value>) -> Result<Value> {
    let resp = agent_infra_kit::simple_http::request(method, url, None, body)
        .map_err(|e| anyhow!("docker {method} {url} failed: {e}"))?;
    if !(200..300).contains(&resp.status) {
        bail!("docker {method} returned HTTP {}", resp.status);
    }
    Ok(resp.body)
}

struct RawResponse {
    status: u16,
    body: Vec<u8>,
}

/// Minimal blocking HTTP/1.1 exchange for the binary calls (tar upload, log stream).
fn raw_http(
    method: &str,
    url: &str,
    content_type: Option<&str>,
    body: &[u8],
) -> Result<RawResponse> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| anyhow!("only plain http:// URLs are supported: {url}"))?;
    let (authority, target) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rfind(':') {
        Some(idx) => (
            &authority[..idx],
            authority[idx + 1..]
                .parse::<u16>()
                .map_err(|_| anyhow!("invalid port in {url}"))?,
        ),
        None => (authority, 80u16),
    };
    let mut stream =
        TcpStream::connect((host, port)).map_err(|e| anyhow!("connect {host}:{port}: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

    let mut head = String::new();
    head.push_str(&format!("{method} {target} HTTP/1.1\r\n"));
    head.push_str(&format!("Host: {host}:{port}\r\n"));
    head.push_str("Connection: close\r\n");
    if let Some(ct) = content_type {
        head.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    if !body.is_empty() || method == "PUT" || method == "POST" {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if !body.is_empty() {
        stream.write_all(body)?;
    }

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| anyhow!("malformed HTTP response (no header/body separator)"))?;
    let head_text = String::from_utf8_lossy(&raw[..split]).to_string();
    let status = head_text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| anyhow!("malformed HTTP status line"))?;
    let mut body_bytes = raw[split + 4..].to_vec();
    // Docker's /logs response is chunked (through the socket proxy too): decode the
    // chunk framing or the multiplexed log stream is shifted and gains a trailing
    // "0\r\n\r\n" terminator.
    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    for line in head_text.lines().skip(1) {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
            chunked = true;
        } else if let Some(value) = lower.strip_prefix("content-length:") {
            content_length = value.trim().parse::<usize>().ok();
        }
    }
    if chunked {
        body_bytes = decode_chunked(&body_bytes)
            .ok_or_else(|| anyhow!("malformed chunked HTTP body from the docker proxy"))?;
    } else if let Some(len) = content_length {
        body_bytes.truncate(len.min(body_bytes.len()));
    }
    Ok(RawResponse {
        status,
        body: body_bytes,
    })
}

/// Decode an HTTP/1.1 chunked transfer-encoded body.
pub fn decode_chunked(raw: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut i = 0usize;
    loop {
        let line_end = raw[i..].windows(2).position(|w| w == b"\r\n")? + i;
        let size_line = std::str::from_utf8(&raw[i..line_end]).ok()?;
        let hex_part = size_line.split(';').next()?.trim();
        let size = usize::from_str_radix(hex_part, 16).ok()?;
        i = line_end + 2;
        if size == 0 {
            break;
        }
        if i + size > raw.len() {
            return None;
        }
        out.extend_from_slice(&raw[i..i + size]);
        i += size;
        if raw[i..].starts_with(b"\r\n") {
            i += 2;
        }
    }
    Some(out)
}

/// Demux the Docker multiplexed log stream (8-byte header: stream type, 3 zero bytes,
/// 4-byte big-endian length) into (stdout, stderr, truncated). Caps total text at
/// `max_bytes`, keeping the start.
pub fn demux_logs(bytes: &[u8], max_bytes: usize) -> (String, String, bool) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut i = 0usize;
    while i + 8 <= bytes.len() {
        let stream = bytes[i];
        let len =
            u32::from_be_bytes([bytes[i + 4], bytes[i + 5], bytes[i + 6], bytes[i + 7]]) as usize;
        let start = i + 8;
        let end = start.saturating_add(len).min(bytes.len());
        let payload = &bytes[start..end];
        match stream {
            2 => stderr.extend_from_slice(payload),
            _ => stdout.extend_from_slice(payload),
        }
        i = end;
        if len == 0 {
            break;
        }
    }
    let mut truncated = false;
    let mut remaining = max_bytes;
    let take = |buf: &[u8], remaining: &mut usize, truncated: &mut bool| -> String {
        let take_len = buf.len().min(*remaining);
        if take_len < buf.len() {
            *truncated = true;
        }
        *remaining -= take_len;
        String::from_utf8_lossy(&buf[..take_len]).to_string()
    };
    let out = take(&stdout, &mut remaining, &mut truncated);
    let err = take(&stderr, &mut remaining, &mut truncated);
    (out, err, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(stream: u8, payload: &[u8]) -> Vec<u8> {
        let mut v = vec![stream, 0, 0, 0];
        v.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        v.extend_from_slice(payload);
        v
    }

    #[test]
    fn demux_splits_stdout_and_stderr() {
        let mut bytes = frame(1, b"hello ");
        bytes.extend(frame(2, b"oops"));
        bytes.extend(frame(1, b"world"));
        let (out, err, truncated) = demux_logs(&bytes, 1024);
        assert_eq!(out, "hello world");
        assert_eq!(err, "oops");
        assert!(!truncated);
    }

    #[test]
    fn demux_truncates_keeping_the_start() {
        let mut bytes = frame(1, b"0123456789");
        bytes.extend(frame(2, b"abcdefghij"));
        let (out, err, truncated) = demux_logs(&bytes, 5);
        assert!(truncated);
        assert_eq!(out, "01234");
        assert_eq!(err, "");
    }

    fn chunk(payload: &[u8]) -> Vec<u8> {
        let mut v = format!("{:x}\r\n", payload.len()).into_bytes();
        v.extend_from_slice(payload);
        v.extend_from_slice(b"\r\n");
        v
    }

    #[test]
    fn decode_chunked_removes_framing_and_terminator() {
        let mut body = chunk(b"hello ");
        body.extend(chunk(b"world"));
        body.extend_from_slice(b"0\r\n\r\n");
        assert_eq!(decode_chunked(&body).unwrap(), b"hello world");

        // Chunk extensions are tolerated; a truncated body is rejected.
        let with_ext = b"5;name=v\r\nhello\r\n0\r\n\r\n";
        assert_eq!(decode_chunked(with_ext).unwrap(), b"hello");
        assert!(decode_chunked(b"not-a-chunk\r\n").is_none());
        assert!(decode_chunked(b"a\r\nshort").is_none());
    }

    #[test]
    fn chunked_log_stream_survives_decode_then_demux() {
        // Docker's /logs response arrives chunked: chunk framing around multiplexed frames.
        let mut frames = frame(1, b"hi-from-runner\n");
        frames.extend(frame(2, b"err-line\n"));
        let mut body = Vec::new();
        for part in frames.chunks(7) {
            body.extend(chunk(part));
        }
        body.extend_from_slice(b"0\r\n\r\n");
        let raw = decode_chunked(&body).unwrap();
        let (out, err, truncated) = demux_logs(&raw, 1024);
        assert_eq!(out, "hi-from-runner\n");
        assert_eq!(err, "err-line\n");
        assert!(!truncated);
    }
}
