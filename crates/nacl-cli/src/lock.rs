use deadpool_postgres::{Client, Pool};
use std::time::Duration;
use tokio::time::timeout;

// Deterministic FNV-1a 64-bit hash of "nacl::state_lock::global"
const NACL_LOCK_ID: i64 = 3_443_138_932_550_400_233;

pub struct StateLock {
    pub client: Option<Client>,
}

impl Drop for StateLock {
    fn drop(&mut self) {
        if let Some(client) = self.client.take() {
            tokio::spawn(async move {
                let _ = client.execute("SELECT pg_advisory_unlock($1)", &[&NACL_LOCK_ID]).await;
            });
        }
    }
}

#[allow(clippy::large_enum_variant)]
pub enum LockStatus {
    Acquired(StateLock),
    Timeout,
}

pub async fn acquire_state_lock(pool: &Pool, timeout_secs: u64) -> Result<LockStatus, String> {
    // Dedicate a standalone control connection out of the pool
    let client = pool
        .get()
        .await
        .map_err(|e| format!("Failed to pull control connection from pool: {:?}", e))?;

    println!("Waiting for state lock...");

    client
        .execute(&format!("SET statement_timeout = '{}ms'", timeout_secs.saturating_mul(1000)), &[])
        .await
        .map_err(|e| format!("Failed to set statement timeout: {}", e))?;

    let query_future = client.execute("SELECT pg_advisory_lock($1)", &[&NACL_LOCK_ID]);

    match timeout(Duration::from_secs(timeout_secs.saturating_add(2)), query_future).await {
        Ok(Ok(_)) => {
            println!("🟢 System state lock acquired successfully.");
            let _ = client.execute("RESET statement_timeout", &[]).await;
            Ok(LockStatus::Acquired(StateLock { client: Some(client) }))
        }
        Ok(Err(e)) => {
            // Check if it's a statement timeout (57014 - query_canceled)
            if let Some(db_err) = e.as_db_error() {
                if db_err.code().code() == "57014" {
                    return Ok(LockStatus::Timeout);
                }
            }
            if e.to_string().contains("canceling statement due to statement timeout") {
                return Ok(LockStatus::Timeout);
            }
            Err(format!("Query failed: {}", e))
        }
        Err(_) => Ok(LockStatus::Timeout),
    }
}
