use deadpool_postgres::{Client, Pool};
use std::time::Duration;
use tokio::time::sleep;

// Deterministic FNV-1a 64-bit hash of "nacl::state_lock::global"
const NACL_LOCK_ID: i64 = 3_443_138_932_550_400_233;

#[allow(clippy::large_enum_variant)]
pub enum LockStatus {
    Acquired(Client),
    Timeout,
}

pub async fn acquire_state_lock(pool: &Pool, max_retries: u32) -> Result<LockStatus, String> {
    let mut current_retry = 0;
    let mut delay = Duration::from_secs(1);

    // Dedicate a standalone control connection out of the pool
    let client = pool
        .get()
        .await
        .map_err(|e| format!("Failed to pull control connection from pool: {:?}", e))?;

    while current_retry < max_retries {
        let row = client
            .query_one("SELECT pg_try_advisory_lock($1)", &[&NACL_LOCK_ID])
            .await
            .map_err(|e| format!("Query failed: {}", e))?;

        let is_locked: bool = row.get(0);

        if is_locked {
            println!("🟢 System state lock acquired successfully.");
            return Ok(LockStatus::Acquired(client));
        }

        current_retry = current_retry.saturating_add(1);
        println!(
            "[!] Active operation detected. Waiting for state lock... (Attempt {}/{})",
            current_retry, max_retries
        );

        sleep(delay).await;
        // Exponential backoff capped at 30 seconds max interval
        delay = std::cmp::min(delay.saturating_mul(2), Duration::from_secs(30));
    }

    Ok(LockStatus::Timeout)
}
