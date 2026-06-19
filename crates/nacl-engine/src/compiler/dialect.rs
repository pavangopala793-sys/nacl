//! Database Dialect Translation Module.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColumnType {
    String(Option<u32>),
    Integer,
    BigInt,
    Boolean,
    Uuid,
}

pub trait DialectTranslator {
    #[must_use]
    fn translate_type(&self, col_type: &ColumnType) -> String;

    #[must_use]
    fn quote_identifier(&self, ident: &str) -> String;

    #[must_use]
    fn begin_transaction(&self) -> String;

    #[must_use]
    fn begin_transaction_with_timeout(&self, timeout_ms: u32) -> String;

    #[must_use]
    fn commit_transaction(&self) -> String;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct PostgresDialect;

impl DialectTranslator for PostgresDialect {
    fn translate_type(&self, col_type: &ColumnType) -> String {
        match col_type {
            ColumnType::String(Some(length)) => format!("VARCHAR({length})"),
            ColumnType::String(None) => String::from("TEXT"),
            ColumnType::Integer => String::from("INTEGER"),
            ColumnType::BigInt => String::from("BIGINT"),
            ColumnType::Boolean => String::from("BOOLEAN"),
            ColumnType::Uuid => String::from("UUID"),
        }
    }

    fn quote_identifier(&self, ident: &str) -> String {
        let escaped = ident.replace('"', "\"\"");
        format!("\"{escaped}\"")
    }

    fn begin_transaction(&self) -> String {
        self.begin_transaction_with_timeout(2000)
    }

    fn begin_transaction_with_timeout(&self, timeout_ms: u32) -> String {
        format!("BEGIN;\nSET lock_timeout = '{timeout_ms}ms';\n\n")
    }

    fn commit_transaction(&self) -> String {
        String::from("\nCOMMIT;\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pg_translate_type() {
        let pg = PostgresDialect;
        assert_eq!(pg.translate_type(&ColumnType::String(Some(255))), "VARCHAR(255)");
        assert_eq!(pg.translate_type(&ColumnType::String(None)), "TEXT");
        assert_eq!(pg.translate_type(&ColumnType::Integer), "INTEGER");
        assert_eq!(pg.translate_type(&ColumnType::BigInt), "BIGINT");
        assert_eq!(pg.translate_type(&ColumnType::Boolean), "BOOLEAN");
        assert_eq!(pg.translate_type(&ColumnType::Uuid), "UUID");
    }

    #[test]
    fn test_pg_quote_identifier() {
        let pg = PostgresDialect;
        assert_eq!(pg.quote_identifier("normal"), "\"normal\"");
        assert_eq!(pg.quote_identifier("with\"quote"), "\"with\"\"quote\"");
        assert_eq!(pg.quote_identifier("User Order"), "\"User Order\"");
    }
}
