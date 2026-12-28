//! Sync helpers: OpenCode SQLite fixture + git repo fixture.

use blackbox::sync::{
    change_payload, commit_to_change, git_log, is_ai_commit, opencode_runs, parse_model,
    run_payload, run_status,
};
use rusqlite::Connection;
use std::process::Command;

fn setup_opencode_db(path: &std::path::Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE session (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT, title TEXT, agent TEXT, model TEXT, cost REAL, tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER, time_created INTEGER, time_updated INTEGER, time_archived INTEGER);
         CREATE TABLE session_v2 (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT, title TEXT, agent TEXT, model TEXT, cost REAL, tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER, time_created INTEGER, time_updated INTEGER, time_archived INTEGER, time_idle INTEGER, idle_outcome TEXT);
         CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT);
         CREATE TABLE session_part (message_id TEXT, session_id TEXT, ordinal INTEGER, type TEXT, call_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT, PRIMARY KEY(message_id, ordinal));",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session VALUES ('ses_v1a', NULL, '/repo/a', 'v1 session', NULL, '{\"id\":\"deepseek-v4.1-flash\",\"providerID\":\"opencode\"}', 0.10, 1000, 100, 50, 20, 10, 1700000000000, 1700000050000, NULL)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_v2 VALUES ('ses_v2a', NULL, '/repo/b', 'v2 session', 'orchestrator', 'plain-model', 0.25, 2000, 200, 0, 0, 0, 1700000100000, 1700000200000, 1700000200000, NULL, NULL)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_v2 VALUES ('ses_v2b', NULL, '/repo/b', 'active session', 'orchestrator', 'plain-model', 0.0, 0, 0, 0, 0, 0, 1700000200000, 1700000210000, NULL, NULL, NULL)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_v2 VALUES ('ses_v2c', NULL, '/repo/c', 'succeeded session', 'orchestrator', 'plain-model', 0.5, 4000, 400, 0, 0, 0, 1700000300000, 1700000310000, NULL, 1700000310000, 'succeeded')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_v2 VALUES ('ses_v2d', NULL, '/repo/d', 'idle session', 'orchestrator', 'plain-model', 0.1, 500, 50, 0, 0, 0, 1700000400000, 1700000410000, NULL, 1700000410000, NULL)",
        [],
    )
    .unwrap();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    conn.execute(
        &format!("INSERT INTO session_v2 VALUES ('ses_v2e', NULL, '/repo/e', 'live session', 'orchestrator', 'plain-model', 0.0, 0, 0, 0, 0, 0, {now_ms}, {now_ms}, NULL, NULL, NULL)"),
        [],
    )
    .unwrap();
    conn.execute_batch(
        "INSERT INTO part VALUES ('p1','m1','ses_v1a',0,0,'{\"type\":\"tool\"}');
         INSERT INTO part VALUES ('p2','m2','ses_v1a',0,0,'{\"type\":\"tool\"}');
         INSERT INTO part VALUES ('p3','m3','ses_v1a',0,0,'{\"type\":\"text\"}');
         INSERT INTO session_part VALUES ('m4','ses_v2a',0,'tool',NULL,0,0,'{}');
         INSERT INTO session_part VALUES ('m5','ses_v2a',1,'text',NULL,0,0,'{}');",
    )
    .unwrap();
}

#[test]
fn opencode_runs_reads_both_tables_and_tool_counts() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("opencode.db");
    setup_opencode_db(&db);
    let runs = opencode_runs(db.to_str().unwrap(), "mac", None).unwrap();
    assert_eq!(runs.len(), 6);

    let v1 = runs
        .iter()
        .find(|r| r.session_id.as_deref() == Some("ses_v1a"))
        .unwrap();
    assert_eq!(v1.run_uid, "opencode:mac:ses_v1a");
    assert_eq!(v1.actor.as_deref(), Some("opencode"));
    assert_eq!(v1.model.as_deref(), Some("opencode/deepseek-v4.1-flash"));
    assert_eq!(v1.started_at, Some(1_700_000_000));
    assert_eq!(v1.ended_at, Some(1_700_000_050));
    assert_eq!(v1.tokens_in, Some(1000));
    assert_eq!(v1.tokens_out, Some(100));
    assert_eq!(v1.tool_calls, Some(2));
    // Legacy v1 rows have no idle marker and are long stale.
    assert_eq!(v1.status.as_deref(), Some("ended"));

    let v2 = runs
        .iter()
        .find(|r| r.session_id.as_deref() == Some("ses_v2a"))
        .unwrap();
    assert_eq!(v2.actor.as_deref(), Some("orchestrator"));
    assert_eq!(v2.model.as_deref(), Some("plain-model"));
    assert_eq!(v2.tool_calls, Some(1));
    assert_eq!(v2.status.as_deref(), Some("archived"));

    // v2 idle_outcome becomes the run status; idle without an outcome is "idle";
    // a stale row without an end marker is "ended"; a recently updated one is "open".
    let find = |id: &str| {
        runs.iter()
            .find(|r| r.session_id.as_deref() == Some(id))
            .unwrap()
    };
    assert_eq!(find("ses_v2b").status.as_deref(), Some("ended"));
    assert_eq!(find("ses_v2c").status.as_deref(), Some("succeeded"));
    assert_eq!(find("ses_v2d").status.as_deref(), Some("idle"));
    assert_eq!(find("ses_v2e").status.as_deref(), Some("open"));

    // --since filters by started_at.
    let recent = opencode_runs(db.to_str().unwrap(), "mac", Some(1_700_000_050)).unwrap();
    assert_eq!(recent.len(), 5);
    assert_eq!(recent[0].session_id.as_deref(), Some("ses_v2e"));
    assert!(recent
        .iter()
        .all(|r| r.started_at.unwrap() >= 1_700_000_050));

    // Payload serialisation keeps non-null fields.
    let payload = run_payload(v1);
    assert_eq!(payload["run_uid"], "opencode:mac:ses_v1a");
    assert_eq!(payload["tokens_in"], 1000);
    assert_eq!(payload["session_id"], "ses_v1a");
}

#[test]
fn db_path_is_not_treated_as_a_uri() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("opencode.db");
    setup_opencode_db(&db);
    let uri = format!("file:{}?mode=ro", db.display());
    assert!(opencode_runs(&uri, "mac", None).is_err());
}

#[test]
fn session_v2_without_idle_columns_defaults_to_ended() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("opencode.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT, title TEXT, agent TEXT, model TEXT, cost REAL, tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER, time_created INTEGER, time_updated INTEGER, time_archived INTEGER);
         INSERT INTO session_v2 VALUES ('ses_old', NULL, '/repo', 'old', NULL, 'm', 0, 0, 0, 0, 0, 0, 1700000000000, 1700000050000, NULL);",
    )
    .unwrap();
    drop(conn);
    let runs = opencode_runs(db.to_str().unwrap(), "mac", None).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status.as_deref(), Some("ended"));
}

#[test]
fn session_v2_with_partial_idle_columns() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("opencode.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT, title TEXT, agent TEXT, model TEXT, cost REAL, tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER, time_created INTEGER, time_updated INTEGER, time_archived INTEGER, time_idle INTEGER);
         INSERT INTO session_v2 VALUES ('ses_idle', NULL, '/repo', 'idle', NULL, 'm', 0, 0, 0, 0, 0, 0, 1700000000000, 1700000050000, NULL, 1700000050000);",
    )
    .unwrap();
    drop(conn);
    let runs = opencode_runs(db.to_str().unwrap(), "mac", None).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status.as_deref(), Some("idle"));

    let dir2 = tempfile::tempdir().unwrap();
    let db2 = dir2.path().join("opencode.db");
    let conn2 = Connection::open(&db2).unwrap();
    conn2
        .execute_batch(
            "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT, title TEXT, agent TEXT, model TEXT, cost REAL, tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER, time_created INTEGER, time_updated INTEGER, time_archived INTEGER, idle_outcome TEXT);
             INSERT INTO session_v2 VALUES ('ses_outcome', NULL, '/repo', 'outcome', NULL, 'm', 0, 0, 0, 0, 0, 0, 1700000000000, 1700000050000, NULL, 'succeeded');",
        )
        .unwrap();
    drop(conn2);
    let runs2 = opencode_runs(db2.to_str().unwrap(), "mac", None).unwrap();
    assert_eq!(runs2.len(), 1);
    assert_eq!(runs2[0].status.as_deref(), Some("succeeded"));
}

#[test]
fn run_status_precedence_and_truncation() {
    let now = 1_800_000_000;
    let recent = Some(now - 60);
    let stale = Some(now - 2 * 86_400);

    assert_eq!(
        run_status(Some(1), Some(1), Some("succeeded"), stale, now),
        "archived"
    );
    assert_eq!(
        run_status(None, Some(1), Some(" failed "), stale, now),
        "failed"
    );
    assert_eq!(run_status(None, Some(1), None, stale, now), "idle");
    assert_eq!(run_status(None, None, None, recent, now), "open");
    assert_eq!(run_status(None, None, None, stale, now), "ended");
    assert_eq!(run_status(None, None, None, None, now), "ended");
    assert_eq!(run_status(None, None, Some("   "), stale, now), "ended");
    assert_eq!(
        run_status(None, None, Some(&"x".repeat(50)), stale, now).len(),
        40
    );
}

#[test]
fn helper_parsers() {
    assert!(is_ai_commit("feat: x", "body\n\n[ai] lifecycle"));
    assert!(!is_ai_commit("feat: x", "no marker"));
    assert_eq!(
        parse_model(Some(
            r#"{"id":"deepseek-v4.1-flash","providerID":"opencode"}"#
        )),
        Some("opencode/deepseek-v4.1-flash".to_string())
    );
    assert_eq!(parse_model(Some("plain")), Some("plain".to_string()));
    assert_eq!(parse_model(None), None);
}

#[test]
fn git_log_and_commit_to_change_against_temp_repo() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test User"]);
    std::fs::write(repo.join("hello.txt"), "hi").unwrap();
    git(&["add", "."]);
    git(&[
        "commit",
        "-q",
        "-m",
        "initial commit",
        "-m",
        "[ai] test body",
    ]);

    let commits = git_log(repo.to_str().unwrap(), 10, None).unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].subject, "initial commit");
    assert!(commits[0].files.contains(&"hello.txt".to_string()));

    let change = commit_to_change("demo-repo", &commits[0]);
    assert_eq!(change.kind, "commit");
    assert_eq!(change.repo.as_deref(), Some("demo-repo"));
    assert_eq!(change.is_ai, Some(true));
    assert_eq!(change.title.as_deref(), Some("initial commit"));
    let meta = change.meta.as_ref().unwrap();
    assert_eq!(meta["files"][0], "hello.txt");
    let payload = change_payload(&change);
    assert_eq!(payload["kind"], "commit");
    assert_eq!(payload["is_ai"], true);
    assert_eq!(payload["repo"], "demo-repo");
}
