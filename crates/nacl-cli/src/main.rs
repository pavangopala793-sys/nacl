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

        Commands::Plan => run_plan().await,
        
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

async fn run_plan() -> Result<(), String> {
    println!("{}", "=> Compiling Deterministic Execution Plan...".cyan().bold());

    // 1. Read the declarative target state
    let schema_content = fs::read_to_string("schema.infra")
        .map_err(|e| format!("Failed to read schema.infra: {e}"))?;

    // 2. Initialize the stateless compiler
    let engine = NaclEngine::default();

    // 3. Compute the topological diff (Target State - Current State)
    match engine.plan(&schema_content).await {
        Ok(plan) => {
            println!("\nNacl will perform the following actions:\n");
            // Renders the AST changes (e.g., + CREATE, ~ MODIFY, - DROP)
            println!("{}", plan.render_diff());
            println!("\n{}", "To safely execute this plan, run `nacl apply`".dimmed());
            Ok(())
        }
        Err(e) => Err(format!("AST Compilation failed: {e}")),
    }
}

async fn run_apply(dsn: String, headless: bool) -> Result<(), String> {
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
    }

    println!("{}", "=> Acquiring execution lock on target database...".cyan().bold());

    // 1. Establish the bounded connection pool via the Storage Abstraction Layer
    let executor =
        PostgresExecutor::new(&dsn, 10).map_err(|e| format!("Pool Initialization Error: {e}"))?;

    // 2. Read schema and generate execution plan
    let schema_content = fs::read_to_string("schema.infra")
        .map_err(|e| format!("Failed to read schema.infra: {e}"))?;

    let engine = NaclEngine::default();
    let plan =
        engine.plan(&schema_content).await.map_err(|e| format!("AST Compilation failed: {e}"))?;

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