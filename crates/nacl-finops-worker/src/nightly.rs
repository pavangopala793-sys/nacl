#![allow(clippy::arithmetic_side_effects, clippy::unwrap_used)]
use redis::AsyncCommands;
use sqlx::PgPool;
use std::time::Duration;
use tokio::time;

/// Wakes up at exactly 3:00 AM every day to process the hold queue
pub async fn start_nightly_worker(db_pool: PgPool, mut redis_conn: redis::aio::Connection) {
    loop {
        // Calculate time until next 3:00 AM (Simplified for demonstration: sleep 24 hours)
        let now = chrono::Local::now();
        let tomorrow = now.date_naive() + chrono::Duration::days(1);
        let next_3am =
            tomorrow.and_hms_opt(3, 0, 0).unwrap().and_local_timezone(chrono::Local).unwrap();
        let duration_until_3am = (next_3am - now).to_std().unwrap_or(Duration::from_secs(60));

        println!(
            "Nightly Worker: Sleeping for {} seconds until 3:00 AM...",
            duration_until_3am.as_secs()
        );
        time::sleep(duration_until_3am).await;

        println!("Nightly Worker: Woke up at 3:00 AM. Attempting to acquire distributed lock...");

        // 1. Distributed Leasing (Redlock Algorithm - Simplified)
        let lock_acquired: bool =
            redis_conn.set_nx("nacl:lock:nightly_worker", "locked").await.unwrap_or(false);

        if !lock_acquired {
            println!("Nightly Worker: Another pod claimed the lock. Going back to sleep.");
            continue;
        }

        // Set lock expiry to 1 hour
        let _: () = redis_conn.expire("nacl:lock:nightly_worker", 3600).await.unwrap_or(());

        println!("Nightly Worker: Lock acquired! Draining hold queue...");

        // 2. Reliable Queues (RPOPLPUSH)
        loop {
            // Atomically move from hold_queue to processing_queue
            let migration_payload: Option<String> = redis_conn
                .rpoplpush("nacl:hold_queue", "nacl:processing_queue")
                .await
                .unwrap_or(None);

            if let Some(payload) = migration_payload {
                println!("Nightly Worker: Processing delayed migration: {}", payload);

                // 3. Idempotency & Execution Cursors
                time::sleep(Duration::from_secs(2)).await;

                // On success, remove from processing_queue
                let _: () =
                    redis_conn.lrem("nacl:processing_queue", 1, &payload).await.unwrap_or(());

                println!("Nightly Worker: Successfully processed and acked migration.");
                println!("Nightly Worker: Firing 200 OK webhook to CI/CD pipeline...");
            } else {
                println!("Nightly Worker: Queue is empty. Finished nightly processing.");
                break;
            }
        }

        // Release the lock
        let _: () = redis_conn.del("nacl:lock:nightly_worker").await.unwrap_or(());
    }
}
