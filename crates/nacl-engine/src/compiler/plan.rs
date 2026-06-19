//! Deterministic Execution Plan Module.
//!
//! Orchestrates a sequence of logical schema mutations and compiles them
//! into a unified, transaction-safe database script with strict lock bounding.

use super::dialect::DialectTranslator;
use super::mutation::{DdlCompiler, SchemaMutation};

/// A sequential ledger of operations required to transition a database
/// from its current state to the desired topological graph state.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExecutionPlan {
    mutations: Vec<SchemaMutation>,
    pub telemetry_json: Option<String>,
    pub lock_timeout_ms: u32,
}

impl ExecutionPlan {
    /// Initializes an empty execution plan.
    #[must_use]
    pub const fn new() -> Self {
        Self { mutations: Vec::new(), telemetry_json: None, lock_timeout_ms: 2000 }
    }

    /// Appends a mutation to the end of the execution sequence.
    pub fn push(&mut self, mutation: SchemaMutation) {
        self.mutations.push(mutation);
    }

    /// Calculates the dynamic blast radius score of this execution plan using live database context
    #[allow(clippy::cast_precision_loss)]
    pub async fn calculate_blast_radius<S: nacl_sal::StorageAbstraction>(
        &self,
        storage: &S,
    ) -> Result<(f64, nacl_sal::TableContext), String> {
        let base_severity: f64 =
            self.mutations.iter().map(super::mutation::SchemaMutation::blast_radius).sum();

        if self.mutations.is_empty() {
            return Ok((0.0, nacl_sal::TableContext::default()));
        }

        let target_table = self
            .mutations
            .iter()
            .map(|m| match m {
                SchemaMutation::CreateTable { name } | SchemaMutation::DropTable { name } => {
                    name.clone()
                }
                SchemaMutation::AddColumn { table_name, .. }
                | SchemaMutation::DropColumn { table_name, .. }
                | SchemaMutation::ChunkedUpdate { table_name, .. } => table_name.clone(),
            })
            .next()
            .unwrap_or_default();

        if target_table.is_empty() {
            return Ok((base_severity, nacl_sal::TableContext::default()));
        }

        let Ok(stats) = storage.fetch_table_stats(&target_table).await else {
            // Fallback on network/query failure
            return Ok((base_severity * 1000.0, nacl_sal::TableContext::default()));
        };

        let mut dynamic_score = base_severity;

        // Pillar 1: Data Volume & Freshness
        if stats.are_stats_stale {
            dynamic_score *= 10.0;
        } else {
            let safe_rows = std::cmp::max(stats.row_count, 1) as f64;
            dynamic_score *= 1.0 + safe_rows.log10();
        }

        // Pillar 2: Operational Lock Contention
        if stats.has_active_locks {
            dynamic_score *= 100.0;
        }

        // Pillar 3: FinOps & Hardware Saturation (Free Disk Space)
        if stats.free_disk_space_mb < 1000 {
            dynamic_score *= 50.0; // Critical: Less than 1GB free
        } else if stats.free_disk_space_mb < 5000 {
            dynamic_score *= 5.0; // Warning: Less than 5GB free
        }

        // Pillar 4: Application Dependencies & Lag
        if stats.dependency_count > 0 {
            dynamic_score *= 1.0 + (stats.dependency_count as f64).log10();
        }
        if stats.replication_lag_ms > 1000 {
            dynamic_score *= 1.0 + (stats.replication_lag_ms as f64 / 1000.0).log10();
        }

        // Pillar 5: Historical Blast Radius
        if stats.has_recent_incidents {
            dynamic_score *= 20.0;
        }

        Ok((dynamic_score, stats))
    }

    /// Returns the number of tables being mutated
    #[must_use]
    pub fn created_or_dropped_tables_count(&self) -> usize {
        self.mutations
            .iter()
            .filter(|m| {
                matches!(m, SchemaMutation::CreateTable { .. } | SchemaMutation::DropTable { .. })
            })
            .count()
    }

    /// Checks if there are heavy rewrites (e.g. data type changes, though currently just mocked as false)
    #[must_use]
    pub const fn heavy_rewrites_detected(&self) -> bool {
        // Mock implementation for heavy rewrites
        false
    }

    /// Returns a list of infrastructure exclusive locks (table names)
    #[must_use]
    pub fn infrastructure_exclusive_locks(&self) -> std::collections::BTreeSet<&str> {
        self.mutations
            .iter()
            .map(|m| match m {
                SchemaMutation::CreateTable { name } | SchemaMutation::DropTable { name } => {
                    name.as_str()
                }
                SchemaMutation::AddColumn { table_name, .. }
                | SchemaMutation::DropColumn { table_name, .. }
                | SchemaMutation::ChunkedUpdate { table_name, .. } => table_name.as_str(),
            })
            .collect()
    }

    /// Compiles the execution plan into a single, transactional SQL string.
    ///
    /// Requires a specific `DialectTranslator` to ensure dialect-safe compilation.
    #[must_use]
    pub fn compile_transaction<D: DialectTranslator>(&self, dialect: &D) -> String {
        if self.mutations.is_empty() {
            return String::new();
        }

        // UAC COMPLIANCE: Linear memory allocation.
        // We pre-allocate a String buffer using with_capacity to avoid heap fragmentation
        // caused by iterative string concatenation.
        //
        // PRD COMPLIANCE: Strict 2-second lock timeout prepended to prevent
        // production reader queue backlogs during migrations.
        let mut script = String::with_capacity(1024);
        script.push_str(&dialect.begin_transaction_with_timeout(self.lock_timeout_ms));

        for mutation in &self.mutations {
            mutation.compile_to(dialect, &mut script);
            script.push('\n');
        }

        script.push_str(&dialect.commit_transaction());
        script
    }

    /// Compiles the execution plan into a single SQL string without transaction control blocks.
    /// This is required when passing the payload to an executor that natively wraps queries in transactions.
    #[must_use]
    pub fn compile_mutations<D: DialectTranslator>(&self, dialect: &D) -> String {
        if self.mutations.is_empty() {
            return String::new();
        }

        let mut script = String::with_capacity(1024);
        for mutation in &self.mutations {
            mutation.compile_to(dialect, &mut script);
            script.push('\n');
        }

        script
    }

    #[must_use]
    #[allow(clippy::redundant_closure_for_method_calls)]
    pub fn is_structural(&self) -> bool {
        self.mutations.iter().any(|m| m.is_structural())
    }

    #[must_use]
    pub fn render_diff(&self) -> String {
        use std::fmt::Write;
        if self.mutations.is_empty() {
            return String::from("  No changes detected.");
        }

        let mut diff = String::new();
        for mutation in &self.mutations {
            match mutation {
                SchemaMutation::CreateTable { name } => {
                    let _ = writeln!(diff, "  + CREATE Table '{name}'");
                }
                SchemaMutation::DropTable { name } => {
                    let _ = writeln!(diff, "  - DROP Table '{name}'");
                }
                SchemaMutation::AddColumn { table_name, column_name, .. } => {
                    let _ = writeln!(diff, "  + ADD Column '{column_name}' to '{table_name}'");
                }
                SchemaMutation::DropColumn { table_name, column_name } => {
                    let _ = writeln!(diff, "  - DROP Column '{column_name}' from '{table_name}'");
                }
                SchemaMutation::ChunkedUpdate { table_name, chunk_size } => {
                    let _ =
                        writeln!(diff, "  ~ CHUNKED UPDATE on '{table_name}' (Size: {chunk_size})");
                }
            }
        }
        let len = diff.trim_end().len();
        diff.truncate(len);
        diff
    }
}

// -----------------------------------------------------------------------------
// IN-FILE UAC VERIFICATION SUITE
// -----------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::dialect::{ColumnType, PostgresDialect};

    #[test]
    fn test_empty_plan_compiles_to_empty_string() {
        let plan = ExecutionPlan::new();
        let dialect = PostgresDialect;
        assert_eq!(plan.compile_transaction(&dialect), "");
    }

    #[test]
    fn test_transactional_compilation_sequence_with_lock_timeout() {
        let mut plan = ExecutionPlan::new();
        let dialect = PostgresDialect;

        // 1. Create the table
        plan.push(SchemaMutation::CreateTable { name: String::from("users") });

        // 2. Add a column (safely relying on the table's existence)
        plan.push(SchemaMutation::AddColumn {
            table_name: String::from("users"),
            column_name: String::from("email"),
            data_type: ColumnType::String(Some(255)),
        });

        let script = plan.compile_transaction(&dialect);

        // UAC COMPLIANCE: Validating the exact string output,
        // ensuring the BEGIN block and lock timeout are properly positioned.
        let expected_script = "\
BEGIN;
SET lock_timeout = '2000ms';

CREATE TABLE \"users\" ();
ALTER TABLE \"users\" ADD COLUMN \"email\" VARCHAR(255);

COMMIT;
";
        assert_eq!(script, expected_script);
    }

    #[test]
    fn test_compile_mutations() {
        let mut plan = ExecutionPlan::new();
        let dialect = PostgresDialect;
        assert_eq!(plan.compile_mutations(&dialect), "");

        plan.push(SchemaMutation::DropTable { name: String::from("users") });
        plan.push(SchemaMutation::DropColumn {
            table_name: String::from("posts"),
            column_name: String::from("id"),
        });

        let script = plan.compile_mutations(&dialect);
        assert_eq!(script, "DROP TABLE \"users\";\nALTER TABLE \"posts\" DROP COLUMN \"id\";\n");
    }

    #[test]
    fn test_render_diff() {
        let mut plan = ExecutionPlan::new();
        assert_eq!(plan.render_diff(), "  No changes detected.");

        plan.push(SchemaMutation::CreateTable { name: String::from("users") });
        plan.push(SchemaMutation::DropTable { name: String::from("users") });
        plan.push(SchemaMutation::AddColumn {
            table_name: String::from("users"),
            column_name: String::from("email"),
            data_type: ColumnType::String(Some(255)),
        });
        plan.push(SchemaMutation::DropColumn {
            table_name: String::from("users"),
            column_name: String::from("email"),
        });

        let diff = plan.render_diff();
        let expected = "  + CREATE Table 'users'\n  - DROP Table 'users'\n  + ADD Column 'email' to 'users'\n  - DROP Column 'email' from 'users'";
        assert_eq!(diff, expected);
    }

    #[test]
    fn test_execution_plan_is_structural() {
        let mut plan_non_structural = ExecutionPlan::new();
        plan_non_structural
            .push(SchemaMutation::ChunkedUpdate { table_name: "x".into(), chunk_size: 1 });
        assert!(!plan_non_structural.is_structural());

        let mut plan_structural = ExecutionPlan::new();
        plan_structural.push(SchemaMutation::CreateTable { name: "x".into() });
        assert!(plan_structural.is_structural());
    }
}
