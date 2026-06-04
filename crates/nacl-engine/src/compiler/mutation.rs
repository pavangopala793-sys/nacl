//! Deterministic Data Definition Language (DDL) Compilation Module.

use super::dialect::{ColumnType, DialectTranslator};

pub trait DdlCompiler<D: DialectTranslator> {
    #[must_use]
    fn compile(&self, dialect: &D) -> String {
        let mut script = String::new();
        self.compile_to(dialect, &mut script);
        script
    }

    fn compile_to(&self, dialect: &D, buffer: &mut String);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaMutation {
    CreateTable { name: String },
    DropTable { name: String },
    AddColumn { table_name: String, column_name: String, data_type: ColumnType },
    DropColumn { table_name: String, column_name: String },
}

impl SchemaMutation {
    #[must_use]
    pub fn blast_radius(&self) -> f64 {
        // Resource Criticality for database resources is Stateful (5.0)
        let resource_criticality = 5.0;

        let action_severity = match self {
            Self::CreateTable { .. } | Self::AddColumn { .. } => 1.0, // Create
            Self::DropTable { .. } | Self::DropColumn { .. } => 5.0,  // Delete
        };

        action_severity * resource_criticality
    }
}

impl<D: DialectTranslator> DdlCompiler<D> for SchemaMutation {
    fn compile_to(&self, dialect: &D, buffer: &mut String) {
        match self {
            Self::CreateTable { name } => {
                let safe_name = dialect.quote_identifier(name);
                buffer.push_str("CREATE TABLE ");
                buffer.push_str(&safe_name);
                buffer.push_str(" ();");
            }
            Self::DropTable { name } => {
                let safe_name = dialect.quote_identifier(name);
                buffer.push_str("DROP TABLE ");
                buffer.push_str(&safe_name);
                buffer.push(';');
            }
            Self::AddColumn { table_name, column_name, data_type } => {
                let safe_table = dialect.quote_identifier(table_name);
                let safe_column = dialect.quote_identifier(column_name);
                let translated_type = dialect.translate_type(data_type);
                buffer.push_str("ALTER TABLE ");
                buffer.push_str(&safe_table);
                buffer.push_str(" ADD COLUMN ");
                buffer.push_str(&safe_column);
                buffer.push(' ');
                buffer.push_str(&translated_type);
                buffer.push(';');
            }
            Self::DropColumn { table_name, column_name } => {
                let safe_table = dialect.quote_identifier(table_name);
                let safe_column = dialect.quote_identifier(column_name);
                buffer.push_str("ALTER TABLE ");
                buffer.push_str(&safe_table);
                buffer.push_str(" DROP COLUMN ");
                buffer.push_str(&safe_column);
                buffer.push(';');
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::dialect::PostgresDialect;

    #[test]
    fn test_schema_mutation_compile_pg() {
        let pg = PostgresDialect;

        let create = SchemaMutation::CreateTable { name: "users".to_string() };
        assert_eq!(create.compile(&pg), "CREATE TABLE \"users\" ();");

        let drop = SchemaMutation::DropTable { name: "drop\"me".to_string() };
        assert_eq!(drop.compile(&pg), "DROP TABLE \"drop\"\"me\";");

        let add_col = SchemaMutation::AddColumn {
            table_name: "orders".to_string(),
            column_name: "id".to_string(),
            data_type: ColumnType::Uuid,
        };
        assert_eq!(add_col.compile(&pg), "ALTER TABLE \"orders\" ADD COLUMN \"id\" UUID;");

        let drop_col = SchemaMutation::DropColumn {
            table_name: "orders".to_string(),
            column_name: "id".to_string(),
        };
        assert_eq!(drop_col.compile(&pg), "ALTER TABLE \"orders\" DROP COLUMN \"id\";");
    }
}
