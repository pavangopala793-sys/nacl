// gravitas-sal: Storage Abstraction Layer (SAL) containing abstract traits and mock virtualization boundaries.

#[derive(Debug, thiserror::Error)]
pub enum SalError {
    #[error("Database query failed: {0}")]
    QueryFailure(String),
}

pub trait StorageAbstraction {
    /// Executes a given query string against the backing store.
    ///
    /// # Errors
    ///
    /// Returns an error message if the query execution fails.
    fn query(&self, query_string: &str) -> Result<String, SalError>;
}
