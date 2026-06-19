use async_trait::async_trait;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ExecutorError {
    #[error("Database connection acquisition failed: {0}")]
    ConnectionFailed(String),
    #[error("Transaction execution aborted (Lock Timeout / Syntax Error): {0}")]
    ExecutionAborted(String),
    #[error("Transaction commit failed: {0}")]
    CommitFailed(String),
}

/// The purely abstract execution trait.
/// The core engine will consume this without knowing it represents `PostgreSQL` over TCP.
#[async_trait]
pub trait DdlExecutor: Send + Sync {
    /// Executes a fully compiled, dialect-formatted SQL block inside a protected transaction.
    async fn execute_mutation(
        &self,
        tenant_id: &str,
        sql_block: &str,
        lock_timeout_ms: u32,
        max_retries: u32,
        _proof: crate::auth::SreAdminToken,
    ) -> Result<(), ExecutorError>;
}
