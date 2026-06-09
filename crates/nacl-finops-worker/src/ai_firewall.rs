use sqlparser::ast::Statement;
use sqlparser::dialect::PostgreSqlDialect;
use sqlparser::parser::Parser;

/// The Auto-Correcting Firewall
/// Parses the LLM's raw DDL string.
/// 1. If it fails to parse, it aborts (Syntax Hallucination).
/// 2. If it is not a CREATE INDEX, it aborts.
/// 3. If it is a CREATE INDEX, it forcefully injects CONCURRENTLY to prevent table locks.
pub fn validate_and_correct_index(ddl: &str) -> Result<String, String> {
    let dialect = PostgreSqlDialect {};

    let mut ast =
        Parser::parse_sql(&dialect, ddl).map_err(|e| format!("Syntax Hallucination: {}", e))?;

    if ast.len() != 1 {
        return Err("LLM generated multiple statements, unsafe.".to_string());
    }

    let statement = ast.get_mut(0).ok_or_else(|| "Empty AST".to_string())?;

    match statement {
        Statement::CreateIndex(ref mut index_def) => {
            // Auto-correct to true to prevent production outages
            index_def.concurrently = true;
            Ok(statement.to_string())
        }
        _ => Err("LLM generated a non-index statement. Aborting for safety.".to_string()),
    }
}

#[allow(clippy::unwrap_used)]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_valid_index_auto_corrects_concurrently() {
        let input = "CREATE INDEX idx_users_email ON users(email);";
        let result = validate_and_correct_index(input).unwrap();
        // The parser normalizes output, but we can just check if CONCURRENTLY is in there
        assert!(result.to_uppercase().contains("CONCURRENTLY"));
    }

    #[test]
    fn test_invalid_syntax_is_rejected() {
        let input = "CREATE MAGICAL INDEX ON users(email);";
        let result = validate_and_correct_index(input);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Syntax Hallucination"));
    }

    #[test]
    fn test_dangerous_sql_is_rejected() {
        let input = "DROP TABLE users;";
        let result = validate_and_correct_index(input);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("non-index statement"));
    }

    #[test]
    fn test_multiple_statements_rejected() {
        let input = "CREATE INDEX idx ON t(c); DROP TABLE t;";
        let result = validate_and_correct_index(input);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("multiple statements"));
    }
}
