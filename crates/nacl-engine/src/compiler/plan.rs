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
}

impl ExecutionPlan {
    /// Initializes an empty execution plan.
    #[must_use]
    pub const fn new() -> Self {
        Self { mutations: Vec::new(), telemetry_json: None }
    }

    /// Appends a mutation to the end of the execution sequence.
    pub fn push(&mut self, mutation: SchemaMutation) {
        self.mutations.push(mutation);
    }

    /// Calculates the total blast radius score of this execution plan
    #[must_use]
    pub fn calculate_blast_radius(&self) -> f64 {
        self.mutations.iter().map(super::mutation::SchemaMutation::blast_radius).sum()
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
                | SchemaMutation::DropColumn { table_name, .. } => table_name.as_str(),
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
        script.push_str(&dialect.begin_transaction());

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
SET lock_timeout = '2s';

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
}
