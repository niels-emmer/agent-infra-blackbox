//! HTTP + MCP router for blackbox: /healthz, /openapi.json, /mcp and /v1 REST.

use crate::server::BlackboxServer;
use crate::store::{ChangeInput, RunInput, Store};
use agent_infra_kit::http;
use agent_infra_kit::mcp::RequestAuth;
use agent_infra_kit::openapi::build_openapi;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{any, get};
use axum::{middleware, Router};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::StreamableHttpService;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Instant;
use tower::Service;
use tower_http::limit::RequestBodyLimitLayer;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<Store>,
    pub token: Arc<String>,
    pub started: Instant,
    pub openapi: Arc<Value>,
    pub mcp: StreamableHttpService<BlackboxServer, LocalSessionManager>,
}

pub fn build_state(store: Arc<Store>, token: String, public_base_url: &str) -> AppState {
    let server_store = store.clone();
    let mcp = StreamableHttpService::new(
        move || Ok(BlackboxServer::new(server_store.clone())),
        Arc::new(LocalSessionManager::default()),
        http::streamable_config(&[]),
    );
    let openapi = build_openapi(
        "blackbox",
        VERSION,
        "Agent run & change ledger. MCP (Streamable HTTP, JSON-RPC 2.0) at POST /mcp; everything except GET /healthz requires a bearer token. The x-mcp-tools extension lists the MCP tools and their JSON Schemas.",
        public_base_url,
        &BlackboxServer::tool_defs(),
        api_paths(),
    );
    AppState {
        store,
        token: Arc::new(token),
        started: Instant::now(),
        openapi: Arc::new(openapi),
        mcp,
    }
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/openapi.json", get(openapi_handler))
        .route("/", get(root))
        .route("/mcp", any(mcp_handler))
        .route("/v1/runs", get(list_runs).post(ingest_run))
        .route("/v1/changes", get(list_changes).post(ingest_change))
        .route("/v1/cost", get(cost_handler))
        .route("/v1/timeline", get(timeline_handler))
        .route("/v1/who-touched", get(who_touched_handler))
        .layer(RequestBodyLimitLayer::new(1024 * 1024))
        .layer(middleware::from_fn(http::security_headers))
        .with_state(state)
}

fn api_paths() -> Value {
    json!({
        "/v1/runs": {
            "get": {"summary": "List runs (query: actor, harness, since, status, limit)", "responses": {"200": {"description": "Runs"}}},
            "post": {"summary": "Upsert a run: {run_uid, actor?, host?, harness?, session_id?, model?, status?, started_at?, ended_at?, tokens_in?, tokens_out?, cost_usd?, tool_calls?, summary?, meta?}", "responses": {"200": {"description": "Run"}, "400": {"description": "Invalid request"}}}
        },
        "/v1/changes": {
            "get": {"summary": "List changes (query: repo, since, kind, limit)", "responses": {"200": {"description": "Changes"}}},
            "post": {"summary": "Upsert a change: {kind, repo?, ref?, sha?, actor?, is_ai?, title?, summary?, url?, at?, meta?, change_uid?}", "responses": {"200": {"description": "Change"}, "400": {"description": "Invalid request"}}}
        },
        "/v1/cost": {"get": {"summary": "Cost/token summary (query: since, actor)", "responses": {"200": {"description": "Summary"}}}},
        "/v1/timeline": {"get": {"summary": "Merged runs + changes (query: since, limit)", "responses": {"200": {"description": "Timeline"}}}},
        "/v1/who-touched": {"get": {"summary": "Commits whose files match path (query: path required, since)", "responses": {"200": {"description": "Matching commits"}}}}
    })
}

async fn healthz(State(st): State<AppState>) -> Json<Value> {
    Json(http::health_json(VERSION, st.started.elapsed()))
}

async fn openapi_handler(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    Json((*st.openapi).clone()).into_response()
}

async fn root(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    Json(json!({
        "service": "blackbox",
        "version": VERSION,
        "description": "Agent run & change ledger",
        "docs": "https://github.com/niels-emmer/agent-infra-blackbox/blob/main/API.md",
        "mcp": "/mcp",
        "openapi": "/openapi.json",
        "health": "/healthz"
    }))
    .into_response()
}

async fn mcp_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    mut req: axum::extract::Request,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    req.extensions_mut()
        .insert(RequestAuth("default".to_string()));
    let mut service = st.mcp.clone();
    match service.call(req).await {
        Ok(resp) => resp.into_response(),
        Err(err) => {
            tracing::error!(%err, "mcp service error");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "internal error"})),
            )
                .into_response()
        }
    }
}

fn json_or_error(result: anyhow::Result<Value>) -> Response {
    match result {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(err) => {
            tracing::debug!(%err, "request error");
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": err.to_string()})),
            )
                .into_response()
        }
    }
}

fn bad_request(message: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({"error": message}))).into_response()
}

#[derive(Deserialize)]
struct RunsQuery {
    actor: Option<String>,
    harness: Option<String>,
    since: Option<i64>,
    status: Option<String>,
    limit: Option<u64>,
}

async fn list_runs(
    State(st): State<AppState>,
    Query(q): Query<RunsQuery>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    json_or_error(st.store.list_runs(
        q.actor.as_deref(),
        q.harness.as_deref(),
        q.since,
        q.status.as_deref(),
        q.limit,
    ))
}

async fn ingest_run(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    let Some(args) = body.as_object() else {
        return bad_request("request body must be a JSON object");
    };
    let input = match RunInput::from_args(args) {
        Ok(i) => i,
        Err(e) => return bad_request(&e),
    };
    json_or_error(st.store.upsert_run(input))
}

#[derive(Deserialize)]
struct ChangesQuery {
    repo: Option<String>,
    since: Option<i64>,
    kind: Option<String>,
    limit: Option<u64>,
}

async fn list_changes(
    State(st): State<AppState>,
    Query(q): Query<ChangesQuery>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    json_or_error(
        st.store
            .list_changes(q.repo.as_deref(), q.since, q.kind.as_deref(), q.limit),
    )
}

async fn ingest_change(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    let Some(args) = body.as_object() else {
        return bad_request("request body must be a JSON object");
    };
    let input = match ChangeInput::from_args(args) {
        Ok(i) => i,
        Err(e) => return bad_request(&e),
    };
    json_or_error(st.store.upsert_change(input))
}

#[derive(Deserialize)]
struct CostQuery {
    since: Option<i64>,
    actor: Option<String>,
}

async fn cost_handler(
    State(st): State<AppState>,
    Query(q): Query<CostQuery>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    json_or_error(st.store.cost(q.since, q.actor.as_deref()))
}

#[derive(Deserialize)]
struct TimelineQuery {
    since: Option<i64>,
    limit: Option<u64>,
}

async fn timeline_handler(
    State(st): State<AppState>,
    Query(q): Query<TimelineQuery>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    json_or_error(st.store.timeline(q.since, q.limit))
}

#[derive(Deserialize)]
struct WhoTouchedQuery {
    path: Option<String>,
    since: Option<i64>,
}

async fn who_touched_handler(
    State(st): State<AppState>,
    Query(q): Query<WhoTouchedQuery>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    let Some(path) = q.path else {
        return bad_request("path is required");
    };
    json_or_error(st.store.who_touched(&path, q.since))
}
