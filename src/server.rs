//! MCP server implementation for blackbox (rmcp `ServerHandler` + tool dispatch).

use crate::store::{ChangeInput, Store};
use agent_infra_kit::args::{self, Args};
use agent_infra_kit::mcp::{err_json, ok_json, schema, tool};
use rmcp::model::*;
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData, ServerHandler};
use serde_json::{json, Value};
use std::sync::Arc;

pub const HELP: &str = r#"# blackbox — agent run & change ledger

The durable record of what agents did, changed and cost.

## Tools
- `runs(actor?, harness?, since?, status?, limit?)` — agent runs (OpenCode sessions etc.),
  newest first. `since` = epoch seconds; limit default 100 (cap 500).
- `changes(repo?, since?, kind?, limit?)` — commits/PRs/CI/deploys/notes, newest first.
  Kinds: `commit`, `pr`, `ci`, `deploy`, `note`.
- `cost(since?, actor?)` — totals: runs, tokens_in, tokens_out, cost_usd, plus a per-actor breakdown.
- `who_touched(path, since?)` — commits whose recorded files match `path`.
- `timeline(since?, limit?)` — merged runs + changes, newest first.
- `record_change(kind, repo?, ref?, sha?, actor?, is_ai?, title?, summary?, url?, at?, meta?, change_uid?)`
  — record a PR / CI result / deploy / note (idempotent by `change_uid` or kind+repo+sha).
- `help` — this guide.

## Ingest (HTTP)
- `POST /v1/runs`   {run_uid, actor?, host?, harness?, session_id?, model?, status?,
  started_at?, ended_at?, tokens_in?, tokens_out?, cost_usd?, tool_calls?, summary?, meta?}
- `POST /v1/changes` {kind, repo?, ref?, sha?, actor?, is_ai?, title?, summary?, url?, at?, meta?, change_uid?}

## CLI ingest
- `blackbox sync-git <repo> [--since <epoch>] [--limit N] [--dry-run]`
- `blackbox sync-opencode [--db <opencode.db>] [--host <label>] [--since <epoch>] [--dry-run]`

## Notes
- `GET /healthz` (open) · `POST /mcp` · `GET /openapi.json` · REST `/v1/runs|changes|cost|timeline|who-touched`.
- Runs are upserted by `run_uid`; changes by `change_uid` (or `<kind>:<repo>:<sha>`).
- Meta is ≤16 KB JSON. No secrets in summaries/meta.
"#;

#[derive(Clone)]
pub struct BlackboxServer {
    pub store: Arc<Store>,
}

impl BlackboxServer {
    pub fn new(store: Arc<Store>) -> Self {
        Self { store }
    }

    pub fn tool_defs() -> Vec<Tool> {
        vec![
            tool(
                "help",
                "Return the onboarding and usage guide for blackbox.",
                schema(json!({}), &[]),
            ),
            tool(
                "runs",
                "List agent runs newest first, filtered by actor, harness, since (epoch seconds) and status.",
                schema(
                    json!({
                        "actor": {"type": "string"},
                        "harness": {"type": "string", "description": "e.g. opencode"},
                        "since": {"type": "integer", "description": "Epoch seconds"},
                        "status": {"type": "string"},
                        "limit": {"type": "integer", "description": "Default 100, cap 500"}
                    }),
                    &[],
                ),
            ),
            tool(
                "changes",
                "List changes (commit, pr, ci, deploy, note) newest first, filtered by repo, since and kind.",
                schema(
                    json!({
                        "repo": {"type": "string"},
                        "since": {"type": "integer", "description": "Epoch seconds"},
                        "kind": {"type": "string", "enum": ["commit", "pr", "ci", "deploy", "note"]},
                        "limit": {"type": "integer", "description": "Default 100, cap 500"}
                    }),
                    &[],
                ),
            ),
            tool(
                "cost",
                "Cost/token summary across runs (totals + per-actor breakdown).",
                schema(json!({"since": {"type": "integer"}, "actor": {"type": "string"}}), &[]),
            ),
            tool(
                "who_touched",
                "Find commits whose recorded files match a path (exact, directory prefix, or substring).",
                schema(
                    json!({"path": {"type": "string"}, "since": {"type": "integer", "description": "Epoch seconds"}}),
                    &["path"],
                ),
            ),
            tool(
                "timeline",
                "Merged recent runs and changes, newest first.",
                schema(
                    json!({"since": {"type": "integer"}, "limit": {"type": "integer", "description": "Default 50, cap 200"}}),
                    &[],
                ),
            ),
            tool(
                "record_change",
                "Record a PR / CI result / deploy / note (idempotent by change_uid or kind+repo+sha).",
                schema(
                    json!({
                        "change_uid": {"type": "string"},
                        "kind": {"type": "string", "enum": ["commit", "pr", "ci", "deploy", "note"]},
                        "repo": {"type": "string"},
                        "ref": {"type": "string"},
                        "sha": {"type": "string"},
                        "actor": {"type": "string"},
                        "is_ai": {"type": "boolean"},
                        "title": {"type": "string"},
                        "summary": {"type": "string"},
                        "url": {"type": "string"},
                        "at": {"type": "integer", "description": "Epoch seconds (default now)"},
                        "meta": {"description": "JSON object (<=16 KB)"}
                    }),
                    &["kind"],
                ),
            ),
        ]
    }

    fn arg_err(e: String) -> anyhow::Error {
        anyhow::anyhow!(e)
    }

    pub async fn dispatch(&self, name: &str, args: &Args) -> CallToolResult {
        match self.dispatch_inner(name, args).await {
            Ok(value) => ok_json(value),
            Err(err) => err_json(err.to_string()),
        }
    }

    async fn dispatch_inner(&self, name: &str, args: &Args) -> anyhow::Result<Value> {
        match name {
            "help" => Ok(json!({"help": HELP})),
            "runs" => {
                let actor = args::opt_str(args, "actor").map_err(Self::arg_err)?;
                let harness = args::opt_str(args, "harness").map_err(Self::arg_err)?;
                let since = args::opt_u64(args, "since")
                    .map_err(Self::arg_err)?
                    .map(|v| v.min(i64::MAX as u64) as i64);
                let status = args::opt_str(args, "status").map_err(Self::arg_err)?;
                let limit = args::opt_u64(args, "limit").map_err(Self::arg_err)?;
                self.store.list_runs(
                    actor.as_deref(),
                    harness.as_deref(),
                    since,
                    status.as_deref(),
                    limit,
                )
            }
            "changes" => {
                let repo = args::opt_str(args, "repo").map_err(Self::arg_err)?;
                let since = args::opt_u64(args, "since")
                    .map_err(Self::arg_err)?
                    .map(|v| v.min(i64::MAX as u64) as i64);
                let kind = args::opt_str(args, "kind").map_err(Self::arg_err)?;
                let limit = args::opt_u64(args, "limit").map_err(Self::arg_err)?;
                self.store
                    .list_changes(repo.as_deref(), since, kind.as_deref(), limit)
            }
            "cost" => {
                let since = args::opt_u64(args, "since")
                    .map_err(Self::arg_err)?
                    .map(|v| v.min(i64::MAX as u64) as i64);
                let actor = args::opt_str(args, "actor").map_err(Self::arg_err)?;
                self.store.cost(since, actor.as_deref())
            }
            "who_touched" => {
                let path = args::require_str(args, "path").map_err(Self::arg_err)?;
                let since = args::opt_u64(args, "since")
                    .map_err(Self::arg_err)?
                    .map(|v| v.min(i64::MAX as u64) as i64);
                self.store.who_touched(&path, since)
            }
            "timeline" => {
                let since = args::opt_u64(args, "since")
                    .map_err(Self::arg_err)?
                    .map(|v| v.min(i64::MAX as u64) as i64);
                let limit = args::opt_u64(args, "limit").map_err(Self::arg_err)?;
                self.store.timeline(since, limit)
            }
            "record_change" => {
                let input = ChangeInput::from_args(args).map_err(Self::arg_err)?;
                self.store.upsert_change(input)
            }
            other => Err(anyhow::anyhow!("unknown tool: {other}")),
        }
    }
}

impl ServerHandler for BlackboxServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("blackbox", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Agent run & change ledger. Call `help` first. Use runs/changes/cost/who_touched/timeline/record_change.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(Self::tool_defs()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        let result = self.dispatch(&request.name, &args).await;
        Ok(result.into())
    }
}
