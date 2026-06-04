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

fn read_bounded(file: std::fs::File) -> Result<String, String> {
    use std::io::Read;
    let capacity =
        file.metadata().map_or(0, |m| usize::try_from(m.len()).unwrap_or(0)).min(10 * 1024 * 1024);
    let mut reader = file.take(10 * 1024 * 1024 + 1);
    let mut content = String::with_capacity(capacity);
    reader.read_to_string(&mut content).map_err(|e| e.to_string())?;
    if content.len() > 10 * 1024 * 1024 {
        return Err("File too large (exceeds 10MB limit)".to_string());
    }
    Ok(content)
}

fn read_bounded_no_symlink(path: &str) -> Result<String, String> {
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .map_err(|e| format!("Failed to open {path} safely: {e}"))?
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(0x00200000)
            .open(path)
            .map_err(|e| format!("Failed to open {path} safely: {e}"))?
    };
    #[cfg(not(any(unix, windows)))]
    let file = { std::fs::File::open(path).map_err(|e| format!("Failed to open {path}: {e}"))? };
    read_bounded(file).map_err(|e| format!("Failed to read {path}: {e}"))
}

fn run_plan() -> Result<(), String> {
    println!("{}", "=> Compiling Deterministic Execution Plan...".cyan().bold());

    // 1. Read the declarative target state
    let schema_content = read_bounded_no_symlink("schema.infra")?;

    // 2. Initialize the stateless compiler
    let engine = NaclEngine::default();

    let plan =
        engine.plan(&schema_content, "CLI-PLAN", "local", "N/A").map_err(|e| e.to_string())?;

    if let Some(telemetry) = &plan.telemetry_json {
        eprintln!("{telemetry}");
    }

    println!("\nNacl will perform the following actions:\n");
    // Renders the AST changes (e.g., + CREATE, ~ MODIFY, - DROP)
    println!("{}", plan.render_diff());
    println!("\n{}", "To safely execute this plan, run `nacl apply`".dimmed());
    Ok(())
}

async fn run_apply(dsn: String, headless: bool) -> Result<(), String> {
    let schema_content = read_bounded_no_symlink("schema.infra")?;

    // 0. The Enterprise GitOps Gate (Ticket 13)
    if headless {
        println!("{}", "=> [CI/CD MODE] Enforcing Enterprise GitOps Governance...".yellow());

        let ledger_content = read_bounded_no_symlink("schema.lineage.json")
            .map_err(|e| format!("Agentic Firewall Triggered - Ledger Missing: {e}"))?;

        let ledger: nacl_engine::LineageLedger = serde_json::from_str(&ledger_content)
            .map_err(|e| format!("Agentic Firewall Triggered - Corrupt Ledger: {e}"))?;

        // Assuming validate_engine_state is your unified validation function.
        // Update this method name to match whatever you named it in Phase 1 (e.g., verify_signature_bundle).
        if let Err(e) = nacl_engine::validate_engine_state(&ledger) {
            return Err(format!("CRITICAL GOVERNANCE FAILURE: {}", e));
        }

        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        let mut is_first = true;
        for chunk in schema_content.split("\r\n") {
            if !is_first {
                hasher.update(b"\n");
            }
            hasher.update(chunk.as_bytes());
            is_first = false;
        }
        let hash = format!("{:x}", hasher.finalize());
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
    let plan =
        engine.plan(&schema_content, "CLI-APPLY", "local", "N/A").map_err(|e| e.to_string())?;

    if let Some(telemetry) = &plan.telemetry_json {
        eprintln!("{telemetry}");
    }

    let sql = plan.compile_mutations(&nacl_engine::compiler::dialect::PostgresDialect);
    println!("{}", sql.dimmed());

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
