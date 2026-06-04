use crate::bootstrap::run_bootstrap;
use std::path::Path;
use tokio::io::AsyncWriteExt;

pub async fn run_init(force: bool) -> Result<(), String> {
    let infra_path = Path::new("schema.infra");
    let lineage_path = Path::new("schema.lineage.json");

    if !force
        && (tokio::fs::try_exists(infra_path).await.unwrap_or(false)
            || tokio::fs::try_exists(lineage_path).await.unwrap_or(false))
    {
        return Err("Error: Workspace files already exist. Use --force to overwrite.".to_string());
    }

    let mut open_options = tokio::fs::OpenOptions::new();
    open_options.write(true).create(true).create_new(!force).truncate(force);

    // Write schema.infra
    let mut infra_file = open_options.open(infra_path).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            "Error: Workspace files already exist. Use --force to overwrite.".to_string()
        } else {
            format!("Failed to create schema.infra: {}", e)
        }
    })?;
    let infra_content = "\
# GRAV-001 Declarative Configuration
# Grammar Version: 1.0.0
# Target State Infrastructure Definitions
";
    infra_file
        .write_all(infra_content.as_bytes())
        .await
        .map_err(|e| format!("Failed to write schema.infra: {}", e))?;
    infra_file.flush().await.map_err(|e| format!("Failed to flush schema.infra: {}", e))?;

    // Write schema.lineage.json
    let mut lineage_file = open_options
        .open(lineage_path)
        .await
        .map_err(|e| format!("Failed to create schema.lineage.json: {}", e))?;
    let lineage_content = "\
{
  \"lineage_version\": \"1.0\",
  \"governance_configuration\": {
    \"min_signatures_required\": 1,
    \"trusted_admin_public_keys\": []
  },
  \"epochs\": []
}
";
    lineage_file
        .write_all(lineage_content.as_bytes())
        .await
        .map_err(|e| format!("Failed to write schema.lineage.json: {}", e))?;
    lineage_file
        .flush()
        .await
        .map_err(|e| format!("Failed to flush schema.lineage.json: {}", e))?;

    println!("Initialized empty workspace: created schema.infra and schema.lineage.json");
    Ok(())
}

pub async fn run_bootstrap_cmd(
    dsn_arg: Option<String>,
    schema_arg: Option<String>,
) -> Result<(), String> {
    // 1. Load .env if present (already done in main, but okay here too)

    // 2. Resolve DSN
    let dsn = match dsn_arg {
        Some(val) => val,
        None => match std::env::var("DATABASE_URL") {
            Ok(val) => val,
            Err(_) => return Err("Error: Database DSN not provided. Set DATABASE_URL in environment or pass via --dsn argument.".to_string()),
        }
    };

    // 3. Resolve schema name
    let schema_name = schema_arg.unwrap_or_else(|| "public".to_string());

    // 4. Run bootstrap logic
    println!("Connecting to database and bootstrapping state...");
    run_bootstrap(&dsn, &schema_name).await?;
    println!("Onboarding complete. Generated schema.infra and registered snapshot in schema.lineage.json");
    Ok(())
}
