use deadpool_postgres::{Client, Pool};
use std::time::Duration;
use tokio::time::timeout;

// Deterministic FNV-1a 64-bit hash of "nacl::state_lock::global"
const NACL_LOCK_ID: i64 = 3_443_138_932_550_400_233;

#[allow(clippy::large_enum_variant)]
pub enum LockStatus {
    Acquired(Client),
    Timeout,
}

pub async fn acquire_state_lock(pool: &Pool, timeout_secs: u64) -> Result<LockStatus, String> {
    // Dedicate a standalone control connection out of the pool
    let client = pool
        .get()
        .await
        .map_err(|e| format!("Failed to pull control connection from pool: {:?}", e))?;

    println!("Waiting for state lock...");

    let query_future = client.execute("SELECT pg_advisory_lock($1)", &[&NACL_LOCK_ID]);

    match timeout(Duration::from_secs(timeout_secs), query_future).await {
        Ok(Ok(_)) => {
            println!("🟢 System state lock acquired successfully.");
            Ok(LockStatus::Acquired(client))
        }
        Ok(Err(e)) => Err(format!("Query failed: {}", e)),
        Err(_) => Ok(LockStatus::Timeout),
    }
}
