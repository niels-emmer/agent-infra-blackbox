//! Ledger store tests against a real SQLite database.

use agent_infra_kit::sqlite::Db;
use blackbox::store::{ChangeInput, RunInput, Store};
use serde_json::json;

fn new_store() -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Db::open(dir.path().join("blackbox.db")).expect("open db");
    (Store::new(db).expect("store"), dir)
}

fn run(uid: &str, actor: &str, start: i64, cost: f64) -> RunInput {
    RunInput {
        run_uid: uid.to_string(),
        actor: Some(actor.to_string()),
        host: Some("mac".to_string()),
        harness: Some("opencode".to_string()),
        session_id: Some(uid.to_string()),
        model: Some("opencode/deepseek-v4.1-flash".to_string()),
        status: Some("open".to_string()),
        started_at: Some(start),
        ended_at: Some(start + 10),
        tokens_in: Some(100),
        tokens_out: Some(20),
        cost_usd: Some(cost),
        tool_calls: Some(3),
        summary: Some(format!("run {uid}")),
        meta: Some(json!({"directory": "/x"})),
    }
}

#[test]
fn upsert_run_is_idempotent_and_filterable() {
    let (store, _dir) = new_store();
    let first = store
        .upsert_run(run("opencode:mac:ses1", "orchestrator", 1000, 0.5))
        .unwrap();
    assert_eq!(first["run_uid"], "opencode:mac:ses1");
    assert_eq!(first["cost_usd"], 0.5);
    // Same run_uid updates in place.
    let mut second = run("opencode:mac:ses1", "orchestrator", 1000, 0.75);
    second.tool_calls = Some(7);
    let updated = store.upsert_run(second).unwrap();
    assert_eq!(updated["cost_usd"], 0.75);
    assert_eq!(updated["tool_calls"], 7);
    let all = store.list_runs(None, None, None, None, None).unwrap();
    assert_eq!(all["count"], 1);

    store
        .upsert_run(run("opencode:mac:ses2", "reviewer", 2000, 0.25))
        .unwrap();
    let reviewer = store
        .list_runs(Some("reviewer"), None, None, None, None)
        .unwrap();
    assert_eq!(reviewer["count"], 1);
    assert_eq!(reviewer["runs"][0]["run_uid"], "opencode:mac:ses2");
    let recent = store.list_runs(None, None, Some(1500), None, None).unwrap();
    assert_eq!(recent["count"], 1);
    let harness = store
        .list_runs(None, Some("opencode"), None, None, Some(1))
        .unwrap();
    assert_eq!(harness["count"], 1);
}

#[test]
fn cost_aggregates_totals_and_by_actor() {
    let (store, _dir) = new_store();
    store
        .upsert_run(run("opencode:mac:a1", "orchestrator", 1000, 0.5))
        .unwrap();
    store
        .upsert_run(run("opencode:mac:a2", "orchestrator", 1100, 0.5))
        .unwrap();
    store
        .upsert_run(run("opencode:mac:b1", "reviewer", 1200, 0.25))
        .unwrap();
    let cost = store.cost(None, None).unwrap();
    assert_eq!(cost["runs"], 3);
    assert_eq!(cost["tokens_in"], 300);
    assert_eq!(cost["tokens_out"], 60);
    assert!((cost["cost_usd"].as_f64().unwrap() - 1.25).abs() < 1e-9);
    let by_actor = cost["by_actor"].as_array().unwrap();
    assert_eq!(by_actor[0]["actor"], "orchestrator");
    assert_eq!(by_actor[0]["runs"], 2);
    let filtered = store.cost(Some(1150), None).unwrap();
    assert_eq!(filtered["runs"], 1);
    let actor = store.cost(None, Some("reviewer")).unwrap();
    assert_eq!(actor["runs"], 1);
}

#[test]
fn change_upsert_derives_uid_and_lists() {
    let (store, _dir) = new_store();
    let input = ChangeInput {
        change_uid: None,
        kind: "commit".into(),
        repo: Some("agent-infra".into()),
        ref_: None,
        sha: Some("abc123".into()),
        actor: Some("Niels".into()),
        is_ai: Some(true),
        title: Some("do a thing".into()),
        summary: Some("body".into()),
        url: None,
        at: Some(500),
        meta: Some(json!({"files": ["backend/app/services/seed.py", "README.md"], "ai": true})),
    };
    let created = store.upsert_change(input.clone()).unwrap();
    assert_eq!(created["change_uid"], "commit:agent-infra:abc123");
    // Re-upsert same sha: no duplicate.
    let again = store.upsert_change(input).unwrap();
    assert_eq!(again["id"], created["id"]);
    assert_eq!(
        store.list_changes(None, None, None, None).unwrap()["count"],
        1
    );

    let note = ChangeInput {
        kind: "note".into(),
        repo: Some("agent-infra".into()),
        at: Some(600),
        meta: Some(json!({"files": []})),
        ..Default::default()
    };
    store.upsert_change(note).unwrap();
    assert_eq!(
        store.list_changes(None, None, None, None).unwrap()["count"],
        2
    );
    assert_eq!(
        store
            .list_changes(Some("agent-infra"), None, Some("commit"), None)
            .unwrap()["count"],
        1
    );
    assert_eq!(
        store.list_changes(None, Some(550), None, None).unwrap()["count"],
        1
    );

    // Bad kind and oversized meta are rejected.
    assert!(store
        .upsert_change(ChangeInput {
            kind: "nope".into(),
            ..Default::default()
        })
        .is_err());
    assert!(store
        .upsert_change(ChangeInput {
            kind: "note".into(),
            meta: Some(json!({"big": "x".repeat(20_000)})),
            ..Default::default()
        })
        .is_err());
    // Multi-line commit bodies are accepted; terminal control characters are not.
    let multiline = store
        .upsert_change(ChangeInput {
            kind: "commit".into(),
            repo: Some("agent-infra".into()),
            sha: Some("multi".into()),
            summary: Some("line one\n\nline two\tindented".into()),
            at: Some(700),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(multiline["summary"], "line one\n\nline two\tindented");
    assert!(store
        .upsert_change(ChangeInput {
            kind: "note".into(),
            title: Some("bad \u{1b}[31mansi".into()),
            ..Default::default()
        })
        .is_err());
    // Length limits count characters, not bytes: 4000 multi-byte chars fit.
    assert!(store
        .upsert_change(ChangeInput {
            kind: "note".into(),
            summary: Some("\u{e9}".repeat(4000)),
            ..Default::default()
        })
        .is_ok());
    assert!(store
        .upsert_change(ChangeInput {
            kind: "note".into(),
            summary: Some("\u{e9}".repeat(4001)),
            ..Default::default()
        })
        .is_err());
}

#[test]
fn who_touched_matches_files_prefix_and_substring() {
    let (store, _dir) = new_store();
    store
        .upsert_change(ChangeInput {
            kind: "commit".into(),
            repo: Some("MyACE".into()),
            sha: Some("s1".into()),
            actor: Some("Niels".into()),
            title: Some("fix seed".into()),
            at: Some(100),
            meta: Some(json!({"files": ["backend/app/services/seed.py", "README.md"]})),
            ..Default::default()
        })
        .unwrap();
    let prefix = store.who_touched("backend/app", None).unwrap();
    assert_eq!(prefix["count"], 1);
    assert_eq!(prefix["changes"][0]["sha"], "s1");
    let substring = store.who_touched("seed.py", None).unwrap();
    assert_eq!(substring["count"], 1);
    let none = store.who_touched("frontend/", None).unwrap();
    assert_eq!(none["count"], 0);
    assert!(store.who_touched("", None).is_err());
}

#[test]
fn timeline_merges_runs_and_changes() {
    let (store, _dir) = new_store();
    store
        .upsert_run(run("opencode:mac:t1", "orchestrator", 100, 0.1))
        .unwrap();
    store
        .upsert_change(ChangeInput {
            kind: "deploy".into(),
            repo: Some("agent-infra".into()),
            title: Some("deploy".into()),
            at: Some(200),
            ..Default::default()
        })
        .unwrap();
    let timeline = store.timeline(None, None).unwrap();
    assert_eq!(timeline["count"], 2);
    assert_eq!(timeline["items"][0]["type"], "change");
    assert_eq!(timeline["items"][1]["type"], "run");
    let limited = store.timeline(None, Some(1)).unwrap();
    assert_eq!(limited["count"], 1);
}
