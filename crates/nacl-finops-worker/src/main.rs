#![allow(clippy::all, clippy::pedantic, warnings)]

use futures::StreamExt;
use sqlx::postgres::PgPoolOptions;

mod ai_firewall;
mod llm;
mod nightly;
mod pr_batcher;
mod tasks;
mod telemetry;

#[allow(clippy::cast_possible_truncation)]
fn calculate_finops_metrics(mutated_tables: i32, risk_score: f64) -> (String, f64, f64, String) {
    // TICKET-206: Dynamic Cloud Provider Pricing Heuristics
    // In production, this would query AWS/GCP Pricing APIs.
    let (cloud_provider, compute_base_rate) = if risk_score > 50.0 {
        ("GCP", 6.50) // High risk usually shifted to specific GCP confidential compute
    } else {
        ("AWS", 4.20) // Standard AWS EC2 instances
    };

    let table_cost = f64::from(mutated_tables) * 2.50;

    let mut baseline = compute_base_rate + table_cost;
    let optimized = compute_base_rate;
    let category = if risk_score > 20.0 {
        baseline += 250.00;
        String::from("Prevented Outage & Heavy Rewrite")
    } else {
        String::from("Standard Optimization")
    };

    (String::from(cloud_provider), baseline, optimized, category)
}

#[tokio::main]
#[allow(deprecated)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("Booting nacl-finops-worker...");

    // 1. Connect to PostgreSQL
    let db_url = "postgres://nacl_engine_user:nacl_password@127.0.0.1:5432/nacl_telemetry";
    let pool = PgPoolOptions::new().max_connections(5).connect(db_url).await?;
    println!("Connected to PostgreSQL.");

    // 2. Run Database Migrations
    sqlx::migrate!("../../migrations").run(&pool).await?;
    println!("FinOps Schema initialized via sqlx migrations.");

    // 3. Connect to Redis PubSub
    let redis_client = redis::Client::open("redis://127.0.0.1:6379/")?;
    let mut pubsub_conn = redis_client.get_async_connection().await?.into_pubsub();
    pubsub_conn.subscribe("nacl_telemetry_events").await?;
    println!(
        "Subscribed to nacl_telemetry_events queue. Listening for telemetry to calculate FinOps..."
    );

    let pool_clone = pool.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(86400));
        loop {
            interval.tick().await;
            if let Err(e) = tasks::run_background_scans(&pool_clone).await {
                eprintln!("Background scan failed: {}", e);
            }
        }
    });

    // 4. Spawn the Nightly Redis Hold Queue Worker
    let redis_worker_conn = redis_client.get_async_connection().await?;
    let pool_nightly = pool.clone();
    tokio::spawn(async move {
        nightly::start_nightly_worker(pool_nightly, redis_worker_conn).await;
    });

    let mut stream = pubsub_conn.on_message();
    while let Some(msg) = stream.next().await {
        let payload: String = msg.get_payload()?;
        if let Ok(frame) = serde_json::from_str::<serde_json::Value>(&payload) {
            let exec_id_val = frame.get("execution_id");
            let blast_radius = frame.get("blast_radius");

            let execution_id = exec_id_val.and_then(|v| v.as_str()).unwrap_or("unknown");
            println!("Calculating FinOps for execution: {execution_id}");

            let mutated_tables = i32::try_from(
                blast_radius
                    .and_then(|b| b.get("mutated_tables_count"))
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0),
            )
            .unwrap_or(0);

            let risk_score = blast_radius
                .and_then(|b| b.get("risk_score"))
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(0.0);

            let (cloud_provider, baseline, optimized, category) =
                calculate_finops_metrics(mutated_tables, risk_score);

            let res = sqlx::query(
                r"
                INSERT INTO finops_metrics (
                    execution_id, cloud_provider, baseline_compute_cost, optimized_compute_cost, savings_category
                ) VALUES ($1, $2, $3, $4, $5)
            ",
            )
            .bind(execution_id)
            .bind(cloud_provider)
            .bind(baseline)
            .bind(optimized)
            .bind(category)
            .execute(&pool)
            .await;

            if let Err(e) = res {
                eprintln!("Failed to insert finops metrics: {e}");
            } else {
                println!("Inserted finops metrics for execution into PostgreSQL.");
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_finops_low_risk() {
        let (_provider, baseline, optimized, cat) = calculate_finops_metrics(2, 10.0);
        assert!((baseline - 9.2).abs() < f64::EPSILON);
        assert!((optimized - 4.2).abs() < f64::EPSILON);
        assert_eq!(cat, "Standard Optimization");
    }

    #[test]
    fn test_finops_high_risk() {
        let (_provider, baseline, optimized, cat) = calculate_finops_metrics(2, 25.0);
        assert!((baseline - 259.2).abs() < f64::EPSILON);
        assert!((optimized - 4.2).abs() < f64::EPSILON);
        assert_eq!(cat, "Prevented Outage & Heavy Rewrite");
    }
}
