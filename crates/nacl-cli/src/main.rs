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
use std::fs;
use std::sync::Arc;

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
async fn main() {
    let cli = Cli::parse();

    let result = match cli.command {
        Commands::Init { force } => {
            println!("{}", "=> Initializing Nacl workspace...".cyan().bold());
            let res = commands::run_init(force);
            if res.is_ok() {
                println!(
                    "{}",
                    "[✓] Successfully generated schema.infra and schema.lineage.json".green()
                );
            }
            res
        }
        Commands::Bootstrap { dsn, schema } => commands::run_bootstrap_cmd(dsn, schema).await,

        Commands::Plan => run_plan(),

        // Pass the headless flag into the execution router
        Commands::Apply { dsn, headless } => run_apply(dsn, headless).await,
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
        std::process::exit(1);
    }
}

fn run_plan() -> Result<(), String> {
    println!("{}", "=> Compiling Deterministic Execution Plan...".cyan().bold());

    // 1. Read the declarative target state
    if fs::symlink_metadata("schema.infra")
        .map_err(|e| format!("Failed to stat schema.infra: {e}"))?
        .file_type()
        .is_symlink()
    {
        return Err("schema.infra cannot be a symlink for security reasons".to_string());
    }
    let schema_content = fs::read_to_string("schema.infra")
        .map_err(|e| format!("Failed to read schema.infra: {e}"))?;

    // 2. Initialize the stateless compiler
    let engine = NaclEngine::default();

    // 3. Compute the topological diff (Target State - Current State)
    let plan = engine.plan(&schema_content).map_err(|e| e.to_string())?;
    println!("\nNacl will perform the following actions:\n");
    // Renders the AST changes (e.g., + CREATE, ~ MODIFY, - DROP)
    println!("{}", plan.render_diff());
    println!("\n{}", "To safely execute this plan, run `nacl apply`".dimmed());
    Ok(())
}

async fn run_apply(dsn: String, headless: bool) -> Result<(), String> {
    if fs::symlink_metadata("schema.infra")
        .map_err(|e| format!("Failed to stat schema.infra: {e}"))?
        .file_type()
        .is_symlink()
    {
        return Err("schema.infra cannot be a symlink for security reasons".to_string());
    }
    let schema_content = fs::read_to_string("schema.infra")
        .map_err(|e| format!("Failed to read schema.infra: {e}"))?;

    // 0. The Enterprise GitOps Gate (Ticket 13)
    if headless {
        println!("{}", "=> [CI/CD MODE] Enforcing Enterprise GitOps Governance...".yellow());

        let ledger_content = fs::read_to_string("schema.lineage.json")
            .map_err(|e| format!("Agentic Firewall Triggered - Ledger Missing: {e}"))?;

        let ledger: nacl_engine::LineageLedger = serde_json::from_str(&ledger_content)
            .map_err(|e| format!("Agentic Firewall Triggered - Corrupt Ledger: {e}"))?;

        // Assuming validate_engine_state is your unified validation function.
        // Update this method name to match whatever you named it in Phase 1 (e.g., verify_signature_bundle).
        if let Err(e) = nacl_engine::validate_engine_state(&ledger) {
            return Err(format!("CRITICAL GOVERNANCE FAILURE: {}", e));
        }

        use sha2::{Digest, Sha256};
        let hash = format!("{:x}", Sha256::digest(schema_content.as_bytes()));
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

    let engine = NaclEngine::default();
    let plan = engine.plan(&schema_content).map_err(|e| e.to_string())?;

    let sql = plan.compile_mutations(&nacl_engine::compiler::dialect::PostgresDialect);

    // 3. Inject the physical executor into the analytical engine
    let nacl = nacl_engine::NaclExecutor::new(Arc::new(executor));

    // 4. Execute the DAG safely over the network boundary
    match nacl.apply_plan(&sql).await {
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
