use agent_infra_kit::sqlite::Db;
use anyhow::{anyhow, bail, Result};
use blackbox::app::{build_router, build_state};
use blackbox::config::Config;
use blackbox::store::{ChangeInput, RunInput, Store};
use blackbox::sync;
use clap::{Parser, Subcommand};
use std::sync::Arc;

#[derive(Parser)]
#[command(
    name = "blackbox",
    version,
    about = "Agent run & change ledger — what agents did, changed, cost"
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
    /// Push OpenCode sessions from a local OpenCode SQLite DB as run records.
    SyncOpencode {
        /// OpenCode data directory containing opencode.db.
        #[arg(long)]
        data_dir: Option<String>,
        /// Explicit path to opencode.db (wins over --data-dir).
        #[arg(long)]
        db: Option<String>,
        /// Host label recorded on the runs (e.g. mac, workstation).
        #[arg(long, default_value = "unknown")]
        host: String,
        /// Only sessions started at/after this epoch second.
        #[arg(long)]
        since: Option<i64>,
        #[arg(long)]
        base_url: Option<String>,
        /// Print payloads to stdout instead of posting.
        #[arg(long)]
        dry_run: bool,
    },
    /// Push git commits from a repo as change records.
    SyncGit {
        /// Path to the git repository.
        repo: String,
        /// Override repo name (default: origin remote name or folder name).
        #[arg(long)]
        repo_name: Option<String>,
        /// Only commits at/after this epoch second.
        #[arg(long)]
        since: Option<i64>,
        /// Max commits to read.
        #[arg(long, default_value_t = 200)]
        limit: usize,
        #[arg(long)]
        base_url: Option<String>,
        /// Print payloads to stdout instead of posting.
        #[arg(long)]
        dry_run: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    agent_infra_kit::cli::init_logging("blackbox=info,tower_http=warn");
    let cli = Cli::parse();
    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(Config::from_env()?).await,
        Command::Healthcheck => {
            let port = agent_infra_kit::cli::port(8793);
            agent_infra_kit::cli::healthcheck(port)
        }
        Command::Version => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::SyncOpencode {
            data_dir,
            db,
            host,
            since,
            base_url,
            dry_run,
        } => {
            let db_file = if let Some(db) = db {
                db
            } else if let Some(dir) = data_dir {
                format!("{}/opencode.db", dir.trim_end_matches('/'))
            } else {
                format!(
                    "{}/.local/share/opencode/opencode.db",
                    std::env::var("HOME").unwrap_or_else(|_| ".".to_string())
                )
            };
            let runs = sync::opencode_runs(&db_file, &host, since)?;
            eprintln!("read {} runs from {db_file} (host {host})", runs.len());
            sync_runs(&runs, dry_run, &base(base_url))
        }
        Command::SyncGit {
            repo,
            repo_name,
            since,
            limit,
            base_url,
            dry_run,
        } => {
            let commits = sync::git_log(&repo, limit, since)?;
            let name = repo_name.unwrap_or_else(|| sync::default_repo_name(&repo));
            let changes: Vec<ChangeInput> = commits
                .iter()
                .map(|c| sync::commit_to_change(&name, c))
                .collect();
            eprintln!("read {} commits from {repo} (repo {name})", changes.len());
            sync_changes(&changes, dry_run, &base(base_url))
        }
    }
}

fn base(flag: Option<String>) -> String {
    flag.or_else(|| std::env::var("BLACKBOX_BASE_URL").ok())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("http://127.0.0.1:{}", agent_infra_kit::cli::port(8793)))
}

fn cli_token() -> Result<String> {
    if let Ok(token) = agent_infra_kit::token::load_token() {
        return Ok(token);
    }
    if let Ok(token) = std::env::var("BLACKBOX_MCP_TOKEN") {
        let token = token.trim().to_string();
        if token.len() >= agent_infra_kit::token::MIN_TOKEN_LEN {
            return Ok(token);
        }
    }
    Err(anyhow!(
        "no token: set MCP_TOKEN/MCP_TOKEN_FILE or BLACKBOX_MCP_TOKEN"
    ))
}

fn sync_runs(runs: &[RunInput], dry_run: bool, base_url: &str) -> Result<()> {
    if dry_run {
        for run in runs {
            println!("{}", serde_json::to_string(&sync::run_payload(run))?);
        }
        return Ok(());
    }
    let token = cli_token()?;
    let mut ok = 0usize;
    let mut failed = 0usize;
    for run in runs {
        let payload = sync::run_payload(run);
        match agent_infra_kit::simple_http::request(
            "POST",
            &format!("{base_url}/v1/runs"),
            Some(&token),
            Some(&payload),
        ) {
            Ok(resp) if (200..300).contains(&resp.status) => ok += 1,
            Ok(resp) => {
                failed += 1;
                eprintln!(
                    "fail {}: {}",
                    run.run_uid,
                    resp.text.chars().take(200).collect::<String>()
                );
            }
            Err(err) => {
                failed += 1;
                eprintln!("fail {}: {err}", run.run_uid);
            }
        }
    }
    println!("synced {ok} runs, {failed} failed");
    if failed > 0 {
        bail!("{failed} run(s) failed to sync");
    }
    Ok(())
}

fn sync_changes(changes: &[ChangeInput], dry_run: bool, base_url: &str) -> Result<()> {
    if dry_run {
        for change in changes {
            println!("{}", serde_json::to_string(&sync::change_payload(change))?);
        }
        return Ok(());
    }
    let token = cli_token()?;
    let mut ok = 0usize;
    let mut failed = 0usize;
    for change in changes {
        let payload = sync::change_payload(change);
        let label = change
            .sha
            .as_deref()
            .map(|s| s.chars().take(12).collect::<String>())
            .unwrap_or_else(|| change.kind.clone());
        match agent_infra_kit::simple_http::request(
            "POST",
            &format!("{base_url}/v1/changes"),
            Some(&token),
            Some(&payload),
        ) {
            Ok(resp) if (200..300).contains(&resp.status) => ok += 1,
            Ok(resp) => {
                failed += 1;
                eprintln!(
                    "fail {label}: {}",
                    resp.text.chars().take(200).collect::<String>()
                );
            }
            Err(err) => {
                failed += 1;
                eprintln!("fail {label}: {err}");
            }
        }
    }
    println!("synced {ok} changes, {failed} failed");
    if failed > 0 {
        bail!("{failed} change(s) failed to sync");
    }
    Ok(())
}

async fn serve(cfg: Config) -> Result<()> {
    let db = Db::open(&cfg.db_path)?;
    let store = Arc::new(Store::new(db)?);
    let state = build_state(store, cfg.token.clone(), &cfg.public_base_url);
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
    tracing::info!(bind = %cfg.bind, db = %cfg.db_path, "blackbox listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(agent_infra_kit::http::shutdown_signal())
        .await?;
    Ok(())
}
