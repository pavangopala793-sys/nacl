// gravitas-sal: Storage Abstraction Layer (SAL) containing abstract traits and mock virtualization boundaries.

pub trait StorageAbstraction {
    fn query(&self, query_string: &str) -> Result<String, String>;
}
