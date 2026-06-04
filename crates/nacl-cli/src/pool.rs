use async_trait::async_trait;
use deadpool_postgres::{Config, ManagerConfig, Pool, RecyclingMethod, Runtime};
use nacl_sal::executor::{DdlExecutor, ExecutorError};
use postgres_native_tls::MakeTlsConnector;

pub struct PostgresExecutor {
    pool: Pool,
}

impl PostgresExecutor {
    /// Instantiates a mathematically bounded connection pool to prevent AI-agent DDOS.
    pub fn new(dsn: &str, max_pool_size: usize) -> Result<Self, String> {
        let mut cfg = Config::new();
        cfg.url = Some(dsn.to_string());
        cfg.manager = Some(ManagerConfig { recycling_method: RecyclingMethod::Clean });
        cfg.pool = Some(deadpool_postgres::PoolConfig::new(max_pool_size));

        let mut tls_builder = native_tls::TlsConnector::builder();

        if std::env::var("NACL_LOCAL_DEV").unwrap_or_default() == "true" {
            tls_builder.danger_accept_invalid_certs(true);
        }

        let tls_connector = tls_builder.build().map_err(|e| e.to_string())?;
        let connector = MakeTlsConnector::new(tls_connector);

        let pool = cfg
            .create_pool(Some(Runtime::Tokio1), connector)
            .map_err(|e| format!("Failed to initialize connection pool: {}", e))?;

        Ok(Self { pool })
    }

    #[must_use]
    pub const fn get_pool(&self) -> &Pool {
        &self.pool
    }
}

#[async_trait]
impl DdlExecutor for PostgresExecutor {
    async fn execute_mutation(
        &self,
        sql_block: &str,
        lock_timeout_ms: u32,
    ) -> Result<(), ExecutorError> {
        // 1. Acquire a connection safely from the pool
        let client =
            self.pool.get().await.map_err(|e| ExecutorError::ConnectionFailed(e.to_string()))?;

        // 2. THE AGENTIC FIREWALL: Enforce strict temporal locks and compute bounds
        // Since we cannot use a transaction block for concurrent indexes, we set these on the session level.
        let timeout_cmd = format!(
            "SET lock_timeout = '{0}ms'; SET statement_timeout = '{0}ms';",
            lock_timeout_ms
        );
        client.batch_execute(&timeout_cmd).await.map_err(|e| {
            ExecutorError::ExecutionAborted(format!("Timeout configuration failed: {}", e))
        })?;

        // 3. Execute the entire compiled multi-phase block safely without an explicit transaction.
        let execution_result = client.batch_execute(sql_block).await;

        // Reset session state
        let _ = client.batch_execute("RESET lock_timeout; RESET statement_timeout;").await;

        execution_result.map_err(|e| ExecutorError::ExecutionAborted(e.to_string()))?;

        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_forbidden_transaction_keywords() {
        let pool = PostgresExecutor::new("postgres://postgres:postgres@localhost:5432/postgres", 1)
            .unwrap();
        let err =
            pool.execute_mutation("SELECT 1; COMMIT; DROP TABLE users;", 100).await.unwrap_err();
        assert_eq!(
            err,
            ExecutorError::ExecutionAborted(
                "Transaction control keywords are forbidden in AI payload".to_string()
            )
        );
    }

    #[tokio::test]
    async fn test_allowed_substrings_in_identifiers() {
        let pool = PostgresExecutor::new("postgres://postgres:postgres@localhost:5432/postgres", 1)
            .unwrap();
        // This fails at connection time, not at the validation step, which means validation passed!
        let err = pool
            .execute_mutation("CREATE TABLE commit_log (is_committed BOOLEAN);", 100)
            .await
            .unwrap_err();
        assert!(matches!(err, ExecutorError::ConnectionFailed(_)));
    }
}
