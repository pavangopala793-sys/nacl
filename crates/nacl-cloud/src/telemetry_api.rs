use axum::{extract::Query, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use sqlx::Row;

#[derive(Deserialize)]
pub struct PaginationQuery {
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Serialize)]
pub struct ExecutionRow {
    pub execution_id: String,
    pub timestamp: String,
    pub environment: String,
    pub risk_level: String,
    pub risk_score: f64,
    pub mutated_tables: i32,
    pub duration_us: i64,
}

#[derive(Serialize)]
pub struct ExecutionsResponse {
    pub data: Vec<ExecutionRow>,
    pub total_count: i64,
    pub page: i64,
    pub total_pages: i64,
}

#[derive(Serialize)]
pub struct PerformancePayload {
    run: String,
    parse: i64,
    sort: i64,
    ddl: i64,
}

#[derive(Serialize)]
pub struct RiskPayload {
    name: String,
    value: i64,
    fill: String,
}

#[derive(Serialize)]
pub struct TelemetryResponse {
    performance: Vec<PerformancePayload>,
    risk: Vec<RiskPayload>,
}

// In a real implementation, this would extract `State(state): State<AppState>`
// and query the Postgres database using `sqlx::query!`.
// For the MVP, we connect and return the aggregated data for the charts.
pub async fn handle_telemetry_aggregate(
) -> Result<Json<TelemetryResponse>, (StatusCode, &'static str)> {
    // 1. Connect to PostgreSQL (in production, use AppState pool)
    let db_url = "postgres://nacl_engine_user:nacl_password@127.0.0.1:5432/nacl_telemetry";
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect(db_url)
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database connection failed"))?;

    // 2. Fetch Performance Data (Average Latencies grouped by execution)
    let perf_rows: Vec<sqlx::postgres::PgRow> = sqlx::query(
        r#"
        SELECT 
            execution_id as run,
            AVG(frontend_parse_us)::BIGINT as parse,
            AVG(topological_sort_us)::BIGINT as sort,
            AVG(ddl_generation_us)::BIGINT as ddl
        FROM telemetry_logs
        GROUP BY execution_id
        ORDER BY MAX(timestamp_utc) DESC
        LIMIT 7
    "#,
    )
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    let mut performance_data = Vec::with_capacity(perf_rows.len());
    for row in perf_rows {
        performance_data.push(PerformancePayload {
            run: row.try_get::<String, _>("run").unwrap_or_default(),
            parse: row.try_get::<i64, _>("parse").unwrap_or(0),
            sort: row.try_get::<i64, _>("sort").unwrap_or(0),
            ddl: row.try_get::<i64, _>("ddl").unwrap_or(0),
        });
    }

    // 3. Fetch Risk Distribution Data
    let risk_rows: Vec<sqlx::postgres::PgRow> = sqlx::query(
        r#"
        SELECT risk_level, COUNT(*)::BIGINT as count 
        FROM telemetry_logs 
        GROUP BY risk_level
    "#,
    )
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    let mut risk_data = Vec::with_capacity(risk_rows.len());
    for row in risk_rows {
        let risk_level = row.try_get::<String, _>("risk_level").unwrap_or_default();
        let fill_color = match risk_level.as_str() {
            "Trivial" => "#10b981",
            "Moderate" => "#3b82f6",
            "High" => "#f59e0b",
            "Critical" => "#ef4444",
            _ => "#9ca3af",
        };
        risk_data.push(RiskPayload {
            name: risk_level,
            value: row.try_get::<i64, _>("count").unwrap_or(0),
            fill: fill_color.to_string(),
        });
    }

    Ok(Json(TelemetryResponse { performance: performance_data, risk: risk_data }))
}

pub async fn handle_telemetry_executions(
    Query(query): Query<PaginationQuery>,
) -> Result<Json<ExecutionsResponse>, (StatusCode, &'static str)> {
    let page = query.page.unwrap_or(1).max(1);
    let limit = query.limit.unwrap_or(20).clamp(1, 100);
    let offset = (page - 1) * limit;

    let db_url = "postgres://nacl_engine_user:nacl_password@127.0.0.1:5432/nacl_telemetry";
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect(db_url)
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database connection failed"))?;

    let count_row: sqlx::postgres::PgRow =
        sqlx::query("SELECT COUNT(*) as count FROM telemetry_logs")
            .fetch_one(&pool)
            .await
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Count query failed"))?;

    let total_count = count_row.try_get::<i64, _>("count").unwrap_or(0);
    let total_pages = (total_count as f64 / limit as f64).ceil() as i64;

    let rows: Vec<sqlx::postgres::PgRow> = sqlx::query(
        r#"
        SELECT 
            execution_id,
            timestamp_utc::text as timestamp,
            environment,
            risk_level,
            risk_score,
            mutated_tables_count,
            total_compilation_us
        FROM telemetry_logs
        ORDER BY timestamp_utc DESC
        LIMIT $1 OFFSET $2
    "#,
    )
    .bind(limit)
    .bind(offset)
    .fetch_all(&pool)
    .await
    .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Fetch query failed"))?;

    let mut data = Vec::with_capacity(rows.len());
    for row in rows {
        data.push(ExecutionRow {
            execution_id: row.try_get("execution_id").unwrap_or_default(),
            timestamp: row.try_get("timestamp").unwrap_or_default(),
            environment: row.try_get("environment").unwrap_or_default(),
            risk_level: row.try_get("risk_level").unwrap_or_default(),
            risk_score: row.try_get("risk_score").unwrap_or(0.0),
            mutated_tables: row.try_get("mutated_tables_count").unwrap_or(0),
            duration_us: row.try_get("total_compilation_us").unwrap_or(0),
        });
    }

    Ok(Json(ExecutionsResponse { data, total_count, page, total_pages }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_performance_payload_serialization() {
        let payload =
            PerformancePayload { run: "CLI-PLAN-123".to_string(), parse: 100, sort: 50, ddl: 200 };
        let serialized = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            serialized,
            json!({
                "run": "CLI-PLAN-123",
                "parse": 100,
                "sort": 50,
                "ddl": 200
            })
        );
    }

    #[test]
    fn test_risk_payload_serialization() {
        let payload =
            RiskPayload { name: "Critical".to_string(), value: 10, fill: "#ef4444".to_string() };
        let serialized = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            serialized,
            json!({
                "name": "Critical",
                "value": 10,
                "fill": "#ef4444"
            })
        );
    }

    #[test]
    fn test_telemetry_response_serialization() {
        let response = TelemetryResponse {
            performance: vec![PerformancePayload {
                run: "CLI-APPLY-999".to_string(),
                parse: 50,
                sort: 10,
                ddl: 20,
            }],
            risk: vec![RiskPayload {
                name: "Trivial".to_string(),
                value: 5,
                fill: "#10b981".to_string(),
            }],
        };
        let serialized = serde_json::to_value(&response).unwrap();
        assert_eq!(
            serialized,
            json!({
                "performance": [{
                    "run": "CLI-APPLY-999",
                    "parse": 50,
                    "sort": 10,
                    "ddl": 20
                }],
                "risk": [{
                    "name": "Trivial",
                    "value": 5,
                    "fill": "#10b981"
                }]
            })
        );
    }
}
