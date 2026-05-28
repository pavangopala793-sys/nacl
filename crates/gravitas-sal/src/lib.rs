// gravitas-sal: Storage Abstraction Layer (SAL) containing abstract traits and mock virtualization boundaries.

pub trait StorageAbstraction {
    /// Executes a given query string against the backing store.
    ///
    /// # Errors
    ///
    /// Returns an error message if the query execution fails.
    fn query(&self, query_string: &str) -> Result<String, String>;
}
