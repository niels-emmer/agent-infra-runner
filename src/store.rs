//! SQLite-backed run ledger. Never stores stdout/stderr.

use agent_infra_kit::sqlite::Db;
use anyhow::{anyhow, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_LIST_LIMIT: u64 = 50;
pub const MAX_LIST_LIMIT: u64 = 200;

pub const SCHEMA: &[&str] = &["CREATE TABLE IF NOT EXISTS runs (
        id TEXT PRIMARY KEY,
        owner TEXT,
        image TEXT NOT NULL,
        cmd TEXT NOT NULL,
        status TEXT NOT NULL CHECK (status IN ('ok','error','timeout')),
        exit_code INTEGER,
        timed_out INTEGER NOT NULL,
        duration_ms INTEGER NOT NULL,
        output_bytes INTEGER NOT NULL,
        created_at INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_runs_created ON runs(created_at);
    CREATE INDEX IF NOT EXISTS idx_runs_owner ON runs(owner);"];

const SELECT_COLUMNS: &str =
    "id, owner, image, cmd, status, exit_code, timed_out, duration_ms, output_bytes, created_at";

#[derive(Debug, Clone)]
pub struct RunRow {
    pub id: String,
    pub owner: Option<String>,
    pub image: String,
    pub cmd: String,
    pub status: String,
    pub exit_code: Option<i64>,
    pub timed_out: bool,
    pub duration_ms: i64,
    pub output_bytes: i64,
    pub created_at: i64,
}

impl RunRow {
    pub fn to_json(&self) -> Value {
        let cmd: Value = serde_json::from_str(&self.cmd).unwrap_or_else(|_| json!([]));
        json!({
            "run_id": self.id,
            "owner": self.owner,
            "image": self.image,
            "cmd": cmd,
            "status": self.status,
            "exit_code": self.exit_code,
            "timed_out": self.timed_out,
            "duration_ms": self.duration_ms,
            "output_bytes": self.output_bytes,
            "created_at": self.created_at
        })
    }
}

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `status` = 'timeout' if timed_out, 'ok' if exit_code == 0, else 'error'.
pub fn status_for(timed_out: bool, exit_code: Option<i64>) -> &'static str {
    if timed_out {
        "timeout"
    } else if exit_code == Some(0) {
        "ok"
    } else {
        "error"
    }
}

fn row_to_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunRow> {
    Ok(RunRow {
        id: row.get(0)?,
        owner: row.get(1)?,
        image: row.get(2)?,
        cmd: row.get(3)?,
        status: row.get(4)?,
        exit_code: row.get(5)?,
        timed_out: row.get::<_, i64>(6)? != 0,
        duration_ms: row.get(7)?,
        output_bytes: row.get(8)?,
        created_at: row.get(9)?,
    })
}

#[derive(Clone)]
pub struct Store {
    db: Db,
}

impl Store {
    pub fn new(db: Db) -> Result<Self> {
        db.migrate(SCHEMA)?;
        Ok(Self { db })
    }

    pub fn db(&self) -> &Db {
        &self.db
    }

    /// Record a finished run. `cmd` is stored as a JSON array; stdout/stderr are never stored.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        id: &str,
        owner: Option<&str>,
        image: &str,
        cmd: &[String],
        timed_out: bool,
        exit_code: Option<i64>,
        duration_ms: i64,
        output_bytes: i64,
    ) -> Result<()> {
        let status = status_for(timed_out, exit_code);
        let cmd_json = serde_json::to_string(cmd)?;
        let created_at = now_epoch();
        self.db.with(|conn| {
            conn.execute(
                "INSERT INTO runs (id, owner, image, cmd, status, exit_code, timed_out, duration_ms, output_bytes, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    id,
                    owner,
                    image,
                    cmd_json,
                    status,
                    exit_code,
                    timed_out as i64,
                    duration_ms,
                    output_bytes,
                    created_at
                ],
            )?;
            Ok(())
        })
    }

    /// One run by id.
    pub fn get(&self, run_id: &str) -> Result<Option<Value>> {
        let sql = format!("SELECT {SELECT_COLUMNS} FROM runs WHERE id = ?1");
        self.db.with(|conn| {
            Ok(conn
                .query_row(&sql, params![run_id], row_to_run)
                .optional()?
                .map(|r| r.to_json()))
        })
    }

    /// List runs, newest first, with optional filters.
    pub fn list(
        &self,
        owner: Option<&str>,
        since: Option<i64>,
        status: Option<&str>,
        limit: Option<u64>,
    ) -> Result<Value> {
        if let Some(s) = status {
            if !matches!(s, "ok" | "error" | "timeout") {
                return Err(anyhow!("status must be one of ok, error, timeout"));
            }
        }
        let limit = limit.unwrap_or(DEFAULT_LIST_LIMIT).min(MAX_LIST_LIMIT) as i64;
        let owner_filter = owner.map(str::to_string);
        let status_filter = status.map(str::to_string);
        let runs: Vec<Value> = self.db.with(|conn| {
            let sql = format!(
                "SELECT {SELECT_COLUMNS} FROM runs
                 WHERE (?1 IS NULL OR owner = ?1)
                   AND (?2 IS NULL OR created_at >= ?2)
                   AND (?3 IS NULL OR status = ?3)
                 ORDER BY created_at DESC, id
                 LIMIT ?4"
            );
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(
                params![owner_filter, since, status_filter, limit],
                row_to_run,
            )?;
            let mut out = Vec::new();
            for row in iter {
                out.push(row?.to_json());
            }
            Ok(out)
        })?;
        let count = runs.len();
        Ok(json!({"runs": runs, "count": count}))
    }
}
