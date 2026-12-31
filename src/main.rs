use anyhow::{anyhow, Result};
use base64::Engine;
use clap::{Parser, Subcommand};
use runner::app::{build_router, build_state};
use runner::config::Config;
use runner::store::Store;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

#[derive(Parser)]
#[command(
    name = "runner",
    version,
    about = "Sandbox executor for agents — run one command in a clean, disposable container"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the HTTP + MCP server (default).
    Serve,
    /// Probe the local health endpoint (container healthcheck).
    Healthcheck,
    /// Print the version.
    Version,
    /// Show the allowed images and run limits via the HTTP API.
    Images {
        #[arg(long)]
        base_url: Option<String>,
    },
    /// Run one command via the HTTP API.
    Run {
        image: String,
        #[arg(required = true)]
        cmd: Vec<String>,
        /// Upload a local file to a container path (repeatable): --file <local>:<container-path>
        #[arg(long = "file")]
        files: Vec<String>,
        /// Read stdin from a local file (written to /work/.runner-stdin).
        #[arg(long)]
        stdin: Option<String>,
        /// Environment variable K=V (repeatable).
        #[arg(long = "env")]
        env: Vec<String>,
        #[arg(long)]
        timeout: Option<u64>,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// List the run ledger via the HTTP API.
    Runs {
        #[arg(long)]
        owner: Option<String>,
        #[arg(long)]
        limit: Option<u64>,
        #[arg(long)]
        base_url: Option<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    agent_infra_kit::cli::init_logging("runner=info,tower_http=warn");
    let cli = Cli::parse();
    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(Config::from_env()?).await,
        Command::Healthcheck => {
            let port = agent_infra_kit::cli::port(8798);
            agent_infra_kit::cli::healthcheck(port)
        }
        Command::Version => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::Images { base_url } => {
            api_call("GET", &format!("{}/v1/images", base(base_url)), None)
        }
        Command::Run {
            image,
            cmd,
            files,
            stdin,
            env,
            timeout,
            owner,
            base_url,
        } => {
            let mut body = json!({"image": image, "cmd": cmd});
            if let Some(stdin) = stdin {
                let content = std::fs::read_to_string(&stdin)
                    .map_err(|e| anyhow!("reading stdin file {stdin}: {e}"))?;
                body["stdin"] = Value::String(content);
            }
            if !env.is_empty() {
                let mut map = serde_json::Map::new();
                for pair in env {
                    let (k, v) = pair
                        .split_once('=')
                        .ok_or_else(|| anyhow!("--env expects K=V, got {pair:?}"))?;
                    map.insert(k.to_string(), Value::String(v.to_string()));
                }
                body["env"] = Value::Object(map);
            }
            if !files.is_empty() {
                let mut map = serde_json::Map::new();
                for spec in files {
                    let (local, container) = spec.rsplit_once(':').ok_or_else(|| {
                        anyhow!("--file expects <local>:<container-path>, got {spec:?}")
                    })?;
                    let bytes =
                        std::fs::read(local).map_err(|e| anyhow!("reading file {local}: {e}"))?;
                    map.insert(
                        container.to_string(),
                        Value::String(base64::engine::general_purpose::STANDARD.encode(bytes)),
                    );
                }
                body["files"] = Value::Object(map);
            }
            if let Some(timeout) = timeout {
                body["timeout_seconds"] = json!(timeout);
            }
            if let Some(owner) = owner {
                body["owner"] = Value::String(owner);
            }
            api_call("POST", &format!("{}/v1/runs", base(base_url)), Some(&body))
        }
        Command::Runs {
            owner,
            limit,
            base_url,
        } => {
            let mut query: Vec<String> = Vec::new();
            if let Some(owner) = owner {
                query.push(format!("owner={}", percent_encode(&owner)));
            }
            if let Some(limit) = limit {
                query.push(format!("limit={limit}"));
            }
            let suffix = if query.is_empty() {
                String::new()
            } else {
                format!("?{}", query.join("&"))
            };
            api_call("GET", &format!("{}/v1/runs{suffix}", base(base_url)), None)
        }
    }
}

fn base(flag: Option<String>) -> String {
    flag.or_else(|| std::env::var("RUNNER_BASE_URL").ok())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("http://127.0.0.1:{}", agent_infra_kit::cli::port(8798)))
}

fn api_call(method: &str, url: &str, body: Option<&Value>) -> Result<()> {
    let token = agent_infra_kit::token::load_token()?;
    let resp = agent_infra_kit::simple_http::request(method, url, Some(&token), body)
        .map_err(|e| anyhow!("request failed: {e}"))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&resp.body).unwrap_or(resp.text.clone())
    );
    if !(200..300).contains(&resp.status) {
        anyhow::bail!("HTTP {}", resp.status);
    }
    Ok(())
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

async fn serve(cfg: Config) -> Result<()> {
    let db = agent_infra_kit::sqlite::Db::open(&cfg.db_path)?;
    let store = Arc::new(Store::new(db)?);
    let limits = Arc::new(cfg.limits.clone());
    let state = build_state(
        store,
        limits,
        cfg.docker_proxy_url.clone(),
        Duration::from_millis(200),
        cfg.token.clone(),
        &cfg.public_base_url,
    );
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
    tracing::info!(
        bind = %cfg.bind,
        db = %cfg.db_path,
        proxy = %cfg.docker_proxy_url,
        images = %cfg.limits.images.join(","),
        "runner listening"
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(agent_infra_kit::http::shutdown_signal())
        .await?;
    Ok(())
}
