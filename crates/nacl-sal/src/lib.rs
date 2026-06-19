// nacl-sal: Storage Abstraction Layer (SAL) containing abstract traits and mock virtualization boundaries.

pub mod auth;
pub mod executor;

use std::borrow::Cow;

#[derive(Debug, thiserror::Error)]
pub enum SalError {
    #[error("Database query failed: {0}")]
    QueryFailure(Cow<'static, str>),
}

#[derive(Debug, Clone)]
pub struct TableContext {
    pub row_count: u64,
    pub has_active_locks: bool,
    pub dependency_count: u64,
    pub replication_lag_ms: u64,
    pub free_disk_space_mb: u64,
    pub has_recent_incidents: bool,
    pub are_stats_stale: bool,
}

impl Default for TableContext {
    fn default() -> Self {
        Self {
            row_count: 0,
            has_active_locks: false,
            dependency_count: 0,
            replication_lag_ms: 0,
            free_disk_space_mb: 10_000_000, // Safe high default for stateless runs (10 TB)
            has_recent_incidents: false,
            are_stats_stale: false,
        }
    }
}

#[async_trait::async_trait]
pub trait StorageAbstraction: Send + Sync {
    /// Executes a query string against the backing store.
    async fn query(&self, query_string: &str) -> Result<String, SalError>;

    /// Executes a parameterized query string against the backing store.
    async fn query_with_params(
        &self,
        query_string: &str,
        _params: &[&str],
    ) -> Result<String, SalError> {
        self.query(query_string).await
    }

    /// Fetches live multi-dimensional statistics for a specific table to calculate the Ultimate Context-Aware Blast Radius.
    async fn fetch_table_stats(&self, _table_name: &str) -> Result<TableContext, SalError> {
        // Default implementation for stateless scenarios
        Ok(TableContext::default())
    }
}
