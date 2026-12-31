//! Environment configuration for runner.

use anyhow::{bail, Result};

pub const DEFAULT_PORT: u16 = 8798;
pub const DEFAULT_PUBLIC_BASE_URL: &str = "http://192.0.2.10:8798";
pub const DEFAULT_DB_PATH: &str = "/data/runner.db";
pub const DEFAULT_DOCKER_PROXY_URL: &str = "http://dockerproxy:2375";

pub const DEFAULT_TIMEOUT_SECONDS: u64 = 60;
pub const DEFAULT_MAX_TIMEOUT_SECONDS: u64 = 300;
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 262_144;
pub const DEFAULT_MAX_FILES: usize = 20;
pub const DEFAULT_MAX_FILES_BYTES: usize = 2_097_152;
pub const DEFAULT_MAX_ENV: usize = 50;
pub const DEFAULT_MEMORY_MB: u64 = 512;
pub const MAX_MEMORY_MB: u64 = 2048;
pub const DEFAULT_CPUS: f64 = 1.0;
pub const MAX_CPUS: f64 = 4.0;
pub const DEFAULT_PIDS: i64 = 128;

/// Run limits and the image allowlist (all operator-controlled, read from the env).
#[derive(Debug, Clone)]
pub struct Limits {
    pub images: Vec<String>,
    pub default_timeout_seconds: u64,
    pub max_timeout_seconds: u64,
    pub max_output_bytes: usize,
    pub max_files: usize,
    pub max_files_bytes: usize,
    pub max_env: usize,
    pub memory_mb: u64,
    pub cpus: f64,
    pub pids: i64,
}

impl Limits {
    /// Parse `RUNNER_IMAGES` (comma-separated, required, non-empty) and the run limits.
    pub fn from_env() -> Result<Self> {
        let raw = std::env::var("RUNNER_IMAGES").unwrap_or_default();
        let images = parse_images(&raw)?;
        let default_timeout_seconds =
            agent_infra_kit::cli::env_or("RUN_DEFAULT_TIMEOUT_SECONDS", DEFAULT_TIMEOUT_SECONDS);
        let max_timeout_seconds =
            agent_infra_kit::cli::env_or("RUN_MAX_TIMEOUT_SECONDS", DEFAULT_MAX_TIMEOUT_SECONDS);
        let max_output_bytes =
            agent_infra_kit::cli::env_or("RUN_MAX_OUTPUT_BYTES", DEFAULT_MAX_OUTPUT_BYTES);
        let max_files = agent_infra_kit::cli::env_or("RUN_MAX_FILES", DEFAULT_MAX_FILES);
        let max_files_bytes =
            agent_infra_kit::cli::env_or("RUN_MAX_FILES_BYTES", DEFAULT_MAX_FILES_BYTES);
        let max_env = agent_infra_kit::cli::env_or("RUN_MAX_ENV", DEFAULT_MAX_ENV);
        let memory_mb =
            agent_infra_kit::cli::env_or("RUN_MEMORY_MB", DEFAULT_MEMORY_MB).min(MAX_MEMORY_MB);
        let cpus = agent_infra_kit::cli::env_or("RUN_CPUS", DEFAULT_CPUS).clamp(0.1, MAX_CPUS);
        let pids = agent_infra_kit::cli::env_or("RUN_PIDS", DEFAULT_PIDS);
        Ok(Self {
            images,
            default_timeout_seconds,
            max_timeout_seconds,
            max_output_bytes,
            max_files,
            max_files_bytes,
            max_env,
            memory_mb,
            cpus,
            pids,
        })
    }
}

/// Parse the comma-separated image allowlist. Empty → error (fail closed).
pub fn parse_images(raw: &str) -> Result<Vec<String>> {
    let images: Vec<String> = raw
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if images.is_empty() {
        bail!("RUNNER_IMAGES is required: set a comma-separated allowlist of pre-pulled images (e.g. debian:bookworm-slim,alpine:3.20)");
    }
    Ok(images)
}

#[derive(Debug, Clone)]
pub struct Config {
    pub port: u16,
    pub bind: String,
    pub public_base_url: String,
    pub db_path: String,
    pub docker_proxy_url: String,
    pub token: String,
    pub limits: Limits,
}

impl Config {
    /// Read configuration from the environment. Fails closed without a token or images.
    pub fn from_env() -> Result<Self> {
        let port = agent_infra_kit::cli::port(DEFAULT_PORT);
        let bind = format!("{}:{}", agent_infra_kit::cli::bind_host(), port);
        let public_base_url = agent_infra_kit::cli::public_base_url(DEFAULT_PUBLIC_BASE_URL);
        let db_path = std::env::var("DB_PATH")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_DB_PATH.to_string());
        let docker_proxy_url = std::env::var("DOCKER_PROXY_URL")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_DOCKER_PROXY_URL.to_string());
        let token = agent_infra_kit::token::load_token()?;
        let limits = Limits::from_env()?;
        Ok(Self {
            port,
            bind,
            public_base_url,
            db_path,
            docker_proxy_url,
            token,
            limits,
        })
    }
}
