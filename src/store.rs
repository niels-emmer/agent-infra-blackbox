//! SQLite ledger: runs, changes, cost aggregation, path attribution, timeline.

use agent_infra_kit::args::{self, Args};
use agent_infra_kit::sqlite::Db;
use anyhow::{bail, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SCHEMA: &[&str] = &["CREATE TABLE IF NOT EXISTS runs (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        run_uid TEXT NOT NULL UNIQUE,
        actor TEXT,
        host TEXT,
        harness TEXT,
        session_id TEXT,
        model TEXT,
        status TEXT,
        started_at INTEGER,
        ended_at INTEGER,
        tokens_in INTEGER,
        tokens_out INTEGER,
        cost_usd REAL,
        tool_calls INTEGER,
        summary TEXT,
        meta TEXT NOT NULL DEFAULT '{}',
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_runs_started ON runs(started_at);
    CREATE INDEX IF NOT EXISTS idx_runs_actor ON runs(actor);
    CREATE TABLE IF NOT EXISTS changes (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        change_uid TEXT NOT NULL UNIQUE,
        kind TEXT NOT NULL CHECK (kind IN ('commit','pr','ci','deploy','note')),
        repo TEXT,
        ref TEXT,
        sha TEXT,
        actor TEXT,
        is_ai INTEGER,
        title TEXT,
        summary TEXT,
        url TEXT,
        at INTEGER NOT NULL,
        meta TEXT NOT NULL DEFAULT '{}',
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_changes_at ON changes(at);
    CREATE INDEX IF NOT EXISTS idx_changes_repo ON changes(repo);"];

pub const KINDS: &[&str] = &["commit", "pr", "ci", "deploy", "note"];
pub const MAX_META_BYTES: usize = 16 * 1024;
pub const DEFAULT_LIMIT: u64 = 100;
pub const MAX_LIMIT: u64 = 500;

pub fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn validate_text(field: &str, value: Option<&str>, max_len: usize) -> Result<()> {
    if let Some(v) = value {
        // Count characters, not bytes: sync truncates with `.chars()` and the error
        // message speaks in characters; multi-byte text must fit the same bound.
        if v.chars().count() > max_len {
            bail!("{field} must be at most {max_len} characters");
        }
        if v.chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            bail!("{field} must not contain control characters");
        }
    }
    Ok(())
}

fn opt_f64(args: &Args, key: &str) -> Result<Option<f64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_f64()
            .map(Some)
            .ok_or_else(|| format!("{key} must be a number")),
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .map(Some)
            .map_err(|_| format!("{key} must be a number")),
        Some(_) => Err(format!("{key} must be a number")),
    }
}

/// Ingest input for a run.
#[derive(Debug, Clone, Default)]
pub struct RunInput {
    pub run_uid: String,
    pub actor: Option<String>,
    pub host: Option<String>,
    pub harness: Option<String>,
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub status: Option<String>,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
    pub cost_usd: Option<f64>,
    pub tool_calls: Option<i64>,
    pub summary: Option<String>,
    pub meta: Option<Value>,
}

impl RunInput {
    pub fn from_args(args: &Args) -> Result<Self, String> {
        Ok(Self {
            run_uid: args::require_str(args, "run_uid")?,
            actor: args::opt_str(args, "actor")?,
            host: args::opt_str(args, "host")?,
            harness: args::opt_str(args, "harness")?,
            session_id: args::opt_str(args, "session_id")?,
            model: args::opt_str(args, "model")?,
            status: args::opt_str(args, "status")?,
            started_at: args::opt_u64(args, "started_at")?.map(|v| v.min(i64::MAX as u64) as i64),
            ended_at: args::opt_u64(args, "ended_at")?.map(|v| v.min(i64::MAX as u64) as i64),
            tokens_in: args::opt_u64(args, "tokens_in")?.map(|v| v.min(i64::MAX as u64) as i64),
            tokens_out: args::opt_u64(args, "tokens_out")?.map(|v| v.min(i64::MAX as u64) as i64),
            cost_usd: opt_f64(args, "cost_usd")?,
            tool_calls: args::opt_u64(args, "tool_calls")?.map(|v| v.min(i64::MAX as u64) as i64),
            summary: args::opt_str(args, "summary")?,
            meta: args.get("meta").cloned(),
        })
    }
}

/// Ingest input for a change (commit / pr / ci / deploy / note).
#[derive(Debug, Clone, Default)]
pub struct ChangeInput {
    pub change_uid: Option<String>,
    pub kind: String,
    pub repo: Option<String>,
    pub ref_: Option<String>,
    pub sha: Option<String>,
    pub actor: Option<String>,
    pub is_ai: Option<bool>,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub url: Option<String>,
    pub at: Option<i64>,
    pub meta: Option<Value>,
}

impl ChangeInput {
    pub fn from_args(args: &Args) -> Result<Self, String> {
        Ok(Self {
            change_uid: args::opt_str(args, "change_uid")?,
            kind: args::require_str(args, "kind")?,
            repo: args::opt_str(args, "repo")?,
            ref_: args::opt_str(args, "ref")?,
            sha: args::opt_str(args, "sha")?,
            actor: args::opt_str(args, "actor")?,
            is_ai: args::opt_bool(args, "is_ai")?,
            title: args::opt_str(args, "title")?,
            summary: args::opt_str(args, "summary")?,
            url: args::opt_str(args, "url")?,
            at: args::opt_u64(args, "at")?.map(|v| v.min(i64::MAX as u64) as i64),
            meta: args.get("meta").cloned(),
        })
    }
}

fn run_to_json(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let meta_json: String = row.get(14)?;
    let meta: Value = serde_json::from_str(&meta_json).unwrap_or(Value::Null);
    Ok(json!({
        "id": row.get::<_, i64>(0)?,
        "run_uid": row.get::<_, String>(1)?,
        "actor": row.get::<_, Option<String>>(2)?,
        "host": row.get::<_, Option<String>>(3)?,
        "harness": row.get::<_, Option<String>>(4)?,
        "session_id": row.get::<_, Option<String>>(5)?,
        "model": row.get::<_, Option<String>>(6)?,
        "status": row.get::<_, Option<String>>(7)?,
        "started_at": row.get::<_, Option<i64>>(8)?,
        "ended_at": row.get::<_, Option<i64>>(9)?,
        "tokens_in": row.get::<_, Option<i64>>(10)?,
        "tokens_out": row.get::<_, Option<i64>>(11)?,
        "cost_usd": row.get::<_, Option<f64>>(12)?,
        "tool_calls": row.get::<_, Option<i64>>(13)?,
        "summary": row.get::<_, Option<String>>(15)?,
        "meta": meta
    }))
}

fn change_to_json(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let meta_json: String = row.get(12)?;
    let meta: Value = serde_json::from_str(&meta_json).unwrap_or(Value::Null);
    Ok(json!({
        "id": row.get::<_, i64>(0)?,
        "change_uid": row.get::<_, String>(1)?,
        "kind": row.get::<_, String>(2)?,
        "repo": row.get::<_, Option<String>>(3)?,
        "ref": row.get::<_, Option<String>>(4)?,
        "sha": row.get::<_, Option<String>>(5)?,
        "actor": row.get::<_, Option<String>>(6)?,
        "is_ai": row.get::<_, Option<i64>>(7)?.map(|v| v != 0),
        "title": row.get::<_, Option<String>>(8)?,
        "summary": row.get::<_, Option<String>>(9)?,
        "url": row.get::<_, Option<String>>(10)?,
        "at": row.get::<_, i64>(11)?,
        "meta": meta
    }))
}

const RUN_COLUMNS: &str = "id, run_uid, actor, host, harness, session_id, model, status, started_at, ended_at, tokens_in, tokens_out, cost_usd, tool_calls, meta, summary";
const CHANGE_COLUMNS: &str =
    "id, change_uid, kind, repo, ref, sha, actor, is_ai, title, summary, url, at, meta";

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

    /// Upsert a run by `run_uid`.
    pub fn upsert_run(&self, input: RunInput) -> Result<Value> {
        if input.run_uid.trim().is_empty() {
            bail!("run_uid must not be empty");
        }
        validate_text("run_uid", Some(&input.run_uid), 200)?;
        validate_text("actor", input.actor.as_deref(), 100)?;
        validate_text("host", input.host.as_deref(), 100)?;
        validate_text("harness", input.harness.as_deref(), 50)?;
        validate_text("session_id", input.session_id.as_deref(), 200)?;
        validate_text("model", input.model.as_deref(), 200)?;
        validate_text("status", input.status.as_deref(), 40)?;
        validate_text("summary", input.summary.as_deref(), 500)?;
        let meta_json = serde_json::to_string(input.meta.as_ref().unwrap_or(&json!({})))?;
        if meta_json.len() > MAX_META_BYTES {
            bail!("meta too large (max {MAX_META_BYTES} bytes)");
        }
        let now = now_epoch();
        self.db.with(|conn| {
            conn.execute(
                "INSERT INTO runs (run_uid, actor, host, harness, session_id, model, status, started_at, ended_at, tokens_in, tokens_out, cost_usd, tool_calls, summary, meta, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?16)
                 ON CONFLICT(run_uid) DO UPDATE SET
                   actor = excluded.actor,
                   host = excluded.host,
                   harness = excluded.harness,
                   session_id = excluded.session_id,
                   model = excluded.model,
                   status = excluded.status,
                   started_at = excluded.started_at,
                   ended_at = excluded.ended_at,
                   tokens_in = excluded.tokens_in,
                   tokens_out = excluded.tokens_out,
                   cost_usd = excluded.cost_usd,
                   tool_calls = excluded.tool_calls,
                   summary = excluded.summary,
                   meta = excluded.meta,
                   updated_at = excluded.updated_at",
                params![
                    input.run_uid,
                    input.actor,
                    input.host,
                    input.harness,
                    input.session_id,
                    input.model,
                    input.status,
                    input.started_at,
                    input.ended_at,
                    input.tokens_in,
                    input.tokens_out,
                    input.cost_usd,
                    input.tool_calls,
                    input.summary,
                    meta_json,
                    now
                ],
            )?;
            let sql = format!("SELECT {RUN_COLUMNS} FROM runs WHERE run_uid = ?1");
            Ok(conn.query_row(&sql, params![input.run_uid], run_to_json)?)
        })
    }

    /// Upsert a change by `change_uid` (derived from kind/repo/sha when omitted).
    pub fn upsert_change(&self, input: ChangeInput) -> Result<Value> {
        if !KINDS.contains(&input.kind.as_str()) {
            bail!("kind must be one of: {}", KINDS.join(", "));
        }
        validate_text("change_uid", input.change_uid.as_deref(), 200)?;
        validate_text("repo", input.repo.as_deref(), 200)?;
        validate_text("ref", input.ref_.as_deref(), 200)?;
        validate_text("sha", input.sha.as_deref(), 100)?;
        validate_text("actor", input.actor.as_deref(), 100)?;
        validate_text("title", input.title.as_deref(), 500)?;
        validate_text("summary", input.summary.as_deref(), 4000)?;
        validate_text("url", input.url.as_deref(), 500)?;
        let meta_json = serde_json::to_string(input.meta.as_ref().unwrap_or(&json!({})))?;
        if meta_json.len() > MAX_META_BYTES {
            bail!("meta too large (max {MAX_META_BYTES} bytes)");
        }
        let change_uid = match input.change_uid.as_deref().map(str::trim) {
            Some(uid) if !uid.is_empty() => uid.to_string(),
            _ => match input.sha.as_deref().map(str::trim) {
                Some(sha) if !sha.is_empty() => format!(
                    "{}:{}:{}",
                    input.kind,
                    input.repo.as_deref().unwrap_or(""),
                    sha
                ),
                _ => format!("manual:{}", uuid::Uuid::new_v4()),
            },
        };
        let at = input.at.unwrap_or_else(now_epoch);
        let now = now_epoch();
        let is_ai = input.is_ai.map(|b| b as i64);
        self.db.with(|conn| {
            conn.execute(
                "INSERT INTO changes (change_uid, kind, repo, ref, sha, actor, is_ai, title, summary, url, at, meta, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)
                 ON CONFLICT(change_uid) DO UPDATE SET
                   kind = excluded.kind,
                   repo = excluded.repo,
                   ref = excluded.ref,
                   sha = excluded.sha,
                   actor = excluded.actor,
                   is_ai = excluded.is_ai,
                   title = excluded.title,
                   summary = excluded.summary,
                   url = excluded.url,
                   at = excluded.at,
                   meta = excluded.meta,
                   updated_at = excluded.updated_at",
                params![
                    change_uid,
                    input.kind,
                    input.repo,
                    input.ref_,
                    input.sha,
                    input.actor,
                    is_ai,
                    input.title,
                    input.summary,
                    input.url,
                    at,
                    meta_json,
                    now
                ],
            )?;
            let sql = format!("SELECT {CHANGE_COLUMNS} FROM changes WHERE change_uid = ?1");
            Ok(conn.query_row(&sql, params![change_uid], change_to_json)?)
        })
    }

    /// List runs, newest first, with optional filters.
    pub fn list_runs(
        &self,
        actor: Option<&str>,
        harness: Option<&str>,
        since: Option<i64>,
        status: Option<&str>,
        limit: Option<u64>,
    ) -> Result<Value> {
        let limit = limit.unwrap_or(DEFAULT_LIMIT).min(MAX_LIMIT) as i64;
        let sql = format!(
            "SELECT {RUN_COLUMNS} FROM runs
             WHERE (?1 IS NULL OR actor = ?1)
               AND (?2 IS NULL OR harness = ?2)
               AND (?3 IS NULL OR COALESCE(started_at, created_at) >= ?3)
               AND (?4 IS NULL OR status = ?4)
             ORDER BY COALESCE(started_at, created_at) DESC, id DESC LIMIT ?5"
        );
        self.db.with(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let iter =
                stmt.query_map(params![actor, harness, since, status, limit], run_to_json)?;
            let mut rows = Vec::new();
            for row in iter {
                rows.push(row?);
            }
            let count = rows.len();
            Ok(json!({"runs": rows, "count": count}))
        })
    }

    /// List changes, newest first, with optional filters.
    pub fn list_changes(
        &self,
        repo: Option<&str>,
        since: Option<i64>,
        kind: Option<&str>,
        limit: Option<u64>,
    ) -> Result<Value> {
        let limit = limit.unwrap_or(DEFAULT_LIMIT).min(MAX_LIMIT) as i64;
        let sql = format!(
            "SELECT {CHANGE_COLUMNS} FROM changes
             WHERE (?1 IS NULL OR repo = ?1)
               AND (?2 IS NULL OR at >= ?2)
               AND (?3 IS NULL OR kind = ?3)
             ORDER BY at DESC, id DESC LIMIT ?4"
        );
        self.db.with(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(params![repo, since, kind, limit], change_to_json)?;
            let mut rows = Vec::new();
            for row in iter {
                rows.push(row?);
            }
            let count = rows.len();
            Ok(json!({"changes": rows, "count": count}))
        })
    }

    /// Cost/token summary across runs, with a per-actor breakdown.
    pub fn cost(&self, since: Option<i64>, actor: Option<&str>) -> Result<Value> {
        self.db.with(|conn| {
            let (runs, tokens_in, tokens_out, cost_usd): (i64, i64, i64, f64) = conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(tokens_in),0), COALESCE(SUM(tokens_out),0), COALESCE(SUM(cost_usd),0.0)
                 FROM runs WHERE (?1 IS NULL OR COALESCE(started_at, created_at) >= ?1) AND (?2 IS NULL OR actor = ?2)",
                params![since, actor],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
            let mut stmt = conn.prepare(
                "SELECT COALESCE(actor,'unknown'), COUNT(*), COALESCE(SUM(tokens_in),0), COALESCE(SUM(tokens_out),0), COALESCE(SUM(cost_usd),0.0)
                 FROM runs WHERE (?1 IS NULL OR COALESCE(started_at, created_at) >= ?1) AND (?2 IS NULL OR actor = ?2)
                 GROUP BY 1 ORDER BY 5 DESC LIMIT 50",
            )?;
            let iter = stmt.query_map(params![since, actor], |row| {
                Ok(json!({
                    "actor": row.get::<_, String>(0)?,
                    "runs": row.get::<_, i64>(1)?,
                    "tokens_in": row.get::<_, i64>(2)?,
                    "tokens_out": row.get::<_, i64>(3)?,
                    "cost_usd": row.get::<_, f64>(4)?
                }))
            })?;
            let mut by_actor = Vec::new();
            for row in iter {
                by_actor.push(row?);
            }
            Ok(json!({
                "runs": runs,
                "tokens_in": tokens_in,
                "tokens_out": tokens_out,
                "cost_usd": cost_usd,
                "by_actor": by_actor
            }))
        })
    }

    /// Commit changes whose recorded files touch `path`.
    pub fn who_touched(&self, path: &str, since: Option<i64>) -> Result<Value> {
        let needle = path.trim();
        if needle.is_empty() {
            bail!("path must not be empty");
        }
        let dir_prefix = if needle.ends_with('/') {
            needle.to_string()
        } else {
            format!("{needle}/")
        };
        self.db.with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT change_uid, repo, sha, actor, title, at, meta FROM changes
                 WHERE kind = 'commit' AND (?1 IS NULL OR at >= ?1)
                 ORDER BY at DESC LIMIT 2000",
            )?;
            let iter = stmt.query_map(params![since], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, String>(6)?,
                ))
            })?;
            let mut hits = Vec::new();
            for row in iter {
                let (uid, repo, sha, actor, title, at, meta_json) = row?;
                let meta: Value = serde_json::from_str(&meta_json).unwrap_or(Value::Null);
                let files: Vec<String> = meta
                    .get("files")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let matched: Vec<String> = files
                    .iter()
                    .filter(|f| {
                        f.as_str() == needle || f.starts_with(&dir_prefix) || f.contains(needle)
                    })
                    .cloned()
                    .collect();
                if !matched.is_empty() {
                    hits.push(json!({
                        "change_uid": uid,
                        "repo": repo,
                        "sha": sha,
                        "actor": actor,
                        "title": title,
                        "at": at,
                        "files": matched
                    }));
                }
            }
            if hits.len() > 200 {
                hits.truncate(200);
            }
            let count = hits.len();
            Ok(json!({"path": path, "changes": hits, "count": count}))
        })
    }

    /// Merged recent runs + changes, newest first.
    pub fn timeline(&self, since: Option<i64>, limit: Option<u64>) -> Result<Value> {
        let limit = limit.unwrap_or(50).min(200) as i64;
        self.db.with(|conn| {
            let mut items: Vec<(i64, i64, Value)> = Vec::new();
            {
                let mut stmt = conn.prepare(
                    "SELECT COALESCE(started_at, created_at), id, run_uid, actor, harness, summary FROM runs
                     WHERE (?1 IS NULL OR COALESCE(started_at, created_at) >= ?1)
                     ORDER BY COALESCE(started_at, created_at) DESC, id DESC LIMIT ?2",
                )?;
                let iter = stmt.query_map(params![since, limit], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        json!({
                            "type": "run",
                            "at": row.get::<_, i64>(0)?,
                            "run_uid": row.get::<_, String>(2)?,
                            "actor": row.get::<_, Option<String>>(3)?,
                            "harness": row.get::<_, Option<String>>(4)?,
                            "title": row.get::<_, Option<String>>(5)?
                        }),
                    ))
                })?;
                for row in iter {
                    let (at, id, v) = row?;
                    items.push((at, id, v));
                }
            }
            {
                let mut stmt = conn.prepare(
                    "SELECT at, id, change_uid, kind, repo, title FROM changes
                     WHERE (?1 IS NULL OR at >= ?1)
                     ORDER BY at DESC, id DESC LIMIT ?2",
                )?;
                let iter = stmt.query_map(params![since, limit], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        json!({
                            "type": "change",
                            "at": row.get::<_, i64>(0)?,
                            "change_uid": row.get::<_, String>(2)?,
                            "kind": row.get::<_, String>(3)?,
                            "repo": row.get::<_, Option<String>>(4)?,
                            "title": row.get::<_, Option<String>>(5)?
                        }),
                    ))
                })?;
                for row in iter {
                    let (at, id, v) = row?;
                    items.push((at, id, v));
                }
            }
            items.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
            let out: Vec<Value> = items.into_iter().take(limit as usize).map(|(_, _, v)| v).collect();
            let count = out.len();
            Ok(json!({"items": out, "count": count}))
        })
    }

    /// Optional lookup by run_uid (used by tests/tools).
    pub fn get_run(&self, run_uid: &str) -> Result<Option<Value>> {
        let sql = format!("SELECT {RUN_COLUMNS} FROM runs WHERE run_uid = ?1");
        self.db.with(|conn| {
            let row = conn
                .query_row(&sql, params![run_uid], run_to_json)
                .optional()?;
            Ok(row)
        })
    }
}
