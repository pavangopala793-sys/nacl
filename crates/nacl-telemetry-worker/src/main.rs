use futures::StreamExt;
use sqlx::postgres::PgPoolOptions;

#[tokio::main]
#[allow(deprecated)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("Booting nacl-telemetry-worker...");

    // 1. Connect to PostgreSQL
    let db_url = "postgres://nacl_engine_user:nacl_password@127.0.0.1:5432/nacl_telemetry";
    let pool = PgPoolOptions::new().max_connections(5).connect(db_url).await?;
    println!("Connected to PostgreSQL.");

    // 2. Initialize Schema
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS telemetry_logs (
            execution_id VARCHAR(255) PRIMARY KEY,
            timestamp_utc TIMESTAMPTZ NOT NULL,
            nacl_engine_version VARCHAR(50) NOT NULL,
            environment VARCHAR(50) NOT NULL,
            lineage_epoch_hash VARCHAR(255) NOT NULL,
            frontend_parse_us BIGINT NOT NULL,
            topological_sort_us BIGINT NOT NULL,
            ddl_generation_us BIGINT NOT NULL,
            total_compilation_us BIGINT NOT NULL,
            risk_level VARCHAR(50) NOT NULL,
            risk_score FLOAT NOT NULL,
            mutated_tables_count INT NOT NULL,
            heavy_rewrites_detected BOOLEAN NOT NULL,
            infrastructure_exclusive_locks JSONB NOT NULL
        );
    "#,
    )
    .execute(&pool)
    .await?;
    println!("Schema initialized.");

    // 3. Connect to Redis PubSub
    let redis_client = redis::Client::open("redis://127.0.0.1:6379/")?;
    let mut pubsub_conn = redis_client.get_async_connection().await?.into_pubsub();
    pubsub_conn.subscribe("nacl_telemetry_events").await?;
    println!("Subscribed to nacl_telemetry_events queue. Listening for telemetry...");

    let mut stream = pubsub_conn.on_message();
    while let Some(msg) = stream.next().await {
        let payload: String = msg.get_payload()?;
        if let Ok(frame) = serde_json::from_str::<serde_json::Value>(&payload) {
            println!("Received telemetry for execution: {}", frame["execution_id"]);

            // 4. Insert into PostgreSQL
            let res = sqlx::query(r#"
                INSERT INTO telemetry_logs (
                    execution_id, timestamp_utc, nacl_engine_version, environment, lineage_epoch_hash,
                    frontend_parse_us, topological_sort_us, ddl_generation_us, total_compilation_us,
                    risk_level, risk_score, mutated_tables_count, heavy_rewrites_detected, infrastructure_exclusive_locks
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
                ON CONFLICT (execution_id) DO NOTHING
            "#)
            .bind(frame["execution_id"].as_str().unwrap_or("unknown"))
            // Postgres timestamp format needs some parsing, we just cast it safely. We will use cast if needed, but sqlx handles string -> timestamptz mostly.
            // Wait, sqlx requires explicit chrono type for TIMESTAMPTZ. 
            // We'll parse it using chrono.
            .bind(chrono::DateTime::parse_from_rfc3339(frame["timestamp_utc"].as_str().unwrap_or("2026-01-01T00:00:00Z")).unwrap_or_default())
            .bind(frame["nacl_engine_version"].as_str().unwrap_or(""))
            .bind(frame["environment"].as_str().unwrap_or(""))
            .bind(frame["lineage_epoch_hash"].as_str().unwrap_or(""))
            .bind(frame["compiler_metrics"]["frontend_parse_us"].as_i64().unwrap_or(0))
            .bind(frame["compiler_metrics"]["topological_sort_us"].as_i64().unwrap_or(0))
            .bind(frame["compiler_metrics"]["ddl_generation_us"].as_i64().unwrap_or(0))
            .bind(frame["compiler_metrics"]["total_compilation_us"].as_i64().unwrap_or(0))
            .bind(frame["blast_radius"]["risk_level"].as_str().unwrap_or(""))
            .bind(frame["blast_radius"]["risk_score"].as_f64().unwrap_or(0.0))
            .bind(frame["blast_radius"]["mutated_tables_count"].as_i64().unwrap_or(0) as i32)
            .bind(frame["blast_radius"]["heavy_rewrites_detected"].as_bool().unwrap_or(false))
            .bind(frame["blast_radius"]["infrastructure_exclusive_locks"].clone())
            .execute(&pool)
            .await;

            if let Err(e) = res {
                eprintln!("Failed to insert telemetry: {}", e);
            } else {
                println!("Inserted telemetry for execution into PostgreSQL.");
            }
        }
    }

    Ok(())
}
