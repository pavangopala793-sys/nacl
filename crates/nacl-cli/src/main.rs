#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![deny(clippy::pedantic)]
// TODO: Phase out allowed pedantic lints progressively
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    clippy::manual_string_new,
    clippy::redundant_closure_for_method_calls,
    clippy::format_push_string,
    clippy::too_many_lines,
    clippy::needless_raw_string_hashes,
    clippy::needless_pass_by_value,
    clippy::items_after_statements
)]

mod bootstrap;
pub mod commands;
pub mod lock;
pub mod pool;

use clap::{Parser, Subcommand};
use colored::Colorize;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

// Injecting the core architectural boundaries
use crate::pool::PostgresExecutor;
use nacl_engine::NaclEngine;

#[derive(Parser)]
#[command(name = "nacl")]
#[command(about = "Nacl Bootstrap CLI", version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Generates the empty workspace skeleton files (schema.infra, schema.lineage.json)
    Init {
        /// Force overwrite of existing files
        #[arg(long, short)]
        force: bool,
    },
    /// Connects to the database and generates baseline state
    Bootstrap {
        /// PostgreSQL DSN connection URL
        #[arg(long)]
        dsn: Option<String>,

        /// PostgreSQL Schema name to introspect (defaults to "public")
        #[arg(long, short)]
        schema: Option<String>,
    },
    /// Compiles schema.infra and displays a safe, color-coded execution plan
    Plan,

    /// Executes the verified plan against the target database
    Apply {
        /// Target database connection string (Defaults to DATABASE_URL env var)
        #[arg(short, long, env = "DATABASE_URL")]
        dsn: String,

        /// Disables TTY prompts and strictly enforces GitOps Multi-Sig rules (For CI/CD)
        #[arg(long)]
        headless: bool,
    },
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let cancel_token = CancellationToken::new();
    let cloned_token = cancel_token.clone();

    tokio::spawn(async move {
        #[cfg(unix)]
        let mut sigterm =
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(s) => Some(s),
                Err(e) => {
                    eprintln!("[!] Failed to bind SIGTERM listener: {}", e);
                    None
                }
            };

        #[cfg(unix)]
        let sigterm_future = async {
            if let Some(ref mut s) = sigterm {
                s.recv().await;
            } else {
                std::future::pending::<()>().await;
            }
        };

        #[cfg(not(unix))]
        let sigterm_future = std::future::pending::<()>();

        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            () = sigterm_future => {}
        }
        eprintln!("\n[!] Caught SIGINT/SIGTERM. Terminating gracefully and dropping locks...");
        cloned_token.cancel();
    });

    // 1. Load .env if present before parsing arguments
    dotenvy::dotenv().ok();

    let cli = Cli::parse();

    let execution_future = async {
        match cli.command {
            Commands::Init { force } => {
                println!("{}", "=> Initializing Nacl workspace...".cyan().bold());
                let res = commands::run_init(force).await;
                if res.is_ok() {
                    println!(
                        "{}",
                        "[✓] Successfully generated schema.infra and schema.lineage.json".green()
                    );
                }
                res
            }
            Commands::Bootstrap { dsn, schema } => commands::run_bootstrap_cmd(dsn, schema).await,

            Commands::Plan => run_plan().await,

            // Pass the headless flag into the execution router
            Commands::Apply { dsn, headless } => run_apply(dsn, headless).await,
        }
    };

    let result = tokio::select! {
        res = execution_future => res,
        () = cancel_token.cancelled() => {
            Err("Aborted by signal".to_string())
        }
    };

    if let Err(e) = result {
        if e.starts_with("Error:") {
            eprintln!(
                "{} Error: {}",
                "[!]".red().bold(),
                e.trim_start_matches("Error:").trim_start()
            );
        } else {
            eprintln!("{} Error: {}", "[!]".red().bold(), e);
        }
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}

fn print_telemetry(plan: &nacl_engine::compiler::plan::ExecutionPlan) {
    if let Some(telemetry) = &plan.telemetry_json {
        eprintln!("{telemetry}");
    }
}

async fn run_plan() -> Result<(), String> {
    println!("{}", "=> Compiling Deterministic Execution Plan...".cyan().bold());

    // 1. Read the declarative target state
    let schema_content = tokio::task::spawn_blocking(|| {
        nacl_engine::read_bounded_no_symlink(std::path::Path::new("schema.infra"))
    })
    .await
    .map_err(|e| format!("Task failed: {}", e))?
    .map_err(|e| format!("Failed to read schema.infra: {}", e))?;

    // 2. Initialize the stateless compiler
    let plan = tokio::task::spawn_blocking(move || {
        let engine = NaclEngine::default();
        engine.plan(&schema_content, "CLI-PLAN", "local", "N/A")
    })
    .await
    .map_err(|e| format!("Task failed: {}", e))?
    .map_err(|e| e.to_string())?;

    print_telemetry(&plan);

    println!("\nNacl will perform the following actions:\n");
    // Renders the AST changes (e.g., + CREATE, ~ MODIFY, - DROP)
    println!("{}", plan.render_diff());
    println!("\n{}", "To safely execute this plan, run `nacl apply`".dimmed());
    Ok(())
}

async fn run_apply(dsn: String, headless: bool) -> Result<(), String> {
    let schema_content = tokio::task::spawn_blocking(|| {
        nacl_engine::read_bounded_no_symlink(std::path::Path::new("schema.infra"))
    })
    .await
    .map_err(|e| format!("Task failed: {}", e))?
    .map_err(|e| format!("Failed to read schema.infra: {}", e))?;

    // 0. The Enterprise GitOps Gate (Ticket 13)
    if headless {
        println!("{}", "=> [CI/CD MODE] Enforcing Enterprise GitOps Governance...".yellow());

        use nacl_engine::LineageLedger;
        use nacl_engine::LineageOrchestrator;
        let ledger = tokio::task::spawn_blocking(|| {
            LineageLedger::load_ledger(std::path::Path::new("schema.lineage.json"))
        })
        .await
        .map_err(|e| format!("Task failed: {}", e))?
        .map_err(|e| format!("Agentic Firewall Triggered - Corrupt Ledger: {e}"))?;

        if let Err(e) = nacl_engine::validate_engine_state(&ledger) {
            return Err(format!("CRITICAL GOVERNANCE FAILURE: {}", e));
        }

        let hash = LineageLedger::hash_schema(&schema_content);
        let epoch = ledger.epochs.last().ok_or("CRITICAL GOVERNANCE FAILURE: Ledger is empty")?;
        if epoch.schema_hash != hash {
            return Err("CRITICAL GOVERNANCE FAILURE: schema.infra has been modified and does not match the signed ledger schema_hash".to_string());
        }
    }

    println!("{}", "=> Acquiring execution lock on target database...".cyan().bold());

    // 1. Establish the bounded connection pool via the Storage Abstraction Layer
    let executor =
        PostgresExecutor::new(&dsn, 10).map_err(|e| format!("Pool Initialization Error: {e}"))?;

    // 1.5 Acquire Global State Lock
    let _lock = match lock::acquire_state_lock(executor.get_pool(), 900).await {
        Ok(lock::LockStatus::Acquired(client_box)) => client_box,
        Ok(lock::LockStatus::Timeout) => {
            return Err(
                "LockAcquisitionTimeout: Target database is heavily locked. Aborting.".to_string()
            )
        }
        Err(e) => return Err(format!("Failed to acquire state lock: {}", e)),
    };

    // 2. Read schema and generate execution plan

    let (plan, sql) = tokio::task::spawn_blocking(move || {
        let engine = NaclEngine::default();
        let plan_res = engine.plan(&schema_content, "CLI-APPLY", "local", "N/A");
        match plan_res {
            Ok(p) => {
                let s = p.compile_mutations(&nacl_engine::compiler::dialect::PostgresDialect);
                Ok((p, s))
            }
            Err(e) => Err(e),
        }
    })
    .await
    .map_err(|e| format!("Task failed: {}", e))?
    .map_err(|e| e.to_string())?;

    print_telemetry(&plan);

    println!("{}", sql.dimmed());

    // 3. Inject the physical executor into the analytical engine
    let nacl = nacl_engine::NaclExecutor::new(Arc::new(executor));

    // 4. Execute the DAG safely over the network boundary
    let claims = nacl_sal::auth::JwtClaims {
        sub: "local_cli".into(),
        tenant_id: "local_cli".into(),
        roles: vec!["ROLE_SRE".to_string()],
        exp: 0,
        nbf: 0,
        iss: "local".into(),
        aud: "local".into(),
    };
    let token = nacl_sal::auth::SreAdminToken::verify_and_mint(&claims)
        .ok_or("Failed to mint cli token")?;
    match nacl.apply_plan("local_cli", &sql, token).await {
        Ok(()) => {
            println!(
                "{}",
                "[✓] Agentic Firewall passed. Migrations executed safely.".green().bold()
            );
            Ok(())
        }
        Err(e) => Err(format!("Execution Blocked: {e}")),
    }
}
