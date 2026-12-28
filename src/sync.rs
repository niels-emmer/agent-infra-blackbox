//! Sync helpers: git log -> changes; OpenCode SQLite -> runs.

use crate::store::{ChangeInput, RunInput};
use anyhow::{anyhow, bail, Context, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

fn truncate(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

/// True when a commit carries an `[ai]` marker in its subject or body.
pub fn is_ai_commit(subject: &str, body: &str) -> bool {
    format!("{subject}\n{body}")
        .to_ascii_lowercase()
        .contains("[ai]")
}

/// Normalise OpenCode's model field: plain string stays; JSON `{providerID,id,variant}`
/// becomes `provider/id`.
pub fn parse_model(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with('{') {
        if let Ok(value) = serde_json::from_str::<Value>(raw) {
            if let Some(id) = value
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                let provider = value
                    .get("providerID")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                return Some(match provider {
                    Some(p) => format!("{p}/{id}"),
                    None => id.to_string(),
                });
            }
        }
    }
    Some(raw.to_string())
}

/// Derive a repo name from `git remote get-url origin`, else the directory name.
pub fn default_repo_name(repo: &str) -> String {
    if let Ok(output) = Command::new("git")
        .args(["-C", repo, "remote", "get-url", "origin"])
        .output()
    {
        if output.status.success() {
            let url = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let name = url
                .rsplit('/')
                .next()
                .unwrap_or("")
                .trim_end_matches(".git")
                .to_string();
            if !name.is_empty() {
                return name;
            }
        }
    }
    Path::new(repo)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "repo".to_string())
}

#[derive(Debug, Clone)]
pub struct GitCommit {
    pub sha: String,
    pub author: String,
    pub at: i64,
    pub subject: String,
    pub body: String,
    pub files: Vec<String>,
}

fn git_files(repo: &str, sha: &str) -> Vec<String> {
    let output = Command::new("git")
        .args(["-C", repo, "show", "--pretty=format:", "--name-only", sha])
        .output();
    match output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(200)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// Read commits from a git repo (newest first, `git log`).
pub fn git_log(repo: &str, limit: usize, since: Option<i64>) -> Result<Vec<GitCommit>> {
    let output = Command::new("git")
        .args([
            "-C",
            repo,
            "log",
            "-n",
            &limit.to_string(),
            "--format=%H%x1f%an%x1f%at%x1f%s%x1f%b%x1e",
        ])
        .output()
        .with_context(|| format!("running git log in {repo}"))?;
    if !output.status.success() {
        return Err(anyhow!(
            "git log failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut commits = Vec::new();
    for record in text.split('\u{1e}') {
        let record = record.trim_matches('\n');
        if record.trim().is_empty() {
            continue;
        }
        let mut fields = record.splitn(5, '\u{1f}');
        let sha = fields.next().unwrap_or("").trim().to_string();
        let author = fields.next().unwrap_or("").trim().to_string();
        let at = fields
            .next()
            .unwrap_or("0")
            .trim()
            .parse::<i64>()
            .unwrap_or(0);
        let subject = fields.next().unwrap_or("").trim().to_string();
        let body = fields.next().unwrap_or("").trim().to_string();
        if sha.is_empty() {
            continue;
        }
        if let Some(since) = since {
            if at < since {
                continue;
            }
        }
        let files = git_files(repo, &sha);
        commits.push(GitCommit {
            sha,
            author,
            at,
            subject,
            body,
            files,
        });
    }
    Ok(commits)
}

/// Convert a git commit to a `change` ingest payload.
pub fn commit_to_change(repo_name: &str, commit: &GitCommit) -> ChangeInput {
    let ai = is_ai_commit(&commit.subject, &commit.body);
    ChangeInput {
        change_uid: None, // derived as commit:<repo>:<sha>
        kind: "commit".to_string(),
        repo: Some(repo_name.to_string()),
        ref_: None,
        sha: Some(commit.sha.clone()),
        actor: Some(commit.author.clone()),
        is_ai: Some(ai),
        title: Some(truncate(&commit.subject, 500)),
        summary: if commit.body.is_empty() {
            None
        } else {
            Some(truncate(&commit.body, 4000))
        },
        url: None,
        at: Some(commit.at),
        meta: Some(json!({"files": commit.files, "ai": ai})),
    }
}

fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name = ?1",
        [name],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count > 0)
    .unwrap_or(false)
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> bool {
    let sql = format!("PRAGMA table_info({table})");
    conn.prepare(&sql)
        .and_then(|mut stmt| {
            let mut rows = stmt.query([])?;
            let mut found = false;
            while let Some(row) = rows.next()? {
                if row.get::<_, String>(1)? == column {
                    found = true;
                    break;
                }
            }
            Ok(found)
        })
        .unwrap_or(false)
}

/// Window in which a session without an explicit end marker still counts as `open`.
const OPEN_WINDOW_SECS: i64 = 24 * 60 * 60;

/// Derive a run's status from OpenCode's session fields (times in epoch seconds).
///
/// `session_v2` records how a session ended: `time_archived` → `archived`,
/// else `idle_outcome` (`succeeded` / `failed` / `interrupted`), else `time_idle`
/// → `idle`. Rows without any end marker (legacy `session` rows, or sessions
/// predating OpenCode's idle tracking) are `open` only if updated within
/// [`OPEN_WINDOW_SECS`], otherwise `ended`.
pub fn run_status(
    time_archived: Option<i64>,
    time_idle: Option<i64>,
    idle_outcome: Option<&str>,
    time_updated: Option<i64>,
    now: i64,
) -> String {
    if time_archived.is_some() {
        return "archived".to_string();
    }
    if let Some(outcome) = idle_outcome.map(str::trim).filter(|s| !s.is_empty()) {
        return truncate(outcome, 40);
    }
    if time_idle.is_some() {
        return "idle".to_string();
    }
    match time_updated {
        Some(updated) if updated >= now - OPEN_WINDOW_SECS => "open".to_string(),
        _ => "ended".to_string(),
    }
}

/// Read OpenCode sessions (`session` + `session_v2`) from its SQLite DB as run records.
///
/// Read-only: opens the DB with `SQLITE_OPEN_READ_ONLY` (WAL is honoured).
pub fn opencode_runs(db_file: &str, host: &str, since: Option<i64>) -> Result<Vec<RunInput>> {
    // Plain filesystem path only: bundled SQLite is built with SQLITE_USE_URI, so a
    // `file:...` URI in --db would otherwise select another path or mode. Read-only so
    // the live DB is never modified.
    let db_file = db_file.trim();
    if db_file.is_empty() || db_file.starts_with("file:") {
        bail!("opencode DB path must be a plain filesystem path, not a URI");
    }
    let conn = Connection::open_with_flags(db_file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("opening OpenCode DB {db_file}"))?;

    // Tool-call counts per session (v2: session_part.type; v1: part.data.type).
    let mut tool_counts: HashMap<String, i64> = HashMap::new();
    let count_queries = [
        ("session_part", "SELECT session_id, COUNT(*) FROM session_part WHERE type = 'tool' GROUP BY session_id"),
        ("part", "SELECT session_id, COUNT(*) FROM part WHERE json_extract(data, '$.type') = 'tool' GROUP BY session_id"),
    ];
    for (table, sql) in count_queries {
        if !table_exists(&conn, table) {
            continue;
        }
        if let Ok(mut stmt) = conn.prepare(sql) {
            if let Ok(iter) = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            }) {
                for row in iter.flatten() {
                    *tool_counts.entry(row.0).or_insert(0) += row.1;
                }
            }
        }
    }

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let mut runs = Vec::new();
    for table in ["session", "session_v2"] {
        if !table_exists(&conn, table) {
            continue;
        }
        // v2 tracks how a session ended; the legacy v1 table has no such columns.
        let extra_cols = match (
            table_has_column(&conn, table, "time_idle"),
            table_has_column(&conn, table, "idle_outcome"),
        ) {
            (true, true) => ", time_idle, idle_outcome",
            (true, false) => ", time_idle, NULL",
            (false, true) => ", NULL, idle_outcome",
            (false, false) => ", NULL, NULL",
        };
        let sql = format!(
            "SELECT id, parent_id, directory, title, agent, model, cost, tokens_input, tokens_output, tokens_reasoning, tokens_cache_read, tokens_cache_write, time_created, time_updated, time_archived{extra_cols} FROM {table}"
        );
        let mut stmt = conn.prepare(&sql)?;
        let iter = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<f64>>(6)?,
                row.get::<_, Option<i64>>(7)?,
                row.get::<_, Option<i64>>(8)?,
                row.get::<_, Option<i64>>(9)?,
                row.get::<_, Option<i64>>(10)?,
                row.get::<_, Option<i64>>(11)?,
                row.get::<_, Option<i64>>(12)?,
                row.get::<_, Option<i64>>(13)?,
                row.get::<_, Option<i64>>(14)?,
                row.get::<_, Option<i64>>(15)?,
                row.get::<_, Option<String>>(16)?,
            ))
        })?;
        for row in iter {
            let (
                id,
                parent_id,
                directory,
                title,
                agent,
                model_raw,
                cost,
                tokens_input,
                tokens_output,
                tokens_reasoning,
                tokens_cache_read,
                tokens_cache_write,
                time_created,
                time_updated,
                time_archived,
                time_idle,
                idle_outcome,
            ) = row?;
            let started_at = time_created.map(|ms| ms / 1000);
            if let (Some(since), Some(started)) = (since, started_at) {
                if started < since {
                    continue;
                }
            }
            let run_uid = format!("opencode:{host}:{id}");
            runs.push(RunInput {
                run_uid,
                actor: Some(agent.clone().unwrap_or_else(|| "opencode".to_string())),
                host: Some(host.to_string()),
                harness: Some("opencode".to_string()),
                session_id: Some(id.clone()),
                model: parse_model(model_raw.as_deref()),
                status: Some(run_status(
                    time_archived,
                    time_idle,
                    idle_outcome.as_deref(),
                    time_updated.map(|ms| ms / 1000),
                    now,
                )),
                started_at,
                ended_at: time_updated.map(|ms| ms / 1000),
                tokens_in: tokens_input,
                tokens_out: tokens_output,
                cost_usd: cost,
                tool_calls: tool_counts.get(&id).copied(),
                summary: title.as_deref().map(|t| truncate(t, 500)),
                meta: Some(json!({
                    "directory": directory,
                    "parent_id": parent_id,
                    "agent": agent,
                    "tokens_reasoning": tokens_reasoning,
                    "tokens_cache_read": tokens_cache_read,
                    "tokens_cache_write": tokens_cache_write,
                    "source_table": table
                })),
            });
        }
    }
    runs.sort_by_key(|run| std::cmp::Reverse(run.started_at));
    Ok(runs)
}

/// Serialise a RunInput as the `POST /v1/runs` body.
pub fn run_payload(run: &RunInput) -> Value {
    let mut body = json!({"run_uid": run.run_uid});
    let mut set = |key: &str, value: &Value| {
        if !value.is_null() {
            body[key] = value.clone();
        }
    };
    let opt_s = |v: &Option<String>| serde_json::to_value(v).unwrap_or(Value::Null);
    set("actor", &opt_s(&run.actor));
    set("host", &opt_s(&run.host));
    set("harness", &opt_s(&run.harness));
    set("session_id", &opt_s(&run.session_id));
    set("model", &opt_s(&run.model));
    set("status", &opt_s(&run.status));
    set(
        "started_at",
        &serde_json::to_value(run.started_at).unwrap_or(Value::Null),
    );
    set(
        "ended_at",
        &serde_json::to_value(run.ended_at).unwrap_or(Value::Null),
    );
    set(
        "tokens_in",
        &serde_json::to_value(run.tokens_in).unwrap_or(Value::Null),
    );
    set(
        "tokens_out",
        &serde_json::to_value(run.tokens_out).unwrap_or(Value::Null),
    );
    set(
        "cost_usd",
        &serde_json::to_value(run.cost_usd).unwrap_or(Value::Null),
    );
    set(
        "tool_calls",
        &serde_json::to_value(run.tool_calls).unwrap_or(Value::Null),
    );
    set("summary", &opt_s(&run.summary));
    set("meta", run.meta.as_ref().unwrap_or(&Value::Null));
    body
}

/// Serialise a ChangeInput as the `POST /v1/changes` body.
pub fn change_payload(change: &ChangeInput) -> Value {
    let mut body = json!({"kind": change.kind});
    let mut set = |key: &str, value: &Value| {
        if !value.is_null() {
            body[key] = value.clone();
        }
    };
    let opt_s = |v: &Option<String>| serde_json::to_value(v).unwrap_or(Value::Null);
    set("change_uid", &opt_s(&change.change_uid));
    set("repo", &opt_s(&change.repo));
    set("ref", &opt_s(&change.ref_));
    set("sha", &opt_s(&change.sha));
    set("actor", &opt_s(&change.actor));
    set(
        "is_ai",
        &serde_json::to_value(change.is_ai).unwrap_or(Value::Null),
    );
    set("title", &opt_s(&change.title));
    set("summary", &opt_s(&change.summary));
    set("url", &opt_s(&change.url));
    set(
        "at",
        &serde_json::to_value(change.at).unwrap_or(Value::Null),
    );
    set("meta", change.meta.as_ref().unwrap_or(&Value::Null));
    body
}
