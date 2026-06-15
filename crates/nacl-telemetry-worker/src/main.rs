use futures::StreamExt;
use sqlx::postgres::PgPoolOptions;

#[tokio::main]
#[allow(deprecated)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("Booting nacl-telemetry-worker...");

    // 1. Connect to PostgreSQL
    dotenvy::dotenv().ok();
    let db_url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "postgres://nacl_engine_user:nacl_password@127.0.0.1:5432/nacl_telemetry".to_string()
    });
    let pool = PgPoolOptions::new().max_connections(5).connect(&db_url).await?;
    println!("Connected to PostgreSQL.");

    // 2. Run Database Migrations
    sqlx::migrate!("../../migrations").run(&pool).await?;
    println!("Schema initialized via sqlx migrations.");

    // 3. Connect to Redis PubSub
    let redis_url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379/".to_string());
    let redis_client = redis::Client::open(redis_url)?;
    let mut pubsub_conn = redis_client.get_async_connection().await?.into_pubsub();
    pubsub_conn.subscribe("nacl_telemetry_events").await?;
    println!("Subscribed to nacl_telemetry_events queue. Listening for telemetry...");

    let mut stream = pubsub_conn.on_message();
    while let Some(msg) = stream.next().await {
        let payload: String = msg.get_payload()?;
        if let Ok(frame) = serde_json::from_str::<serde_json::Value>(&payload) {
            let exec_id = frame.get("execution_id").and_then(|v| v.as_str()).unwrap_or("unknown");
            println!("Received telemetry for execution: {exec_id}");

            let comp_metrics = frame.get("compiler_metrics");
            let blast_radius = frame.get("blast_radius");

            let mutated_tables_count = i32::try_from(
                blast_radius
                    .and_then(|b| b.get("mutated_tables_count"))
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0),
            )
            .unwrap_or(0);

            let tenant_id = frame.get("tenant_id").and_then(|v| v.as_str()).unwrap_or("admin");

            // 4. Insert into PostgreSQL
            let res = sqlx::query(r"
                INSERT INTO telemetry_logs (
                    execution_id, timestamp_utc, nacl_engine_version, environment, lineage_epoch_hash,
                    frontend_parse_us, topological_sort_us, ddl_generation_us, total_compilation_us,
                    risk_level, risk_score, mutated_tables_count, heavy_rewrites_detected, infrastructure_exclusive_locks,
                    tenant_id
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
                ON CONFLICT (execution_id) DO NOTHING
            ")
            .bind(exec_id)
            .bind(chrono::DateTime::parse_from_rfc3339(frame.get("timestamp_utc").and_then(|v| v.as_str()).unwrap_or("2026-01-01T00:00:00Z")).unwrap_or_default())
            .bind(frame.get("nacl_engine_version").and_then(|v| v.as_str()).unwrap_or(""))
            .bind(frame.get("environment").and_then(|v| v.as_str()).unwrap_or(""))
            .bind(frame.get("lineage_epoch_hash").and_then(|v| v.as_str()).unwrap_or(""))
            .bind(comp_metrics.and_then(|m| m.get("frontend_parse_us")).and_then(serde_json::Value::as_i64).unwrap_or(0))
            .bind(comp_metrics.and_then(|m| m.get("topological_sort_us")).and_then(serde_json::Value::as_i64).unwrap_or(0))
            .bind(comp_metrics.and_then(|m| m.get("ddl_generation_us")).and_then(serde_json::Value::as_i64).unwrap_or(0))
            .bind(comp_metrics.and_then(|m| m.get("total_compilation_us")).and_then(serde_json::Value::as_i64).unwrap_or(0))
            .bind(blast_radius.and_then(|b| b.get("risk_level")).and_then(|v| v.as_str()).unwrap_or(""))
            .bind(blast_radius.and_then(|b| b.get("risk_score")).and_then(serde_json::Value::as_f64).unwrap_or(0.0))
            .bind(mutated_tables_count)
            .bind(blast_radius.and_then(|b| b.get("heavy_rewrites_detected")).and_then(serde_json::Value::as_bool).unwrap_or(false))
            .bind(blast_radius.and_then(|b| b.get("infrastructure_exclusive_locks")).unwrap_or(&serde_json::Value::Null).clone())
            .bind(tenant_id)
            .execute(&pool)
            .await;

            if let Err(e) = res {
                eprintln!("Failed to insert telemetry: {e}");
            } else {
                println!("Inserted telemetry for execution into PostgreSQL.");
            }
        }
    }

    Ok(())
}
