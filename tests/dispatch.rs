//! MCP dispatch integration tests for blackbox.

use agent_infra_kit::sqlite::Db;
use blackbox::server::BlackboxServer;
use blackbox::store::{RunInput, Store};
use rmcp::model::CallToolResult;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::sync::Arc;

fn server() -> (BlackboxServer, Arc<Store>, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Db::open(dir.path().join("blackbox.db")).expect("open db");
    let store = Arc::new(Store::new(db).expect("store"));
    (BlackboxServer::new(store.clone()), store, dir)
}

fn as_args(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

fn structured(result: CallToolResult) -> Value {
    result
        .structured_content
        .unwrap_or_else(|| json!({"error": "no structured content"}))
}

#[test]
fn tool_defs_cover_the_public_surface() {
    let names: BTreeSet<String> = BlackboxServer::tool_defs()
        .iter()
        .map(|t| t.name.to_string())
        .collect();
    let expected: BTreeSet<String> = [
        "help",
        "runs",
        "changes",
        "cost",
        "who_touched",
        "timeline",
        "record_change",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(names, expected);
}

fn description(name: &str) -> String {
    BlackboxServer::tool_defs()
        .iter()
        .find(|t| t.name == name)
        .and_then(|t| t.description.as_deref())
        .unwrap_or("")
        .to_string()
}

#[test]
fn usage_contract_triggers_are_in_instructions_and_tool_descriptions() {
    use rmcp::ServerHandler;

    let instructions = server().0.get_info().instructions.unwrap_or_default();
    assert!(
        instructions.contains("supply the signals"),
        "{instructions}"
    );
    assert!(instructions.contains("record_change"), "{instructions}");
    assert!(instructions.contains("every 15 min"), "{instructions}");
    assert!(instructions.contains("before asking"), "{instructions}");

    let record = description("record_change");
    assert!(record.contains("AFTER opening"), "{record}");
    assert!(record.contains("is_ai=true"), "{record}");
    assert!(record.contains("no secrets"), "{record}");
    assert!(record.contains("Idempotent by change_uid"), "{record}");

    assert!(description("runs").contains("before asking what ran"));
    assert!(description("changes").contains("before asking what changed"));
    assert!(description("cost").contains("before asking what it cost"));
    assert!(description("who_touched").contains("who touched a path"));
    assert!(description("timeline").contains("before asking what happened"));
}

#[test]
fn help_text_has_when_to_use_section() {
    let help = blackbox::server::HELP;
    assert!(help.contains("## When to use"), "{help}");
    assert!(
        help.contains("record_change(kind=pr|ci|deploy|note"),
        "{help}"
    );
    assert!(help.contains("is_ai=true"), "{help}");
    assert!(help.contains("never put secrets"), "{help}");
    assert!(help.contains("every 15 min"), "{help}");
    assert!(help.contains("who_touched"), "{help}");
}

#[tokio::test]
async fn dispatch_record_query_cost_and_timeline() {
    let (server, store, _dir) = server();
    let help = structured(server.dispatch("help", &as_args(json!({}))).await);
    assert!(help["help"].as_str().unwrap_or("").contains("blackbox"));

    // Seed one run directly through the store.
    store
        .upsert_run(RunInput {
            run_uid: "opencode:mac:ses1".into(),
            actor: Some("orchestrator".into()),
            harness: Some("opencode".into()),
            started_at: Some(1000),
            tokens_in: Some(500),
            tokens_out: Some(50),
            cost_usd: Some(0.2),
            summary: Some("session one".into()),
            ..Default::default()
        })
        .unwrap();

    let recorded = structured(
        server
            .dispatch(
                "record_change",
                &as_args(json!({"kind": "commit", "repo": "agent-infra", "sha": "abc", "title": "do thing", "at": 2000, "is_ai": true, "meta": {"files": ["src/lib.rs"]}})),
            )
            .await,
    );
    assert_eq!(recorded["change_uid"], "commit:agent-infra:abc");

    let runs = structured(server.dispatch("runs", &as_args(json!({}))).await);
    assert_eq!(runs["count"], 1);
    assert_eq!(runs["runs"][0]["run_uid"], "opencode:mac:ses1");

    let changes = structured(
        server
            .dispatch("changes", &as_args(json!({"kind": "commit"})))
            .await,
    );
    assert_eq!(changes["count"], 1);

    let cost = structured(server.dispatch("cost", &as_args(json!({}))).await);
    assert_eq!(cost["runs"], 1);
    assert_eq!(cost["tokens_in"], 500);

    let touched = structured(
        server
            .dispatch("who_touched", &as_args(json!({"path": "src/lib.rs"})))
            .await,
    );
    assert_eq!(touched["count"], 1);

    let timeline = structured(server.dispatch("timeline", &as_args(json!({}))).await);
    assert_eq!(timeline["count"], 2);
    assert_eq!(timeline["items"][0]["type"], "change");

    // Errors are structured.
    let bad_kind = structured(
        server
            .dispatch("record_change", &as_args(json!({"kind": "nope"})))
            .await,
    );
    assert!(bad_kind["error"].as_str().unwrap_or("").contains("kind"));
    let unknown = server.dispatch("nope", &as_args(json!({}))).await;
    assert_eq!(unknown.is_error, Some(true));
}
