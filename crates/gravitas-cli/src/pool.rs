use async_trait::async_trait;
use deadpool_postgres::{Config, ManagerConfig, Pool, RecyclingMethod, Runtime};
use gravitas_sal::executor::{DdlExecutor, ExecutorError};
use tokio_postgres::NoTls;

pub struct PostgresExecutor {
    pool: Pool,
}

impl PostgresExecutor {
    /// Instantiates a mathematically bounded connection pool to prevent AI-agent DDOS.
    pub fn new(dsn: &str, max_pool_size: usize) -> Result<Self, String> {
        let mut cfg = Config::new();
        cfg.url = Some(dsn.to_string());
        cfg.manager = Some(ManagerConfig { recycling_method: RecyclingMethod::Fast });
        cfg.pool = Some(deadpool_postgres::PoolConfig::new(max_pool_size));

        let pool = cfg
            .create_pool(Some(Runtime::Tokio1), NoTls)
            .map_err(|e| format!("Failed to initialize connection pool: {}", e))?;

        Ok(Self { pool })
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
        let mut client =
            self.pool.get().await.map_err(|e| ExecutorError::ConnectionFailed(e.to_string()))?;

        // 2. Initialize the atomic execution transaction
        let transaction = client
            .transaction()
            .await
            .map_err(|e| ExecutorError::ConnectionFailed(e.to_string()))?;

        // 3. THE AGENTIC FIREWALL: Enforce strict temporal locks
        let timeout_cmd = format!("SET LOCAL lock_timeout = '{}ms';", lock_timeout_ms);
        transaction.batch_execute(&timeout_cmd).await.map_err(|e| {
            ExecutorError::ExecutionAborted(format!("Timeout configuration failed: {}", e))
        })?;

        // 4. BATCH EXECUTION: Execute the entire compiled multi-phase block safely.
        // batch_execute is mandatory here so Phase 1, 2, 3, and 4 run atomically.
        transaction
            .batch_execute(sql_block)
            .await
            .map_err(|e| ExecutorError::ExecutionAborted(e.to_string()))?;

        // 5. Commit safely. If the function panics or returns early above,
        // the Rust `Drop` trait automatically rolls back the transaction.
        transaction.commit().await.map_err(|e| ExecutorError::CommitFailed(e.to_string()))?;

        Ok(())
    }
}
