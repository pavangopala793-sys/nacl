use crate::bootstrap::run_bootstrap;
use std::fs::File;
use std::io::Write;
use std::path::Path;

pub fn run_init(force: bool) -> Result<(), String> {
    let infra_path = Path::new("schema.infra");
    let lineage_path = Path::new("schema.lineage.json");

    if !force && (infra_path.exists() || lineage_path.exists()) {
        return Err("Error: Workspace files already exist. Use --force to overwrite.".to_string());
    }

    // Write schema.infra
    let mut infra_file =
        File::create(infra_path).map_err(|e| format!("Failed to create schema.infra: {}", e))?;
    let infra_content = "\
# GRAV-001 Declarative Configuration
# Grammar Version: 1.0.0
# Target State Infrastructure Definitions
";
    infra_file
        .write_all(infra_content.as_bytes())
        .map_err(|e| format!("Failed to write schema.infra: {}", e))?;

    // Write schema.lineage.json
    let mut lineage_file = File::create(lineage_path)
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
        .map_err(|e| format!("Failed to write schema.lineage.json: {}", e))?;

    println!("Initialized empty workspace: created schema.infra and schema.lineage.json");
    Ok(())
}

pub async fn run_bootstrap_cmd(
    dsn_arg: Option<String>,
    schema_arg: Option<String>,
) -> Result<(), String> {
    // 1. Load .env if present
    dotenvy::dotenv().ok();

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
