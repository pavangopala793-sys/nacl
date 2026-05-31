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
// gravitas-cli: Human/Agent entrypoint, command-line arguments, terminal formatting.

mod bootstrap;
pub mod commands;
pub mod pool;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "gravitas")]
#[command(about = "Gravitas Bootstrap CLI", version)]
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
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();

    let result = match cli.command {
        Commands::Init { force } => commands::run_init(force),
        Commands::Bootstrap { dsn, schema } => commands::run_bootstrap_cmd(dsn, schema).await,
    };

    if let Err(e) = result {
        eprintln!("{}", e);
        std::process::exit(1);
    }
}
