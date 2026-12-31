//! Input validation for a run job. Every rule is a pure function so it can be unit-tested.

use crate::config::Limits;
use anyhow::{bail, Result};
use base64::Engine;
use serde_json::Value;
use std::collections::BTreeMap;

pub const MAX_CMD_ITEMS: usize = 100;
pub const MAX_CMD_ARG_LEN: usize = 4096;
pub const MAX_ENV_KEY_LEN: usize = 64;
pub const MAX_ENV_VALUE_LEN: usize = 4096;
pub const MAX_FILE_PATH_LEN: usize = 200;
pub const MAX_STDIN_BYTES: usize = 1024 * 1024;
pub const MAX_OWNER_LEN: usize = 100;

/// A validated run job (the only shape the container spec is built from).
#[derive(Debug, Clone)]
pub struct Job {
    pub image: String,
    pub cmd: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub files: BTreeMap<String, Vec<u8>>,
    pub stdin: Option<String>,
    pub timeout_seconds: u64,
    pub owner: Option<String>,
}

/// Exact string match against the allowlist; structured error lists the allowed images.
pub fn validate_image(image: &str, allowed: &[String]) -> Result<String> {
    if allowed.iter().any(|a| a == image) {
        Ok(image.to_string())
    } else {
        bail!(
            "image_not_allowed: {image:?} is not in RUNNER_IMAGES; allowed: {}",
            allowed.join(", ")
        )
    }
}

/// `cmd` is an argv array: 1..=100 items, each 1..=4096 chars, no control characters.
pub fn validate_cmd(cmd: &[String]) -> Result<Vec<String>> {
    if cmd.is_empty() || cmd.len() > MAX_CMD_ITEMS {
        bail!("cmd must have 1-{MAX_CMD_ITEMS} items");
    }
    for (i, arg) in cmd.iter().enumerate() {
        if arg.is_empty() || arg.len() > MAX_CMD_ARG_LEN {
            bail!("cmd[{i}] must be 1-{MAX_CMD_ARG_LEN} characters");
        }
        if arg.chars().any(char::is_control) {
            bail!("cmd[{i}] must not contain control characters");
        }
    }
    Ok(cmd.to_vec())
}

/// Env keys `^[A-Z_][A-Z0-9_]{0,63}$`; values ≤ 4096 chars, no NUL.
pub fn validate_env(
    env: &BTreeMap<String, String>,
    max_env: usize,
) -> Result<BTreeMap<String, String>> {
    if env.len() > max_env {
        bail!("env must have at most {max_env} entries");
    }
    for (key, value) in env {
        if !valid_env_key(key) {
            bail!("env key {key:?} must match ^[A-Z_][A-Z0-9_]{{0,63}}$");
        }
        if value.len() > MAX_ENV_VALUE_LEN {
            bail!("env value for {key} must be at most {MAX_ENV_VALUE_LEN} characters");
        }
        if value.contains('\0') {
            bail!("env value for {key} must not contain NUL");
        }
    }
    Ok(env.clone())
}

pub fn valid_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_uppercase() || first == '_') {
        return false;
    }
    key.len() <= MAX_ENV_KEY_LEN
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// A relative path under `/work`: no leading `/`, no `.`/`..`/empty segments, chars
/// `[A-Za-z0-9._/-]`, ≤ 200 chars.
pub fn validate_file_path(path: &str) -> Result<()> {
    if path.is_empty() || path.len() > MAX_FILE_PATH_LEN {
        bail!("file path must be 1-{MAX_FILE_PATH_LEN} characters");
    }
    if path.starts_with('/') {
        bail!("file path {path:?} must be relative (no leading /)");
    }
    if !path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
    {
        bail!("file path {path:?} may contain only [A-Za-z0-9._/-]");
    }
    for segment in path.split('/') {
        if segment.is_empty() {
            bail!("file path {path:?} has an empty segment");
        }
        if segment == "." || segment == ".." {
            bail!("file path {path:?} must not contain . or .. segments");
        }
    }
    Ok(())
}

/// Decode and validate the `files` map: ≤ max_files, total decoded ≤ max_files_bytes,
/// strict base64, valid relative paths.
pub fn validate_files(
    files: &BTreeMap<String, String>,
    max_files: usize,
    max_files_bytes: usize,
) -> Result<BTreeMap<String, Vec<u8>>> {
    if files.len() > max_files {
        bail!("files must have at most {max_files} entries");
    }
    let mut out = BTreeMap::new();
    let mut total = 0usize;
    for (path, content) in files {
        validate_file_path(path)?;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(content.trim())
            .map_err(|e| anyhow::anyhow!("file {path:?} is not valid base64: {e}"))?;
        total += decoded.len();
        if total > max_files_bytes {
            bail!("files total decoded size must be at most {max_files_bytes} bytes");
        }
        out.insert(path.clone(), decoded);
    }
    Ok(out)
}

/// `stdin` is optional UTF-8 ≤ 1 MiB.
pub fn validate_stdin(stdin: Option<&str>) -> Result<Option<String>> {
    match stdin {
        None => Ok(None),
        Some(s) if s.len() > MAX_STDIN_BYTES => {
            bail!("stdin must be at most {MAX_STDIN_BYTES} bytes")
        }
        Some(s) => Ok(Some(s.to_string())),
    }
}

/// `timeout_seconds` defaults to the configured default and is capped at the max.
pub fn resolve_timeout(requested: Option<u64>, limits: &Limits) -> u64 {
    let t = requested.unwrap_or(limits.default_timeout_seconds);
    t.clamp(1, limits.max_timeout_seconds.max(1))
}

/// `owner` is optional, ≤ 100 chars, no control characters.
pub fn validate_owner(owner: Option<&str>) -> Result<Option<String>> {
    match owner {
        None => Ok(None),
        Some(o) if o.trim().is_empty() || o.len() > MAX_OWNER_LEN => {
            bail!("owner must be 1-{MAX_OWNER_LEN} characters")
        }
        Some(o) if o.chars().any(char::is_control) => {
            bail!("owner must not contain control characters")
        }
        Some(o) => Ok(Some(o.to_string())),
    }
}

/// Validate a whole job from the raw JSON arguments (MCP tool or REST body).
pub fn validate_job(args: &serde_json::Map<String, Value>, limits: &Limits) -> Result<Job> {
    let image = args
        .get("image")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("missing required argument: image"))?;
    let image = validate_image(image, &limits.images)?;

    let cmd_value = args
        .get("cmd")
        .ok_or_else(|| anyhow::anyhow!("missing required argument: cmd"))?;
    let cmd: Vec<String> = match cmd_value {
        Value::Array(items) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| anyhow::anyhow!("cmd must be an array of strings"))
            })
            .collect::<Result<_>>()?,
        _ => bail!("cmd must be an array of strings"),
    };
    let cmd = validate_cmd(&cmd)?;

    let env = match args.get("env") {
        None | Some(Value::Null) => BTreeMap::new(),
        Some(Value::Object(map)) => map
            .iter()
            .map(|(k, v)| {
                v.as_str()
                    .map(|s| (k.clone(), s.to_string()))
                    .ok_or_else(|| anyhow::anyhow!("env values must be strings"))
            })
            .collect::<Result<BTreeMap<_, _>>>()?,
        Some(_) => bail!("env must be an object of string values"),
    };
    let env = validate_env(&env, limits.max_env)?;

    let files = match args.get("files") {
        None | Some(Value::Null) => BTreeMap::new(),
        Some(Value::Object(map)) => map
            .iter()
            .map(|(k, v)| {
                v.as_str()
                    .map(|s| (k.clone(), s.to_string()))
                    .ok_or_else(|| anyhow::anyhow!("files values must be base64 strings"))
            })
            .collect::<Result<BTreeMap<_, _>>>()?,
        Some(_) => bail!("files must be an object of base64 strings"),
    };
    let files = validate_files(&files, limits.max_files, limits.max_files_bytes)?;

    let stdin = match args.get("stdin") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => bail!("stdin must be a string"),
    };
    let stdin = validate_stdin(stdin)?;

    let timeout_seconds = match args.get("timeout_seconds") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .ok_or_else(|| anyhow::anyhow!("timeout_seconds must be a non-negative integer"))?,
        ),
    };
    let timeout_seconds = resolve_timeout(timeout_seconds, limits);

    let owner = match args.get("owner") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => bail!("owner must be a string"),
    };
    let owner = validate_owner(owner)?;

    Ok(Job {
        image,
        cmd,
        env,
        files,
        stdin,
        timeout_seconds,
        owner,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn limits() -> Limits {
        Limits {
            images: vec!["debian:bookworm-slim".into(), "alpine:3.20".into()],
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

    fn args(v: Value) -> serde_json::Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn image_allowlist_is_exact() {
        let allowed = limits().images;
        assert!(validate_image("debian:bookworm-slim", &allowed).is_ok());
        let err = validate_image("debian:bookworm-slim:latest", &allowed).unwrap_err();
        assert!(err.to_string().contains("image_not_allowed"));
        assert!(err.to_string().contains("alpine:3.20"));
        assert!(validate_image("ubuntu:24.04", &allowed).is_err());
    }

    #[test]
    fn cmd_rules() {
        assert!(validate_cmd(&["echo".into(), "hi".into()]).is_ok());
        assert!(validate_cmd(&[]).is_err());
        assert!(validate_cmd(&vec!["x".to_string(); 101]).is_err());
        assert!(validate_cmd(&["".into()]).is_err());
        assert!(validate_cmd(&["a".repeat(4097)]).is_err());
        assert!(validate_cmd(&["echo\nhi".into()]).is_err());
        assert!(validate_cmd(&["echo\0".into()]).is_err());
        assert!(validate_cmd(&["echo\thi".into()]).is_err());
    }

    #[test]
    fn env_rules() {
        let mut ok = BTreeMap::new();
        ok.insert("FOO".to_string(), "bar".to_string());
        ok.insert("_X1".to_string(), "".to_string());
        assert!(validate_env(&ok, 50).is_ok());

        let mut bad_key = BTreeMap::new();
        bad_key.insert("lower".to_string(), "v".to_string());
        assert!(validate_env(&bad_key, 50).is_err());

        let mut bad_key2 = BTreeMap::new();
        bad_key2.insert("1ABC".to_string(), "v".to_string());
        assert!(validate_env(&bad_key2, 50).is_err());

        let mut bad_val = BTreeMap::new();
        bad_val.insert("A".to_string(), "x\0y".to_string());
        assert!(validate_env(&bad_val, 50).is_err());

        let mut too_many = BTreeMap::new();
        for i in 0..51 {
            too_many.insert(format!("K{i}"), "v".to_string());
        }
        assert!(validate_env(&too_many, 50).is_err());
    }

    #[test]
    fn file_path_rules() {
        assert!(validate_file_path("a.txt").is_ok());
        assert!(validate_file_path("dir/sub/a.txt").is_ok());
        assert!(validate_file_path("/etc/passwd").is_err());
        assert!(validate_file_path("../escape").is_err());
        assert!(validate_file_path("a/../b").is_err());
        assert!(validate_file_path("./a").is_err());
        assert!(validate_file_path("a//b").is_err());
        assert!(validate_file_path("a b").is_err());
        assert!(validate_file_path(&"a".repeat(201)).is_err());
        assert!(validate_file_path("").is_err());
    }

    #[test]
    fn files_rules() {
        let b64 = base64::engine::general_purpose::STANDARD.encode("hello");
        let mut files = BTreeMap::new();
        files.insert("a.txt".to_string(), b64.clone());
        let decoded = validate_files(&files, 20, 2_097_152).unwrap();
        assert_eq!(decoded["a.txt"], b"hello");

        let mut bad = BTreeMap::new();
        bad.insert("a.txt".to_string(), "not base64!!".to_string());
        assert!(validate_files(&bad, 20, 2_097_152).is_err());

        let mut too_many = BTreeMap::new();
        for i in 0..21 {
            too_many.insert(format!("f{i}.txt"), b64.clone());
        }
        assert!(validate_files(&too_many, 20, 2_097_152).is_err());

        let mut oversize = BTreeMap::new();
        oversize.insert(
            "big.bin".to_string(),
            base64::engine::general_purpose::STANDARD.encode(vec![0u8; 10]),
        );
        assert!(validate_files(&oversize, 20, 5).is_err());
    }

    #[test]
    fn stdin_and_timeout_and_owner() {
        assert!(validate_stdin(None).unwrap().is_none());
        assert!(validate_stdin(Some("hi")).unwrap().is_some());
        assert!(validate_stdin(Some(&"x".repeat(MAX_STDIN_BYTES + 1))).is_err());

        let l = limits();
        assert_eq!(resolve_timeout(None, &l), 60);
        assert_eq!(resolve_timeout(Some(10), &l), 10);
        assert_eq!(resolve_timeout(Some(9999), &l), 300);
        assert_eq!(resolve_timeout(Some(0), &l), 1);

        assert!(validate_owner(None).unwrap().is_none());
        assert!(validate_owner(Some("alice")).unwrap().is_some());
        assert!(validate_owner(Some("")).is_err());
        assert!(validate_owner(Some(&"x".repeat(101))).is_err());
    }

    #[test]
    fn validate_job_round_trip() {
        let job = validate_job(
            &args(json!({
                "image": "alpine:3.20",
                "cmd": ["sh", "-c", "echo hi"],
                "env": {"FOO": "bar"},
                "stdin": "input",
                "timeout_seconds": 5,
                "owner": "alice"
            })),
            &limits(),
        )
        .unwrap();
        assert_eq!(job.image, "alpine:3.20");
        assert_eq!(job.cmd, vec!["sh", "-c", "echo hi"]);
        assert_eq!(job.env["FOO"], "bar");
        assert_eq!(job.stdin.as_deref(), Some("input"));
        assert_eq!(job.timeout_seconds, 5);
        assert_eq!(job.owner.as_deref(), Some("alice"));

        let missing = validate_job(&args(json!({"image": "alpine:3.20"})), &limits());
        assert!(missing.unwrap_err().to_string().contains("cmd"));
    }
}
