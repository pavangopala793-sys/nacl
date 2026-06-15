#![allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss
)]

use chrono::Utc;
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;

struct SimpleRng {
    state: u64,
}

impl SimpleRng {
    const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u32(&mut self) -> u32 {
        self.state = self.state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.state >> 32) as u32
    }

    fn next_f64(&mut self) -> f64 {
        let val = self.next_u32();
        f64::from(val) / f64::from(u32::MAX)
    }

    fn choose<'a, T>(&mut self, choices: &'a [T]) -> &'a T {
        let idx = (self.next_u32() as usize) % choices.len();
        &choices[idx]
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();
    let db_url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "postgres://nacl_engine_user:nacl_password@127.0.0.1:5432/nacl_telemetry".to_string()
    });

    let interval_secs = std::env::var("SIMULATOR_INTERVAL_SECS")
        .unwrap_or_else(|_| "3".to_string())
        .parse::<u64>()
        .unwrap_or(3);

    println!("Starting Traffic Simulator inserting into: {db_url}");
    println!("Simulation interval: {interval_secs} seconds");

    let pool = PgPoolOptions::new().max_connections(2).connect(&db_url).await?;

    let mut rng = SimpleRng::new(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    );

    loop {
        let flag_row = sqlx::query("SELECT is_enabled FROM feature_flags WHERE flag_key = 'traffic_simulation_enabled'")
            .fetch_optional(&pool)
            .await;

        let enabled = match flag_row {
            Ok(Some(row)) => {
                use sqlx::Row;
                row.try_get::<bool, _>("is_enabled").unwrap_or(false)
            }
            _ => false,
        };

        if !enabled {
            println!("Traffic simulation is disabled via feature flag.");
            tokio::time::sleep(Duration::from_secs(interval_secs)).await;
            continue;
        }

        let execution_id = format!("exec_sim_{}", rng.next_u32());
        let now = Utc::now();
        let version = "v0.1.0";
        let envs = ["production", "staging", "development"];
        let environment = rng.choose(&envs);

        let mut epoch_bytes = [0u8; 8];
        for b in &mut epoch_bytes {
            *b = u8::try_from(rng.next_u32() & 0xFF).unwrap_or(0);
        }
        let lineage_epoch_hash = hex::encode(epoch_bytes);

        let parse_us = i64::from(rng.next_u32() % 4500 + 500);
        let sort_us = i64::from(rng.next_u32() % 900 + 100);
        let ddl_us = i64::from(rng.next_u32() % 7000 + 1000);
        let total_us = parse_us + sort_us + ddl_us + i64::from(rng.next_u32() % 200);

        let risk_score = rng.next_f64() * 10.0;
        let risk_level = if risk_score < 2.0 {
            "Trivial"
        } else if risk_score < 5.0 {
            "Moderate"
        } else if risk_score < 8.0 {
            "High"
        } else {
            "Critical"
        };

        let mutated_tables = i32::try_from(rng.next_u32() % 8 + 1).unwrap_or(1);
        let heavy_rewrite = rng.next_f64() > 0.8;

        let lock_choices =
            [r#"["users"]"#, r#"["orders", "payments"]"#, r#"["products", "inventory"]"#, r"[]"];
        let locks_str = rng.choose(&lock_choices);
        let locks: serde_json::Value =
            serde_json::from_str(locks_str).unwrap_or_else(|_| serde_json::Value::Array(vec![]));

        match sqlx::query(
            r"
            INSERT INTO telemetry_logs (
                execution_id, timestamp_utc, nacl_engine_version, environment, lineage_epoch_hash,
                frontend_parse_us, topological_sort_us, ddl_generation_us, total_compilation_us,
                risk_level, risk_score, mutated_tables_count, heavy_rewrites_detected, infrastructure_exclusive_locks
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
            "
        )
        .bind(&execution_id)
        .bind(now)
        .bind(version)
        .bind(environment)
        .bind(&lineage_epoch_hash)
        .bind(parse_us)
        .bind(sort_us)
        .bind(ddl_us)
        .bind(total_us)
        .bind(risk_level)
        .bind(risk_score)
        .bind(mutated_tables)
        .bind(heavy_rewrite)
        .bind(locks)
        .execute(&pool)
        .await {
            Ok(_) => println!("Simulated telemetry event inserted: {execution_id}"),
            Err(e) => eprintln!("Error inserting simulated event: {e}"),
        }

        tokio::time::sleep(Duration::from_secs(interval_secs)).await;
    }
}
