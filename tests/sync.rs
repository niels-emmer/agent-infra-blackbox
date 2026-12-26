//! Sync helpers: OpenCode SQLite fixture + git repo fixture.

use blackbox::sync::{
    change_payload, commit_to_change, git_log, is_ai_commit, opencode_runs, parse_model,
    run_payload,
};
use rusqlite::Connection;
use std::process::Command;

fn setup_opencode_db(path: &std::path::Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE session (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT, title TEXT, agent TEXT, model TEXT, cost REAL, tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER, time_created INTEGER, time_updated INTEGER, time_archived INTEGER);
         CREATE TABLE session_v2 (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT, title TEXT, agent TEXT, model TEXT, cost REAL, tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER, time_created INTEGER, time_updated INTEGER, time_archived INTEGER);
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
        "INSERT INTO session_v2 VALUES ('ses_v2a', NULL, '/repo/b', 'v2 session', 'orchestrator', 'plain-model', 0.25, 2000, 200, 0, 0, 0, 1700000100000, 1700000200000, 1700000200000)",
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
    assert_eq!(runs.len(), 2);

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
    assert_eq!(v1.status.as_deref(), Some("open"));

    let v2 = runs
        .iter()
        .find(|r| r.session_id.as_deref() == Some("ses_v2a"))
        .unwrap();
    assert_eq!(v2.actor.as_deref(), Some("orchestrator"));
    assert_eq!(v2.model.as_deref(), Some("plain-model"));
    assert_eq!(v2.tool_calls, Some(1));
    assert_eq!(v2.status.as_deref(), Some("archived"));

    // --since filters by started_at.
    let recent = opencode_runs(db.to_str().unwrap(), "mac", Some(1_700_000_050)).unwrap();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].session_id.as_deref(), Some("ses_v2a"));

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
