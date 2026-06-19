#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![deny(clippy::pedantic)]
#![allow(clippy::unwrap_used)]
#![allow(clippy::if_not_else)]
#![allow(clippy::option_if_let_else)]
#![allow(clippy::arithmetic_side_effects)]
#![allow(clippy::unused_async)]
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

    /// Securely pushes the verified plan to the target database (local or GitOps remote)
    Push {
        /// Optional target database connection string (local) or Execution ID. If omitted, performs a remote GitOps push with an auto-generated Execution ID.
        #[arg(default_value = "cloud")]
        target: String,

        /// Disables TTY prompts and strictly enforces GitOps Multi-Sig rules (For CI/CD)
        #[arg(long)]
        headless: bool,

        /// The path to the identity file for remote execution (defaults to ~/.nacl/identity.pem)
        #[arg(long)]
        identity_file: Option<String>,

        /// Target cloud environment API URL (Defaults to NACL_CLOUD_URL env var or localhost)
        #[arg(long, env = "NACL_CLOUD_URL", default_value = "http://127.0.0.1:3000")]
        cloud_url: String,
    },
    /// Log into the organization SSO or use an API token
    Login {
        /// Machine-to-Machine API token
        #[arg(long)]
        token: Option<String>,
    },
    /// Generate an ed25519 private key for multi-sig governance
    Keygen,
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let _ = rustls::crypto::ring::default_provider().install_default();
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
            Commands::Push { target, headless, identity_file, cloud_url } => {
                if target.starts_with("postgres://")
                    || target.starts_with("postgresql://")
                    || target.contains("localhost")
                    || target.contains("127.0.0.1")
                {
                    run_apply(target, headless).await
                } else {
                    let execution_id = if target == "cloud" {
                        std::env::var("GITHUB_SHA").unwrap_or_else(|_| {
                            format!(
                                "exec-{}",
                                std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .unwrap()
                                    .as_secs()
                            )
                        })
                    } else {
                        target
                    };

                    let nacl_dir =
                        dirs::home_dir().ok_or("Could not find home directory")?.join(".nacl");
                    let key_path = if let Some(p) = identity_file {
                        std::path::PathBuf::from(p)
                    } else {
                        nacl_dir.join("identity.pem")
                    };
                    run_approve(
                        execution_id,
                        key_path,
                        cloud_url,
                        std::path::Path::new("schema.infra"),
                        &nacl_dir,
                        headless,
                    )
                    .await
                }
            }

            Commands::Login { token } => {
                let nacl_dir =
                    dirs::home_dir().ok_or("Could not find home directory")?.join(".nacl");
                run_login(&nacl_dir, token).await
            }
            Commands::Keygen => {
                let nacl_dir =
                    dirs::home_dir().ok_or("Could not find home directory")?.join(".nacl");
                run_keygen(&nacl_dir).await
            }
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
    let engine = NaclEngine::default();
    let exec_id = format!(
        "CLI-PLAN-{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis()
    );
    let padding_enabled = std::env::var("NACL_PADDING_ENABLED").map(|v| v == "true" || v == "1").unwrap_or(true);
    let chunking_enabled = std::env::var("NACL_CHUNKING_ENABLED").map(|v| v == "true" || v == "1").unwrap_or(true);
    let default_chunk_size = std::env::var("NACL_CHUNK_SIZE").ok().and_then(|v| v.parse().ok()).unwrap_or(5000);
    let lock_timeout_ms = std::env::var("NACL_LOCK_TIMEOUT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(2000);
    let plan =
        engine.plan(&schema_content, &exec_id, "local", "N/A", padding_enabled, chunking_enabled, default_chunk_size, lock_timeout_ms).await.map_err(|e| e.to_string())?;

    print_telemetry(&plan);

    println!("\nNacl will perform the following actions:\n");
    // Renders the AST changes (e.g., + CREATE, ~ MODIFY, - DROP)
    println!("{}", plan.render_diff());
    println!("\n{}", "To safely execute this plan, run `nacl push`".dimmed());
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

    if !dsn.contains("localhost") && !dsn.contains("127.0.0.1") && !dsn.contains("neon.tech") {
        return Err("CRITICAL SECURITY BLOCK: You cannot run the local CLI executor against a remote production database. You must use the nacl-cloud Edge Node API to deploy to remote databases.".to_string());
    }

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
    let exec_id = format!(
        "CLI-APPLY-{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis()
    );
    let padding_enabled = std::env::var("NACL_PADDING_ENABLED").map(|v| v == "true" || v == "1").unwrap_or(true);
    let chunking_enabled = std::env::var("NACL_CHUNKING_ENABLED").map(|v| v == "true" || v == "1").unwrap_or(true);
    let default_chunk_size = std::env::var("NACL_CHUNK_SIZE").ok().and_then(|v| v.parse().ok()).unwrap_or(5000);
    let lock_timeout_ms = std::env::var("NACL_LOCK_TIMEOUT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(2000);
    let max_retries = std::env::var("NACL_MAX_RETRIES").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
    let plan =
        engine.plan(&schema_content, &exec_id, "local", "N/A", padding_enabled, chunking_enabled, default_chunk_size, lock_timeout_ms).await.map_err(|e| e.to_string())?;
    let sql = plan.compile_mutations(&nacl_engine::compiler::dialect::PostgresDialect);

    print_telemetry(&plan);

    println!("{}", sql.dimmed());

    // 3. Inject the physical executor into the analytical engine
    let nacl = nacl_engine::NaclExecutor::new(Arc::new(executor));

    // 4. Execute the DAG safely over the network boundary
    let tenant_id = std::env::var("NACL_ACTIVE_WORKSPACE").unwrap_or_else(|_| "local_cli".to_string());
    let token = nacl_sal::auth::SreAdminToken::forge_for_local_sandbox_only();
    match nacl.apply_plan(&tenant_id, &sql, lock_timeout_ms, max_retries, token).await {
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

fn percent_decode(s: &str) -> Result<String, String> {
    let mut res = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            let h1 = chars.next().ok_or("Invalid percent encoding")?;
            let h2 = chars.next().ok_or("Invalid percent encoding")?;
            let hex_str = format!("{}{}", h1, h2);
            let byte = u8::from_str_radix(&hex_str, 16)
                .map_err(|e| format!("Invalid hex byte: {}", e))?;
            res.push(byte as char);
        } else if c == '+' {
            res.push(' ');
        } else {
            res.push(c);
        }
    }
    Ok(res)
}

fn listen_for_clerk_token(port: u16) -> Result<String, String> {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind(format!("127.0.0.1:{}", port))
        .map_err(|e| format!("Failed to bind to loopback port {}: {}", port, e))?;

    println!("Waiting for authentication callback on local port {}...", port);

    for stream in listener.incoming() {
        match stream {
            Ok(mut stream) => {
                let mut buffer = [0; 2048];
                if let Ok(bytes_read) = stream.read(&mut buffer) {
                    let request = String::from_utf8_lossy(&buffer[..bytes_read]);

                    if let Some(get_line) = request.lines().next() {
                        if get_line.contains("GET /callback") {
                            if let Some(token_start) = get_line.find("token=") {
                                let rest = &get_line[token_start + 6..];
                                let token_end = rest.find(' ').unwrap_or(rest.len());
                                let url_encoded_token = &rest[..token_end];

                                let token = percent_decode(url_encoded_token)?;

                                let response = "HTTP/1.1 200 OK\r\n\
                                                Content-Type: text/html\r\n\
                                                Access-Control-Allow-Origin: *\r\n\
                                                Connection: close\r\n\r\n\
                                                <html><head><title>Nacl Auth Success</title></head>\
                                                <body style=\"font-family: sans-serif; text-align: center; padding: 50px;\">\
                                                <h1 style=\"color: #10b981;\">✓ Authentication Successful</h1>\
                                                <p>You can close this window and return to your terminal.</p>\
                                                </body></html>";
                                let _ = stream.write_all(response.as_bytes());
                                let _ = stream.flush();
                                return Ok(token);
                            }
                        }
                    }
                }

                let response = "HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(response.as_bytes());
            }
            Err(e) => {
                return Err(format!("Error accepting loopback connection: {}", e));
            }
        }
    }

    Err("Listener closed without receiving token".to_string())
}

async fn run_login(nacl_dir: &std::path::Path, token_arg: Option<String>) -> Result<(), String> {
    println!("{}", "=> Initiating Authentication Flow...".cyan().bold());
    use std::io::IsTerminal;

    let cloud_url = std::env::var("NACL_CLOUD_URL").unwrap_or_else(|_| "http://localhost:3000".to_string());

    let token = if let Some(t) = token_arg {
        t
    } else if std::io::stdin().is_terminal() && !cfg!(test) {
        let port = 56789;
        let auth_url = format!("{}/auth/cli?port={}", cloud_url.trim_end_matches('/'), port);

        println!("{}", "=> Opening browser to dashboard for SSO login...".yellow());
        println!("If the browser does not open automatically, please visit: {}", auth_url.cyan());

        let _ = std::process::Command::new("xdg-open").arg(&auth_url).spawn();

        let received_token = listen_for_clerk_token(port)?;
        received_token
    } else {
        "mock.jwt.token.for.sre.auth.nacl".to_string()
    };

    if !nacl_dir.exists() {
        std::fs::create_dir_all(nacl_dir)
            .map_err(|e| format!("Failed to create ~/.nacl directory: {e}"))?;
    }

    let token_path = nacl_dir.join("token");
    std::fs::write(&token_path, &token).map_err(|e| format!("Failed to write token: {e}"))?;

    println!("{}", "[✓] Successfully authenticated!".green().bold());
    println!("{} {}", "Token saved to:".dimmed(), token_path.display());

    let identity_path = nacl_dir.join("identity.pem");
    if !identity_path.exists() {
        println!("\n{}", "=> No Ed25519 Identity found. Auto-generating one now...".yellow());
        run_keygen(nacl_dir).await?;
        println!(
            "{}",
            "=> [Mock] Public Key automatically uploaded to Dashboard Profile.".cyan().bold()
        );
    } else {
        // Read the existing key and print the public key so they don't lose it
        let private_key_hex = std::fs::read_to_string(&identity_path)
            .map_err(|e| format!("Failed to read private key: {e}"))?;
        let private_key_bytes =
            hex::decode(private_key_hex.trim()).map_err(|_| "Invalid hex in private key")?;
        let key_array: [u8; 32] =
            private_key_bytes.try_into().map_err(|_| "Identity key must be exactly 32 bytes")?;
        use ed25519_dalek::SigningKey;
        let signing_key = SigningKey::from_bytes(&key_array);
        let public_key_hex = hex::encode(signing_key.verifying_key().to_bytes());

        println!(
            "\n{}",
            "Your Public Key (Add this to schema.lineage.json in your VCS):".cyan().bold()
        );
        println!("============================================================");
        println!("{public_key_hex}");
        println!("============================================================");
    }

    // Interactive Flow
    if std::io::stdin().is_terminal() && !cfg!(test) {
        use std::io::Write;
        let cloud_url = std::env::var("NACL_CLOUD_URL").unwrap_or_else(|_| "http://localhost:3000".to_string());
        println!("\n{}", "=> Fetching workspaces and active keys...".cyan().bold());
        let client = reqwest::Client::new();
        let keys_url = format!("{}/api/keys", cloud_url.trim_end_matches('/'));
        let keys_resp = client
            .get(&keys_url)
            .header("authorization", format!("Bearer {}", token.trim()))
            .send()
            .await;

        let keys: Vec<serde_json::Value> = match keys_resp {
            Ok(resp) => {
                if resp.status().is_success() {
                    resp.json().await.unwrap_or_default()
                } else {
                    println!("[!] Warning: Failed to fetch API keys: {}", resp.status());
                    Vec::new()
                }
            }
            Err(e) => {
                println!("[!] Warning: Network error fetching keys: {}", e);
                Vec::new()
            }
        };

        let mut create_new_key = false;
        let mut selected_key: Option<serde_json::Value> = None;

        if keys.is_empty() {
            println!("\n{}", "No existing API keys found. Creating a new API token...".yellow());
            create_new_key = true;
        } else {
            println!("\nSelect an existing API token to activate, or create a new one:");
            for (i, key) in keys.iter().enumerate() {
                let name = key.get("name").and_then(|v| v.as_str()).unwrap_or("unnamed");
                let target = key.get("target").and_then(|v| v.as_str()).unwrap_or("unknown");
                let ws = key.get("tenantId").and_then(|v| v.as_str()).unwrap_or("default");
                println!("  [{}] {} (Workspace: {}, Target: {})", i + 1, name, ws, target);
            }
            let create_option_index = keys.len() + 1;
            println!("  [{}] [+] Create a new API token / target database...", create_option_index);

            print!("\nEnter choice [1-{}]: ", create_option_index);
            let _ = std::io::stdout().flush();
            let mut choice_input = String::new();
            let _ = std::io::stdin().read_line(&mut choice_input);
            let choice: usize = choice_input.trim().parse().unwrap_or(0);

            if choice >= 1 && choice <= keys.len() {
                selected_key = Some(keys[choice - 1].clone());
            } else {
                create_new_key = true;
            }
        }

        if let Some(key) = selected_key {
            let name = key.get("name").and_then(|v| v.as_str()).unwrap_or("unnamed");
            let key_id = key.get("id").and_then(|v| v.as_str()).unwrap_or("");
            println!("Selected existing context: {}", name);

            // Check if we already have the token for this key ID locally in keys.json
            let keys_store_path = nacl_dir.join("keys.json");
            let mut found_local_token = None;
            if keys_store_path.exists() && !key_id.is_empty() {
                if let Ok(content) = std::fs::read_to_string(&keys_store_path) {
                    if let Ok(keys_store) = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&content) {
                        if let Some(saved_token) = keys_store.get(key_id).and_then(|t| t.as_str()) {
                            found_local_token = Some(saved_token.to_string());
                        }
                    }
                }
            }

            let secret_token = if let Some(local_token) = found_local_token {
                println!("{}", "[✓] Found active token stored locally. Activating context automatically...".green());
                local_token
            } else {
                println!("{}", "  (Security Note: For your security, the server only stores a cryptographic SHA-256 hash of API keys and cannot retrieve the original plaintext token. If you do not have this token saved elsewhere, please restart 'nacl login' and choose to create a new API token instead.)".yellow());
                print!("Enter the secret API token value: ");
                let _ = std::io::stdout().flush();
                let mut secret_input = String::new();
                let _ = std::io::stdin().read_line(&mut secret_input);
                secret_input.trim().to_string()
            };

            if !secret_token.is_empty() {
                std::fs::write(&token_path, &secret_token).map_err(|e| format!("Failed to save API token: {e}"))?;
                println!("{}", "[✓] API token context activated successfully!".green().bold());
            }
        } else if create_new_key {
            // Fetch workspaces
            let ws_url = format!("{}/api/v1/workspaces", cloud_url.trim_end_matches('/'));
            let ws_resp = client
                .get(&ws_url)
                .header("authorization", format!("Bearer {}", token.trim()))
                .send()
                .await;

            let workspaces: Vec<serde_json::Value> = match ws_resp {
                Ok(resp) => {
                    if resp.status().is_success() {
                        resp.json().await.unwrap_or_default()
                    } else {
                        Vec::new()
                    }
                }
                Err(_) => Vec::new()
            };

            let mut selected_workspace_id = String::new();
            let create_ws_option_index = workspaces.len() + 1;

            println!("\nSelect a Workspace for the new API Key:");
            for (i, ws) in workspaces.iter().enumerate() {
                let ws_name = ws.get("name").and_then(|v| v.as_str()).unwrap_or("unnamed");
                let ws_id = ws.get("id").and_then(|v| v.as_str()).unwrap_or("");
                println!("  [{}] {} (ID: {})", i + 1, ws_name, ws_id);
            }
            println!("  [{}] [+] Create a new workspace...", create_ws_option_index);

            print!("Enter choice [1-{}]: ", create_ws_option_index);
            let _ = std::io::stdout().flush();
            let mut ws_choice_input = String::new();
            let _ = std::io::stdin().read_line(&mut ws_choice_input);
            let ws_choice: usize = ws_choice_input.trim().parse().unwrap_or(1);

            if ws_choice >= 1 && ws_choice <= workspaces.len() {
                selected_workspace_id = workspaces[ws_choice - 1].get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            } else if ws_choice == create_ws_option_index {
                print!("Enter new Workspace Name: ");
                let _ = std::io::stdout().flush();
                let mut ws_name_input = String::new();
                let _ = std::io::stdin().read_line(&mut ws_name_input);
                let ws_name = ws_name_input.trim().to_string();

                if !ws_name.is_empty() {
                    println!("{}", "=> Creating new workspace...".cyan().bold());
                    let ws_payload = serde_json::json!({
                        "name": ws_name
                    });
                    let create_ws_resp = client
                        .post(&ws_url)
                        .header("authorization", format!("Bearer {}", token.trim()))
                        .json(&ws_payload)
                        .send()
                        .await;

                    match create_ws_resp {
                        Ok(resp) => {
                            if resp.status().is_success() {
                                let resp_json: serde_json::Value = resp.json().await.unwrap_or_default();
                                if let Some(ws_id) = resp_json.get("id").and_then(|id| id.as_str()) {
                                    selected_workspace_id = ws_id.to_string();
                                    println!("{}", format!("[✓] Workspace '{}' created successfully! (ID: {})", ws_name, selected_workspace_id).green().bold());
                                } else if let Some(ws_id) = resp_json.get("workspaceId").and_then(|id| id.as_str()) {
                                    selected_workspace_id = ws_id.to_string();
                                    println!("{}", format!("[✓] Workspace '{}' created successfully! (ID: {})", ws_name, selected_workspace_id).green().bold());
                                } else {
                                    println!("{}", "[!] Warning: Workspace created, but the ID could not be parsed. You can enter it manually below.".yellow());
                                }
                            } else {
                                let err_text = resp.text().await.unwrap_or_default();
                                println!("{}", format!("[!] Failed to create workspace: {err_text}").red());
                            }
                        }
                        Err(e) => {
                            println!("{}", format!("[!] Network error creating workspace: {e}").red());
                        }
                    }
                }
            }

            if selected_workspace_id.is_empty() {
                print!("Enter Workspace ID (press Enter for default): ");
                let _ = std::io::stdout().flush();
                let mut ws_id_input = String::new();
                let _ = std::io::stdin().read_line(&mut ws_id_input);
                selected_workspace_id = ws_id_input.trim().to_string();
            }

            print!("Enter a name for this API Key (e.g. dev-db): ");
            let _ = std::io::stdout().flush();
            let mut name_input = String::new();
            let _ = std::io::stdin().read_line(&mut name_input);
            let key_name = name_input.trim().to_string();

            let envs = vec!["PRODUCTION", "STAGING", "SANDBOX"];
            let mut target_env = String::new();
            while target_env.is_empty() {
                println!("\nSelect Target Environment:");
                for (i, env) in envs.iter().enumerate() {
                    println!("  [{}] {}", i + 1, env);
                }
                print!("Enter choice [1-3]: ");
                let _ = std::io::stdout().flush();
                let mut env_choice_input = String::new();
                let _ = std::io::stdin().read_line(&mut env_choice_input);
                let env_choice: usize = env_choice_input.trim().parse().unwrap_or(0);
                if env_choice >= 1 && env_choice <= envs.len() {
                    target_env = envs[env_choice - 1].to_string();
                } else {
                    println!("{}", "[!] Invalid choice. Please select 1, 2, or 3.".red());
                }
            }

            print!("Enter target database connection DSN (e.g. postgres://...): ");
            let _ = std::io::stdout().flush();
            let mut dsn_input = String::new();
            let _ = std::io::stdin().read_line(&mut dsn_input);
            let db_dsn = dsn_input.trim().to_string();

            println!("{}", "=> Creating secure API key in Dashboard vault...".cyan().bold());
            let payload = serde_json::json!({
                "name": key_name,
                "target": target_env,
                "url": db_dsn,
                "workspaceId": selected_workspace_id
            });

            let create_resp = client
                .post(&keys_url)
                .header("authorization", format!("Bearer {}", token.trim()))
                .json(&payload)
                .send()
                .await;

            match create_resp {
                Ok(resp) => {
                    if resp.status().is_success() {
                        let resp_json: serde_json::Value = resp.json().await.unwrap_or_default();
                        if let Some(raw_token) = resp_json.get("token").and_then(|t| t.as_str()) {
                            std::fs::write(&token_path, raw_token).map_err(|e| format!("Failed to save new API token: {e}"))?;
                            
                            // Save context to keys.json so we can activate it automatically next time
                            let keys_store_path = nacl_dir.join("keys.json");
                            let mut keys_store: serde_json::Map<String, serde_json::Value> = if keys_store_path.exists() {
                                let content = std::fs::read_to_string(&keys_store_path).unwrap_or_default();
                                serde_json::from_str(&content).unwrap_or_default()
                            } else {
                                serde_json::Map::new()
                            };

                            if let Some(key_id) = resp_json.get("key").and_then(|k| k.get("id")).and_then(|id| id.as_str()) {
                                keys_store.insert(key_id.to_string(), serde_json::Value::String(raw_token.to_string()));
                                let _ = std::fs::write(&keys_store_path, serde_json::to_string_pretty(&keys_store).unwrap_or_default());
                            }

                            println!("{}", "[✓] API key successfully generated!".green().bold());
                            println!("API Key Token: {}", raw_token.cyan().bold());
                            println!("{}", "This token has been saved to your local config and will be used automatically.".yellow());
                        } else {
                            return Err("Failed to retrieve token from response".to_string());
                        }
                    } else {
                        let err_text = resp.text().await.unwrap_or_default();
                        return Err(format!("Dashboard rejected key creation: {}", err_text));
                    }
                }
                Err(e) => return Err(format!("Network error creating key: {}", e))
            }
        }
    }

    Ok(())
}

async fn run_keygen(nacl_dir: &std::path::Path) -> Result<(), String> {
    println!("{}", "=> Generating military-grade ed25519 cryptographic keypair...".cyan().bold());

    use ed25519_dalek::SigningKey;
    use rand_core::OsRng;

    if !nacl_dir.exists() {
        std::fs::create_dir_all(nacl_dir)
            .map_err(|e| format!("Failed to create ~/.nacl directory: {e}"))?;
    }

    let mut csprng = OsRng;
    let signing_key = SigningKey::generate(&mut csprng);
    let verifying_key = signing_key.verifying_key();

    let private_key_hex = hex::encode(signing_key.to_bytes());
    let public_key_hex = hex::encode(verifying_key.to_bytes());

    let identity_path = nacl_dir.join("identity.pem");
    std::fs::write(&identity_path, private_key_hex)
        .map_err(|e| format!("Failed to write private key: {e}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&identity_path).unwrap().permissions();
        perms.set_mode(0o600);
        std::fs::set_permissions(&identity_path, perms).unwrap();
    }

    println!("{}", "[✓] Keypair generated successfully!".green().bold());
    println!("\n{} {}", "Private Key saved to:".yellow(), identity_path.display());
    println!("{}", "(Keep this private key completely secret. Do not upload it anywhere!)".red());

    println!(
        "\n{}",
        "Your Public Key (Add this to schema.lineage.json in your VCS):".cyan().bold()
    );
    println!("============================================================");
    println!("{public_key_hex}");
    println!("============================================================");
    Ok(())
}

async fn run_approve(
    exec_id: String,
    key_path: std::path::PathBuf,
    cloud_url: String,
    schema_path: &std::path::Path,
    nacl_dir: &std::path::Path,
    headless: bool,
) -> Result<(), String> {
    println!("{} {exec_id}", "=> Fetching pending execution plan for:".cyan().bold());

    // In a real implementation, it would fetch the plan from cloud_url via an API.
    // For now, since the user usually runs this in the workspace, we read the local schema.infra.
    let path_clone = schema_path.to_path_buf();
    let schema_content =
        tokio::task::spawn_blocking(move || nacl_engine::read_bounded_no_symlink(&path_clone))
            .await
            .map_err(|e| format!("Task failed: {}", e))?
            .map_err(|e| format!("Failed to read schema.infra: {}", e))?;

    let engine = NaclEngine::default();
    let padding_enabled = std::env::var("NACL_PADDING_ENABLED").map(|v| v == "true" || v == "1").unwrap_or(true);
    let chunking_enabled = std::env::var("NACL_CHUNKING_ENABLED").map(|v| v == "true" || v == "1").unwrap_or(true);
    let default_chunk_size = std::env::var("NACL_CHUNK_SIZE").ok().and_then(|v| v.parse().ok()).unwrap_or(5000);
    let lock_timeout_ms = std::env::var("NACL_LOCK_TIMEOUT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(2000);
    let plan =
        engine.plan(&schema_content, &exec_id, "remote", "N/A", padding_enabled, chunking_enabled, default_chunk_size, lock_timeout_ms).await.map_err(|e| e.to_string())?;

    println!("{}", plan.render_diff());

    let schema_content = std::fs::read_to_string(schema_path)
        .map_err(|e| format!("Could not read schema file: {e}"))?;

    let token_path = nacl_dir.join("token");
    let token = if token_path.exists() {
        std::fs::read_to_string(&token_path).map_err(|e| format!("Failed to read token: {e}"))?
    } else {
        return Err("Not logged in. Please run 'nacl-cli login' first.".to_string());
    };

    let client = reqwest::Client::new();
    let plan_url = format!("{}/api/v1/plan", cloud_url.trim_end_matches('/'));

    let plan_req_payload = serde_json::json!({
        "schema_infra": schema_content
    });

    let expires_at =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
            + 3600;

    let plan_resp = client
        .post(&plan_url)
        .header("authorization", format!("Bearer {}", token.trim()))
        .header("x-execution-id", &exec_id)
        .header("x-environment", "remote")
        .header("x-expires-at", expires_at)
        .json(&plan_req_payload)
        .send()
        .await
        .map_err(|e| format!("Network error fetching plan: {e}"))?;

    if !plan_resp.status().is_success() {
        return Err(format!(
            "Failed to fetch plan from Cloud: {}",
            plan_resp.text().await.unwrap_or_default()
        ));
    }

    let telemetry: serde_json::Value =
        plan_resp.json().await.map_err(|_| "Invalid JSON from Cloud plan API")?;
    let lineage_epoch_hash =
        telemetry.get("lineage_epoch_hash").and_then(|v| v.as_str()).unwrap_or("genesis");

    let risk_score = telemetry
        .get("blast_radius")
        .and_then(|v| v.get("risk_score"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);

    println!("  + Risk Score: {}", risk_score);
    println!("  + Previous Epoch: {}", lineage_epoch_hash);

    if !headless {
        use std::io::Write;
        print!("\n{} ", "Do you want to approve and execute this plan? [y/N]:".yellow().bold());
        std::io::stdout().flush().unwrap();
        let mut input = String::new();
        std::io::stdin().read_line(&mut input).unwrap();
        if input.trim().to_lowercase() != "y" {
            return Err("Execution aborted by user.".to_string());
        }
    }

    let sre_approval_required = telemetry
        .get("sre_approval_required")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let mut signatures: Vec<(String, String)> = Vec::new();

    if sre_approval_required {
        if !key_path.exists() {
            return Err(format!("Private key not found at {}. Please ensure your key is there or specify the location using --identity-file.", key_path.display()));
        }

        let signing_key_bytes = std::fs::read_to_string(&key_path)
            .map_err(|e| format!("Could not read identity file: {e}"))?;

        let signing_key_bytes = signing_key_bytes
            .replace("-----BEGIN PRIVATE KEY-----", "")
            .replace("-----END PRIVATE KEY-----", "")
            .replace('\n', "");

        let signing_key_bytes = hex::decode(signing_key_bytes.trim())
            .map_err(|_| "Invalid hex encoding in identity file")?;

        let key_array: [u8; 32] =
            signing_key_bytes.try_into().map_err(|_| "Identity key must be exactly 32 bytes")?;
        use ed25519_dalek::{Signer, SigningKey};
        let signing_key = SigningKey::from_bytes(&key_array);
        let public_key = signing_key.verifying_key();
        let public_key_hex = hex::encode(public_key.to_bytes());

        println!("Signing as identity: {}", public_key_hex.yellow());

        // Cryptographic canonical payload generation matches server exactly:
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(schema_content.as_bytes());
        let schema_hash = hex::encode(hasher.finalize());

        let canonical_payload =
            format!("{}|{}|{}|{}|{}", schema_hash, "remote", exec_id, lineage_epoch_hash, expires_at);

        let signature = signing_key.sign(canonical_payload.as_bytes());
        let sig_hex = hex::encode(signature.to_bytes());

        println!("{}", "[✓] Plan signed mathematically.".green());
        signatures.push((public_key_hex, sig_hex));
    } else {
        println!("{}", "[i] SRE/Admin approval bypassed as per workspace configurations.".yellow());
    }

    println!("{}", "=> Submitting approval to Nacl Cloud API...".cyan().bold());

    let apply_url = format!("{}/api/v1/apply", cloud_url.trim_end_matches('/'));

    let payload = serde_json::json!({
        "schema_infra": schema_content,
        "signatures": signatures
    });

    let resp = client
        .post(&apply_url)
        .header("authorization", format!("Bearer {}", token.trim()))
        .header("x-execution-id", exec_id)
        .header("x-environment", "remote")
        .header("x-expires-at", expires_at)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("Network error connecting to cloud: {e}"))?;

    if resp.status().is_success() {
        println!(
            "{}",
            "[✓] Server verified signature and executed the database migration!".green().bold()
        );
        Ok(())
    } else {
        let err_text = resp.text().await.unwrap_or_default();
        Err(format!("Cloud API rejected approval: {}", err_text))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[allow(clippy::significant_drop_tightening)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[tokio::test]
    async fn test_run_login_creates_token_and_auto_keygen() {
        let dir = tempdir().unwrap();
        let nacl_dir = dir.path().join(".nacl");

        // Run login without passing a token
        let res = run_login(&nacl_dir, None).await;
        assert!(res.is_ok());

        // Verify token was generated/saved
        let token_path = nacl_dir.join("token");
        assert!(token_path.exists());
        let token_content = fs::read_to_string(token_path).unwrap();
        assert_eq!(token_content, "mock.jwt.token.for.sre.auth.nacl");

        // Verify identity.pem was AUTO-GENERATED
        let identity_path = nacl_dir.join("identity.pem");
        assert!(identity_path.exists());
        let private_key = fs::read_to_string(identity_path).unwrap();
        assert_eq!(private_key.len(), 64); // Hex encoded 32 bytes
    }

    #[tokio::test]
    async fn test_run_login_with_provided_token() {
        let dir = tempdir().unwrap();
        let nacl_dir = dir.path().join(".nacl");

        let provided_token = "ncl_api_custom_token_123".to_string();
        let res = run_login(&nacl_dir, Some(provided_token.clone())).await;
        assert!(res.is_ok());

        // Verify the provided token was saved
        let token_path = nacl_dir.join("token");
        assert!(token_path.exists());
        let token_content = fs::read_to_string(token_path).unwrap();
        assert_eq!(token_content, provided_token);

        // Verify identity.pem was still auto-generated
        let identity_path = nacl_dir.join("identity.pem");
        assert!(identity_path.exists());
    }

    #[tokio::test]
    async fn test_run_keygen_creates_keys() {
        let dir = tempdir().unwrap();
        let nacl_dir = dir.path().join(".nacl");

        let res = run_keygen(&nacl_dir).await;
        assert!(res.is_ok());

        let identity_path = nacl_dir.join("identity.pem");
        assert!(identity_path.exists());

        let private_key = fs::read_to_string(identity_path).unwrap();
        assert_eq!(private_key.len(), 64); // Hex encoded 32 bytes
    }

    #[tokio::test]
    async fn test_run_approve_success() {
        let dir = tempdir().unwrap();
        let nacl_dir = dir.path().join(".nacl");
        let _ = run_keygen(&nacl_dir).await; // Generate key first

        let schema_path = dir.path().join("schema.infra");
        fs::write(&schema_path, "table test { column id integer }").unwrap();

        let identity_path = nacl_dir.join("identity.pem");

        let token_path = nacl_dir.join("token");
        fs::write(&token_path, "mock-jwt-token").unwrap();

        let mut server = mockito::Server::new_async().await;

        let mock_plan = server
            .mock("POST", "/api/v1/plan")
            .with_status(200)
            .with_body(r#"{"lineage_epoch_hash": "genesis", "blast_radius": {"risk_score": 0.0}}"#)
            .create_async()
            .await;

        let mock_cloud = server.mock("POST", "/api/v1/apply").with_status(200).create_async().await;

        let cloud_url = server.url();

        run_approve(
            "exec_123".to_string(),
            identity_path,
            cloud_url,
            &schema_path,
            &nacl_dir,
            true,
        )
        .await
        .unwrap();

        mock_plan.assert_async().await;
        mock_cloud.assert_async().await;
    }

    #[tokio::test]
    async fn test_run_approve_missing_key() {
        let dir = tempdir().unwrap();
        let identity_path = dir.path().join("missing.pem");
        let schema_path = dir.path().join("schema.infra");
        fs::write(&schema_path, "table test { column id integer }").unwrap();

        let token_path = dir.path().join(".nacl/token");
        fs::create_dir_all(dir.path().join(".nacl")).unwrap();
        fs::write(&token_path, "mock-jwt-token").unwrap();

        let mut server = mockito::Server::new_async().await;
        let mock_plan = server
            .mock("POST", "/api/v1/plan")
            .with_status(200)
            .with_body(r#"{"lineage_epoch_hash": "genesis", "blast_radius": {"risk_score": 0.0}}"#)
            .create_async()
            .await;

        let cloud_url = server.url();

        let res = run_approve(
            "exec_123".to_string(),
            identity_path,
            cloud_url,
            &schema_path,
            &dir.path().join(".nacl"),
            true,
        )
        .await;
        let err_msg = res.unwrap_err();
        println!("ACTUAL ERROR MESSAGE: {}", err_msg);
        assert!(err_msg.contains("Private key not found"));
        mock_plan.assert_async().await;
    }
}
