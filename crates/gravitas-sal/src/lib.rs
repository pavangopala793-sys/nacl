// gravitas-sal: Storage Abstraction Layer (SAL) containing abstract traits and mock virtualization boundaries.

use std::borrow::Cow;

#[derive(Debug, thiserror::Error)]
pub enum SalError {
    #[error("Database query failed: {0}")]
    QueryFailure(Cow<'static, str>),
}

pub trait StorageAbstraction {
    /// Executes a query string against the backing store.
    ///
    /// # Arguments
    ///
    /// * `query_string` - The query template to execute.
    ///
    /// # Errors
    ///
    /// Returns `Ok(String)` containing the serialized query result on success.
    /// Returns `Err(SalError)` if the query execution fails.
    fn query(&self, query_string: &str) -> Result<String, SalError>;

    /// Executes a parameterized query string against the backing store.
    ///
    /// # Arguments
    ///
    /// * `query_string` - The query template to execute.
    /// * `params` - The parameters to bind to the query template. Passing dynamic
    ///   data through parameters rather than string interpolation prevents injection attacks.
    ///
    /// # Errors
    ///
    /// Returns `Ok(String)` containing the serialized query result on success.
    /// Returns `Err(SalError)` if the query execution or parameter binding fails.
    fn query_with_params(&self, query_string: &str, params: &[&str]) -> Result<String, SalError> {
        if params.is_empty() {
            self.query(query_string)
        } else {
            Err(SalError::QueryFailure(Cow::Borrowed(
                "Parameterized queries are not supported by this storage backend",
            )))
        }
    }
}
