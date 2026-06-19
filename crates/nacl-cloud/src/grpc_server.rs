#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::redundant_closure_for_method_calls,
    clippy::uninlined_format_args,
    clippy::manual_string_new,
    clippy::collapsible_match,
    clippy::pedantic
)]

use tonic::{Request, Response, Status};
use tracing::instrument;
use nacl_proto::v1::engine_service_server::EngineService;
use nacl_proto::v1::{
    CompileSchemaRequest, CompileSchemaResponse,
    LintSchemaRequest, LintSchemaResponse,
    VerifySafetyRequest, VerifySafetyResponse,
    CompilerSpans
};

pub struct NaclEngineServer {
    pool: sqlx::PgPool,
}

impl NaclEngineServer {
    pub fn new(pool: sqlx::PgPool) -> Self {
        Self { pool }
    }
}

pub struct SqlxStorage {
    pool: sqlx::PgPool,
}

#[tonic::async_trait]
impl nacl_sal::StorageAbstraction for SqlxStorage {
    async fn query(&self, query_string: &str) -> Result<String, nacl_sal::SalError> {
        let row: (Option<String>,) = sqlx::query_as("SELECT CAST(($1) AS TEXT)")
            .bind(query_string)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| nacl_sal::SalError::QueryFailure(std::borrow::Cow::Owned(e.to_string())))?;
        Ok(row.0.unwrap_or_default())
    }

    async fn fetch_table_stats(&self, table_name: &str) -> Result<nacl_sal::TableContext, nacl_sal::SalError> {
        let row_count_res: Result<(i64,), _> = sqlx::query_as(
            "SELECT reltuples::bigint FROM pg_class WHERE relname = $1"
        )
        .bind(table_name)
        .fetch_one(&self.pool)
        .await;

        let row_count = row_count_res.map(|r| r.0 as u64).unwrap_or(0);

        let locks_res: Result<(bool,), _> = sqlx::query_as(
            "SELECT EXISTS(SELECT 1 FROM pg_locks l JOIN pg_class c ON l.relation = c.oid WHERE c.relname = $1)"
        )
        .bind(table_name)
        .fetch_one(&self.pool)
        .await;

        let has_active_locks = locks_res.map(|r| r.0).unwrap_or(false);
        let free_disk_space_mb = 10_000;

        Ok(nacl_sal::TableContext {
            row_count,
            has_active_locks,
            dependency_count: 0,
            replication_lag_ms: 0,
            free_disk_space_mb,
            has_recent_incidents: false,
            are_stats_stale: false,
        })
    }
}

fn parse_ddl_to_mutations(raw_ddl: &str) -> Vec<nacl_engine::compiler::mutation::SchemaMutation> {
    use sqlparser::dialect::PostgreSqlDialect;
    use sqlparser::parser::Parser;
    use sqlparser::ast::{Statement, AlterTableOperation};
    use nacl_engine::compiler::mutation::SchemaMutation;
    use nacl_engine::compiler::dialect::ColumnType;

    let dialect = PostgreSqlDialect {};
    let mut mutations = Vec::new();

    if let Ok(ast) = Parser::parse_sql(&dialect, raw_ddl) {
        for stmt in ast {
            match stmt {
                Statement::CreateTable(create_table) => {
                    let name_str = create_table.name.to_string();
                    mutations.push(SchemaMutation::CreateTable { name: name_str });
                }
                Statement::Drop { object_type, names, .. } => {
                    if object_type == sqlparser::ast::ObjectType::Table {
                        for name in names {
                            mutations.push(SchemaMutation::DropTable { name: name.to_string() });
                        }
                    }
                }
                Statement::AlterTable(alter_table) => {
                    let table_name = alter_table.name.to_string();
                    for op in alter_table.operations {
                        match op {
                            AlterTableOperation::AddColumn { column_def, .. } => {
                                let column_name = column_def.name.to_string();
                                let data_type = ColumnType::String(None);
                                mutations.push(SchemaMutation::AddColumn {
                                    table_name: table_name.clone(),
                                    column_name,
                                    data_type,
                                });
                            }
                            AlterTableOperation::DropColumn { column_names, .. } => {
                                for col_name in column_names {
                                    mutations.push(SchemaMutation::DropColumn {
                                        table_name: table_name.clone(),
                                        column_name: col_name.to_string(),
                                    });
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
    
    if mutations.is_empty() {
        for line in raw_ddl.lines() {
            let line_trimmed = line.trim();
            if line_trimmed.is_empty() || line_trimmed.starts_with("--") {
                continue;
            }
            let line_upper = line_trimmed.to_uppercase();
            if line_upper.starts_with("CREATE TABLE") {
                let parts: Vec<&str> = line_trimmed.split_whitespace().collect();
                if parts.len() >= 3 {
                    let name = parts[2].trim_matches(|c| c == '(' || c == ')' || c == ';' || c == '"' || c == '\'');
                    if !name.is_empty() {
                        mutations.push(SchemaMutation::CreateTable { name: name.to_string() });
                    }
                }
            } else if line_upper.starts_with("DROP TABLE") {
                let parts: Vec<&str> = line_trimmed.split_whitespace().collect();
                if parts.len() >= 3 {
                    let name = parts[2].trim_matches(|c| c == ';' || c == '"' || c == '\'');
                    if !name.is_empty() {
                        mutations.push(SchemaMutation::DropTable { name: name.to_string() });
                    }
                }
            } else if line_upper.contains("ADD COLUMN") || line_upper.contains("ADD") {
                let parts: Vec<&str> = line_trimmed.split_whitespace().collect();
                if parts.len() >= 4 && parts[0].to_uppercase() == "ALTER" && parts[1].to_uppercase() == "TABLE" {
                    let table_name = parts[2].trim_matches(|c| c == '"' || c == '\'').to_string();
                    if let Some(pos) = parts.iter().position(|&x| x.to_uppercase() == "ADD") {
                        let col_idx = if parts.get(pos + 1).map(|&x| x.to_uppercase()) == Some("COLUMN".to_string()) {
                            pos + 2
                        } else {
                            pos + 1
                        };
                        if let Some(col_name) = parts.get(col_idx) {
                            let column_name = col_name.trim_matches(|c| c == '"' || c == '\'' || c == ';').to_string();
                            mutations.push(SchemaMutation::AddColumn {
                                table_name,
                                column_name,
                                data_type: ColumnType::String(None),
                            });
                        }
                    }
                }
            } else if line_upper.contains("DROP COLUMN") {
                let parts: Vec<&str> = line_trimmed.split_whitespace().collect();
                if parts.len() >= 5 && parts[0].to_uppercase() == "ALTER" && parts[1].to_uppercase() == "TABLE" {
                    let table_name = parts[2].trim_matches(|c| c == '"' || c == '\'').to_string();
                    if let Some(pos) = parts.iter().position(|&x| x.to_uppercase() == "DROP") {
                        let col_idx = if parts.get(pos + 1).map(|&x| x.to_uppercase()) == Some("COLUMN".to_string()) {
                            pos + 2
                        } else {
                            pos + 1
                        };
                        if let Some(col_name) = parts.get(col_idx) {
                            let column_name = col_name.trim_matches(|c| c == '"' || c == '\'' || c == ';').to_string();
                            mutations.push(SchemaMutation::DropColumn {
                                table_name,
                                column_name,
                            });
                        }
                    }
                }
            }
        }
    }

    mutations
}

#[tonic::async_trait]
impl EngineService for NaclEngineServer {
    #[instrument(skip(self, request), fields(tenant_id = ?request.get_ref().tenant_id))]
    async fn compile_schema(
        &self,
        request: Request<CompileSchemaRequest>,
    ) -> Result<Response<CompileSchemaResponse>, Status> {
        let req = request.into_inner();
        let schema_content = req.schema_content.clone();
        let environment = req.environment.clone();
        let execution_id = uuid::Uuid::new_v4().to_string();
        let lineage_epoch_hash = "genesis".to_string();

        let settings = req.settings.as_ref();
        let padding_enabled = settings.map(|s| s.padding_enabled).unwrap_or(true);
        let chunking_enabled = settings.map(|s| s.chunking_enabled).unwrap_or(true);
        let default_chunk_size = settings.map(|s| {
            if s.default_chunk_size <= 0 {
                5000
            } else {
                s.default_chunk_size as usize
            }
        }).unwrap_or(5000);
        let lock_timeout_ms = settings.map(|s| {
            if s.lock_timeout_ms <= 0 {
                2000
            } else {
                s.lock_timeout_ms as u32
            }
        }).unwrap_or(2000);

        let execution_id_clone = execution_id.clone();
        let compile_task = tokio::task::spawn_blocking(move || {
            let runtime = tokio::runtime::Handle::current();
            runtime.block_on(async {
                let engine = nacl_engine::NaclEngine::<nacl_engine::StatelessStorage>::default();
                engine.plan(
                    &schema_content,
                    &execution_id_clone,
                    &environment,
                    &lineage_epoch_hash,
                    padding_enabled,
                    chunking_enabled,
                    default_chunk_size,
                    lock_timeout_ms,
                ).await
            })
        }).await;

        let plan_result = match compile_task {
            Ok(res) => res,
            Err(e) => return Err(Status::internal(format!("Internal compilation task join failed: {e}")))
        };

        match plan_result {
            Ok(plan) => {
                let ddl = plan.compile_mutations(&nacl_engine::compiler::dialect::PostgresDialect {});
                
                let mut reclaimed = 0u64;
                let mut spans = None;
                if let Some(ref json_str) = plan.telemetry_json {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) {
                        reclaimed = val.get("reclaimed_bytes").and_then(|v| v.as_u64()).unwrap_or(0);
                        if let Some(metrics) = val.get("compiler_metrics") {
                            spans = Some(CompilerSpans {
                                frontend_parse_us: metrics.get("frontend_parse_us").and_then(|v| v.as_u64()).unwrap_or(0),
                                topological_sort_us: metrics.get("topological_sort_us").and_then(|v| v.as_u64()).unwrap_or(0),
                                ddl_generation_us: metrics.get("ddl_generation_us").and_then(|v| v.as_u64()).unwrap_or(0),
                                total_compilation_us: metrics.get("total_compilation_us").and_then(|v| v.as_u64()).unwrap_or(0),
                            });
                        }
                    }
                }

                Ok(Response::new(CompileSchemaResponse {
                    execution_id,
                    compiled_ddl: ddl,
                    reclaimed_bytes: reclaimed,
                    spans,
                }))
            }
            Err(e) => Err(Status::invalid_argument(format!("Failed to compile/plan schema: {e}")))
        }
    }

    #[instrument(skip(self, request))]
    async fn lint_schema(
        &self,
        request: Request<LintSchemaRequest>,
    ) -> Result<Response<LintSchemaResponse>, Status> {
        let req = request.into_inner();
        let schema_content = req.schema_content.clone();

        let lint_task = tokio::task::spawn_blocking(move || {
            let tokenizer = nacl_engine::compiler::tokenizer::Tokenizer::new(&schema_content);
            let mut parser = nacl_engine::compiler::parser::Parser::new(tokenizer, 100);
            let _ = parser.parse_schema();
            parser.finish(vec![]).errors
        }).await;

        let errors = match lint_task {
            Ok(res) => res,
            Err(e) => return Err(Status::internal(format!("Internal lint task join failed: {e}")))
        };

        let mut pb_errors = Vec::new();
        for err in errors {
            pb_errors.push(nacl_proto::v1::ValidationError {
                severity: "ERROR".to_string(),
                message: format!("{:?}", err),
                line_number: 1, // Parser errors can have custom locations
                column_name: "".to_string(),
            });
        }

        let has_errors = !pb_errors.is_empty();
        Ok(Response::new(LintSchemaResponse {
            has_errors,
            errors: pb_errors,
        }))
    }

    async fn verify_safety(
        &self,
        request: Request<VerifySafetyRequest>,
    ) -> Result<Response<VerifySafetyResponse>, Status> {
        let req = request.into_inner();
        let raw_ddl = req.raw_ddl;

        let storage = SqlxStorage { pool: self.pool.clone() };

        let mutations = parse_ddl_to_mutations(&raw_ddl);

        let mut plan = nacl_engine::compiler::plan::ExecutionPlan::new();
        for mutation in mutations {
            plan.push(mutation);
        }

        match plan.calculate_blast_radius(&storage).await {
            Ok((score, _stats)) => {
                let score = score.clamp(0.0, 10.0);
                let risk_level = if score < 2.0 {
                    "TRIVIAL".to_string()
                } else if score < 5.0 {
                    "MODERATE".to_string()
                } else if score < 8.0 {
                    "HIGH".to_string()
                } else {
                    "CRITICAL".to_string()
                };

                let heavy_rewrites_detected = plan.heavy_rewrites_detected();
                let exclusive_locks = plan.infrastructure_exclusive_locks()
                    .into_iter()
                    .map(|s| s.to_string())
                    .collect();

                Ok(Response::new(VerifySafetyResponse {
                    risk_level,
                    risk_score: score,
                    heavy_rewrites_detected,
                    exclusive_locks,
                }))
            }
            Err(e) => Err(Status::internal(format!("Failed to calculate blast radius: {e}")))
        }
    }
}
