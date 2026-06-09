use redis::AsyncCommands;
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub trait LlmProvider: Send + Sync {
    /// Proposes an index generation script based on a slow query and schema.
    /// Returns the raw DDL string like "CREATE INDEX ... ON ..."
    fn propose_index(&self, query: &str, schema: &str) -> Result<String, String>;
}

pub struct MockLlmProvider;

impl LlmProvider for MockLlmProvider {
    fn propose_index(&self, query: &str, _schema: &str) -> Result<String, String> {
        // Return a mocked CREATE INDEX statement for testing
        let col_name = if query.contains("email") { "email" } else { "created_at" };
        Ok(format!("CREATE INDEX idx_mock_{} ON users({});", col_name, col_name))
    }
}

pub struct CachedLlmGateway {
    pub provider: Arc<dyn LlmProvider>,
    pub redis_conn: redis::aio::Connection,
}

impl CachedLlmGateway {
    pub fn new(provider: Arc<dyn LlmProvider>, redis_conn: redis::aio::Connection) -> Self {
        Self { provider, redis_conn }
    }

    pub async fn get_index_suggestion(
        &mut self,
        query: &str,
        schema: &str,
    ) -> Result<String, String> {
        let mut hasher = Sha256::new();
        hasher.update(query.as_bytes());
        let hash = hex::encode(hasher.finalize());

        // Check Redis cache to prevent burning API tokens
        let cache_key = format!("nacl:llm_cache:{}", hash);
        let cached_result: Option<String> = self.redis_conn.get(&cache_key).await.unwrap_or(None);

        if let Some(cached) = cached_result {
            println!("LLM Cache hit for query hash: {}", hash);
            return Ok(cached);
        }

        println!("LLM Cache miss. Querying LLM provider for hash: {}", hash);
        let suggestion = self.provider.propose_index(query, schema)?;

        // Store in cache for 7 days
        let _: () = self.redis_conn.set_ex(&cache_key, &suggestion, 604800).await.unwrap_or(());

        Ok(suggestion)
    }
}

#[allow(clippy::unwrap_used)]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mock_llm_provider() {
        let provider = MockLlmProvider;
        let result_email =
            provider.propose_index("SELECT * FROM users WHERE email = $1", "CREATE TABLE users");
        assert!(result_email.unwrap().contains("idx_mock_email"));

        let result_created = provider
            .propose_index("SELECT * FROM users ORDER BY created_at DESC", "CREATE TABLE users");
        assert!(result_created.unwrap().contains("idx_mock_created_at"));
    }

    #[tokio::test]
    async fn test_cached_llm_gateway() {
        // We attempt to connect to redis. If it fails, we ignore the test (soft fail)
        if let Ok(client) = redis::Client::open("redis://127.0.0.1:6379/") {
            if let Ok(conn) = client.get_async_connection().await {
                let provider = Arc::new(MockLlmProvider);
                let mut gateway = CachedLlmGateway::new(provider, conn);

                // First call: cache miss
                let res1 = gateway.get_index_suggestion("SELECT email FROM x", "SCHEMA").await;
                assert!(res1.is_ok());

                // Second call: cache hit
                let res2 = gateway.get_index_suggestion("SELECT email FROM x", "SCHEMA").await;
                assert!(res2.is_ok());
            }
        }
    }
}
