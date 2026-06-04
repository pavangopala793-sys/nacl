use sqlx::{PgPool, Row};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::Write;

fn map_sqlx_error(e: sqlx::Error) -> String {
    if let Some(db_err) = e.as_database_error() {
        if db_err.code().as_deref() == Some("42501") {
            return "Error: Insufficient privileges to read PostgreSQL system catalog. Please grant SELECT on system catalogs to the database user.".to_string();
        }
    }
    e.to_string()
}

struct EscapedString<'a>(&'a str);

impl std::fmt::Display for EscapedString<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut last_end = 0;
        for (i, c) in self.0.char_indices() {
            if c == '"' {
                f.write_str(&self.0[last_end..i])?;
                f.write_str("\\\"")?;
                last_end = i.saturating_add(1);
            }
        }
        f.write_str(&self.0[last_end..])
    }
}

struct NormalizedViewDef<'a>(&'a str);

impl std::fmt::Display for NormalizedViewDef<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let trimmed = self.0.trim();
        let mut last_end = 0;
        for (i, c) in trimmed.char_indices() {
            if c == '\n' || c == '"' {
                f.write_str(&trimmed[last_end..i])?;
                if c == '\n' {
                    f.write_str(" ")?;
                } else {
                    f.write_str("\\\"")?;
                }
                last_end = i.saturating_add(1);
            }
        }
        f.write_str(&trimmed[last_end..])
    }
}

pub async fn run_bootstrap(dsn: &str, schema_name: &str) -> Result<(), String> {
    // 1. Establish connection pool
    let pool = PgPool::connect(dsn).await.map_err(map_sqlx_error)?;

    // 2. Start a transaction to ensure point-in-time consistency
    let mut tx = pool.begin().await.map_err(map_sqlx_error)?;

    // 3. Set the transaction to read-only
    sqlx::query("SET TRANSACTION READ ONLY;").execute(&mut *tx).await.map_err(map_sqlx_error)?;

    // 4. Handshake Phase: Verify PG Version
    let version_row =
        sqlx::query("SELECT version();").fetch_one(&mut *tx).await.map_err(map_sqlx_error)?;
    let version_str: String = version_row.try_get(0).map_err(map_sqlx_error)?;

    verify_postgres_version(&version_str)?;

    // 5. Introspection Phase

    // 5.1 Tables & Columns
    let tables_query = r#"
        SELECT 
            c.relname AS table_name,
            a.attname AS column_name,
            pg_catalog.format_type(a.atttypid, a.atttypmod) AS column_type,
            NOT a.attnotnull AS is_nullable,
            pg_get_expr(d.adbin, d.adrelid) AS column_default
        FROM 
            pg_class c
        JOIN 
            pg_namespace n ON n.oid = c.relnamespace
        JOIN 
            pg_attribute a ON a.attrelid = c.oid
        LEFT JOIN 
            pg_attrdef d ON d.adrelid = c.oid AND d.adnum = a.attnum
        WHERE 
            c.relkind = 'r'
            AND n.nspname = $1
            AND a.attnum > 0
            AND NOT a.attisdropped
        ORDER BY 
            c.relname, a.attnum;
    "#;
    let table_rows = sqlx::query(tables_query)
        .bind(schema_name)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

    // Group columns by table_name
    let mut tables: HashMap<String, Vec<ColumnInfo>> = HashMap::new();
    let mut table_order: Vec<String> = Vec::new(); // to maintain ordering

    struct ColumnInfo {
        name: String,
        col_type: String,
        nullable: bool,
        default_val: Option<String>,
    }

    for row in table_rows {
        let table_name: String = row.try_get("table_name").map_err(map_sqlx_error)?;
        let column_name: String = row.try_get("column_name").map_err(map_sqlx_error)?;
        let column_type: String = row.try_get("column_type").map_err(map_sqlx_error)?;
        let is_nullable: bool = row.try_get("is_nullable").map_err(map_sqlx_error)?;
        let column_default: Option<String> =
            row.try_get("column_default").map_err(map_sqlx_error)?;

        let col_info = ColumnInfo {
            name: column_name,
            col_type: column_type,
            nullable: is_nullable,
            default_val: column_default,
        };

        if !tables.contains_key(&table_name) {
            table_order.push(table_name.clone());
        }
        tables.entry(table_name).or_default().push(col_info);
    }

    // 5.2 Views
    let views_query = r#"
        SELECT 
            c.relname AS view_name,
            pg_get_viewdef(c.oid, true) AS view_definition
        FROM 
            pg_class c
        JOIN 
            pg_namespace n ON n.oid = c.relnamespace
        WHERE 
            c.relkind = 'v'
            AND n.nspname = $1
        ORDER BY 
            view_name;
    "#;
    let view_rows = sqlx::query(views_query)
        .bind(schema_name)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

    struct ViewInfo {
        name: String,
        definition: String,
    }
    let mut views = Vec::new();
    for row in view_rows {
        let view_name: String = row.try_get("view_name").map_err(map_sqlx_error)?;
        let view_def: String = row.try_get("view_definition").map_err(map_sqlx_error)?;
        views.push(ViewInfo { name: view_name, definition: view_def });
    }

    // 5.3 Indexes
    let indexes_query = r#"
        SELECT 
            c.relname AS table_name,
            i.relname AS index_name,
            idx.indisunique AS is_unique,
            pg_get_indexdef(idx.indexrelid) AS index_definition
        FROM 
            pg_index idx
        JOIN 
            pg_class c ON c.oid = idx.indrelid
        JOIN 
            pg_class i ON i.oid = idx.indexrelid
        JOIN 
            pg_namespace n ON n.oid = c.relnamespace
        WHERE 
            n.nspname = $1
            AND idx.indisprimary = false
        ORDER BY 
            table_name, index_name;
    "#;
    let index_rows = sqlx::query(indexes_query)
        .bind(schema_name)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

    struct IndexInfo {
        name: String,
        is_unique: bool,
        definition: String,
    }
    let mut table_indexes: HashMap<String, Vec<IndexInfo>> = HashMap::new();
    for row in index_rows {
        let table_name: String = row.try_get("table_name").map_err(map_sqlx_error)?;
        let index_name: String = row.try_get("index_name").map_err(map_sqlx_error)?;
        let is_unique: bool = row.try_get("is_unique").map_err(map_sqlx_error)?;
        let index_def: String = row.try_get("index_definition").map_err(map_sqlx_error)?;

        table_indexes.entry(table_name).or_default().push(IndexInfo {
            name: index_name,
            is_unique,
            definition: index_def,
        });
    }

    // 5.4 Foreign Keys
    let fk_query = r#"
        SELECT
            con.conname AS constraint_name,
            rel.relname AS table_name,
            frel.relname AS foreign_table_name,
            pg_get_constraintdef(con.oid) AS constraint_definition
        FROM
            pg_constraint con
        JOIN
            pg_class rel ON rel.oid = con.conrelid
        JOIN
            pg_namespace ns ON ns.oid = rel.relnamespace
        JOIN
            pg_class frel ON frel.oid = con.confrelid
        WHERE
            con.contype = 'f'
            AND ns.nspname = $1
        ORDER BY 
            table_name, constraint_name;
    "#;
    let fk_rows = sqlx::query(fk_query)
        .bind(schema_name)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

    struct FkInfo {
        name: String,
        definition: String,
    }
    let mut table_fks: HashMap<String, Vec<FkInfo>> = HashMap::new();
    for row in fk_rows {
        let table_name: String = row.try_get("table_name").map_err(map_sqlx_error)?;
        let constraint_name: String = row.try_get("constraint_name").map_err(map_sqlx_error)?;
        let constraint_def: String =
            row.try_get("constraint_definition").map_err(map_sqlx_error)?;

        table_fks
            .entry(table_name)
            .or_default()
            .push(FkInfo { name: constraint_name, definition: constraint_def });
    }

    // 5.5 Check Constraints
    let check_query = r#"
        SELECT
            con.conname AS constraint_name,
            rel.relname AS table_name,
            pg_get_constraintdef(con.oid) AS constraint_definition
        FROM
            pg_constraint con
        JOIN
            pg_class rel ON rel.oid = con.conrelid
        JOIN
            pg_namespace ns ON ns.oid = rel.relnamespace
        WHERE
            con.contype = 'c'
            AND ns.nspname = $1
        ORDER BY 
            table_name, constraint_name;
    "#;
    let check_rows = sqlx::query(check_query)
        .bind(schema_name)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

    struct CheckInfo {
        name: String,
        definition: String,
    }
    let mut table_checks: HashMap<String, Vec<CheckInfo>> = HashMap::new();
    for row in check_rows {
        let table_name: String = row.try_get("table_name").map_err(map_sqlx_error)?;
        let constraint_name: String = row.try_get("constraint_name").map_err(map_sqlx_error)?;
        let constraint_def: String =
            row.try_get("constraint_definition").map_err(map_sqlx_error)?;

        table_checks
            .entry(table_name)
            .or_default()
            .push(CheckInfo { name: constraint_name, definition: constraint_def });
    }

    // 5.6 Passthrough Entities: FDWs & Publications
    let fdw_query = r#"
        SELECT 
            fdwname
        FROM 
            pg_foreign_data_wrapper
        ORDER BY 
            fdwname;
    "#;
    let fdw_rows = sqlx::query(fdw_query).fetch_all(&mut *tx).await.map_err(map_sqlx_error)?;

    let pub_query = r#"
        SELECT 
            pubname
        FROM 
            pg_publication
        ORDER BY 
            pubname;
    "#;
    // We catch the error if Publications system table doesn't exist or user lacks privileges
    let pub_rows = sqlx::query(pub_query).fetch_all(&mut *tx).await.unwrap_or_default();

    let mut passthroughs: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();

    for row in fdw_rows {
        let fdw_name: String = row.try_get("fdwname").map_err(map_sqlx_error)?;
        eprintln!("[WARNING] Untracked entity FDW '{}' will be registered as a passthrough in schema.lineage.json.", fdw_name);

        let meta = serde_json::json!({
            "name": fdw_name,
            "type": "foreign_data_wrapper"
        });
        let bytes = serde_json::to_vec(&meta).map_err(|e| e.to_string())?;
        passthroughs.insert(fdw_name, hex::encode(bytes));
    }

    for row in pub_rows {
        let pub_name: String = row.try_get("pubname").map_err(map_sqlx_error)?;
        eprintln!("[WARNING] Untracked entity Publication '{}' will be registered as a passthrough in schema.lineage.json.", pub_name);

        let meta = serde_json::json!({
            "name": pub_name,
            "type": "publication"
        });
        let bytes = serde_json::to_vec(&meta).map_err(|e| e.to_string())?;
        passthroughs.insert(pub_name, hex::encode(bytes));
    }

    // Commit Transaction
    tx.commit().await.map_err(map_sqlx_error)?;

    // 6. Mapping Phase: Generate schema.infra DDL content
    let mut dsl = String::new();
    dsl.try_reserve(table_order.len().saturating_mul(512)).map_err(|e| e.to_string())?;
    writeln!(&mut dsl, "# GRAV-001 Declarative Configuration").map_err(|e| e.to_string())?;
    writeln!(&mut dsl, "# Grammar Version: 1.0.0").map_err(|e| e.to_string())?;
    writeln!(&mut dsl, "# Target State Infrastructure Definitions\n").map_err(|e| e.to_string())?;

    for tbl in &table_order {
        writeln!(&mut dsl, "table \"{}\" {{", EscapedString(tbl)).map_err(|e| e.to_string())?;
        if let Some(cols) = tables.get(tbl) {
            for col in cols {
                let nullability = if col.nullable { "nullable" } else { "not null" };
                if let Some(ref def) = col.default_val {
                    writeln!(
                        &mut dsl,
                        "    column \"{}\" {} default {} {}",
                        EscapedString(&col.name),
                        col.col_type,
                        def,
                        nullability
                    )
                    .map_err(|e| e.to_string())?;
                } else {
                    writeln!(
                        &mut dsl,
                        "    column \"{}\" {} {}",
                        EscapedString(&col.name),
                        col.col_type,
                        nullability
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        }

        // Output indexes for this table
        if let Some(idxs) = table_indexes.get(tbl) {
            if !idxs.is_empty() {
                dsl.push('\n');
                for idx in idxs {
                    let unique_str = if idx.is_unique { " unique" } else { "" };
                    // Parse columns from definition
                    let cols_list = parse_index_columns(&idx.definition);
                    writeln!(
                        &mut dsl,
                        "    index \"{}\" ({}){}",
                        EscapedString(&idx.name),
                        cols_list,
                        unique_str
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        }

        // Output foreign keys for this table
        if let Some(fks) = table_fks.get(tbl) {
            if !fks.is_empty() {
                dsl.push('\n');
                for fk in fks {
                    // Normalize the FK definition: e.g. "FOREIGN KEY (user_id) REFERENCES users(id)"
                    let clean_def =
                        fk.definition.strip_prefix("FOREIGN KEY ").unwrap_or(&fk.definition);
                    writeln!(
                        &mut dsl,
                        "    foreign_key \"{}\" {}",
                        EscapedString(&fk.name),
                        clean_def
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        }

        // Output check constraints for this table
        if let Some(checks) = table_checks.get(tbl) {
            if !checks.is_empty() {
                dsl.push('\n');
                for check in checks {
                    writeln!(
                        &mut dsl,
                        "    check \"{}\" {}",
                        EscapedString(&check.name),
                        check.definition
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        }

        writeln!(&mut dsl, "}}\n").map_err(|e| e.to_string())?;
    }

    for view in &views {
        // Normalize newlines in view definition
        writeln!(&mut dsl, "view \"{}\" {{", EscapedString(&view.name))
            .map_err(|e| e.to_string())?;
        writeln!(&mut dsl, "    query = \"{}\"", NormalizedViewDef(&view.definition))
            .map_err(|e| e.to_string())?;
        writeln!(&mut dsl, "}}\n").map_err(|e| e.to_string())?;
    }

    // Write schema.infra
    let mut infra_file = File::create("schema.infra").map_err(|e| e.to_string())?;
    infra_file.write_all(dsl.as_bytes()).map_err(|e| e.to_string())?;

    // 7. Cryptographic handshake
    let hash_hex =
        <nacl_engine::LineageLedger as nacl_engine::LineageOrchestrator>::hash_schema(&dsl);

    // Update/Overwrite schema.lineage.json
    let epoch = nacl_engine::Epoch {
        id: 0,
        timestamp: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs()
            .try_into()
            .unwrap_or(0),
        parent_hash: "".to_string(),
        schema_hash: hash_hex,
        author_metadata: "bootstrap".to_string(),
        rename_mappings: vec![],
        passthrough_entities: passthroughs,
        emergency_bypass: None,
    };

    let ledger = nacl_engine::LineageLedger {
        lineage_version: "1.0".to_string(),
        governance_configuration: nacl_engine::GovernanceConfig {
            min_signatures_required: 0,
            trusted_admin_public_keys: vec![],
        },
        epochs: vec![epoch],
    };

    <nacl_engine::LineageLedger as nacl_engine::LineageOrchestrator>::save_ledger(
        &ledger,
        std::path::Path::new("schema.lineage.json"),
    )
    .map_err(|e| e.to_string())?;

    Ok(())
}

fn parse_index_columns(index_def: &str) -> String {
    if let Some(start) = index_def.rfind('(') {
        if let Some(end) = index_def.rfind(')') {
            if start < end {
                let start_plus_1 = start.saturating_add(1);
                if let Some(slice) = index_def.get(start_plus_1..end) {
                    return slice.trim().to_string();
                }
            }
        }
    }
    "".to_string()
}

fn verify_postgres_version(version_str: &str) -> Result<(), String> {
    if let Some(pos) = version_str.find("PostgreSQL ") {
        let pos_plus_11 = pos.saturating_add(11);
        if let Some(version_part) = version_str.get(pos_plus_11..) {
            let major_str: String =
                version_part.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(major) = major_str.parse::<u32>() {
                if major < 14 {
                    return Err(format!(
                        "Unsupported Version: PostgreSQL {} is older than mandated v14+",
                        major
                    ));
                }
                return Ok(());
            }
        }
    }
    Err("Unsupported Version: Could not determine PostgreSQL version from server".to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::pedantic)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_index_columns() {
        assert_eq!(
            parse_index_columns("CREATE INDEX idx_name ON tbl_name USING btree (col1, col2)"),
            "col1, col2"
        );
        assert_eq!(
            parse_index_columns("CREATE UNIQUE INDEX idx ON tbl USING btree (email DESC)"),
            "email DESC"
        );
        assert_eq!(parse_index_columns("CREATE INDEX idx ON tbl USING btree (a, b, c)"), "a, b, c");
        assert_eq!(parse_index_columns("invalid index definition"), "");
    }

    #[test]
    fn test_verify_postgres_version() {
        assert!(verify_postgres_version("PostgreSQL 14.2 on x86_64-pc-linux-gnu").is_ok());
        assert!(verify_postgres_version("PostgreSQL 15.0 on arm-apple-darwin").is_ok());
        assert!(verify_postgres_version("PostgreSQL 16.1").is_ok());

        let err1 = verify_postgres_version("PostgreSQL 13.5 on x86_64").unwrap_err();
        assert!(err1.contains("Unsupported Version: PostgreSQL 13"));

        let err2 = verify_postgres_version("PostgreSQL 12.1").unwrap_err();
        assert!(err2.contains("Unsupported Version: PostgreSQL 12"));

        assert!(verify_postgres_version("invalid version string").is_err());
    }
}
