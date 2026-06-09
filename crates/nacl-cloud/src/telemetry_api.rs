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
    pub cloud_provider: Option<String>,
    pub projected_annual_savings: Option<f64>,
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
pub struct FinOpsPayload {
    pub date: String,
    pub baseline: f64,
    pub optimized: f64,
}

#[derive(Serialize)]
pub struct VelocityPayload {
    pub date: String,
    pub autonomous: i64,
    pub manual: i64,
}

pub async fn handle_telemetry_performance(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
) -> Result<Json<Vec<PerformancePayload>>, (StatusCode, &'static str)> {
    let perf_rows: Vec<sqlx::postgres::PgRow> = sqlx::query(
        r"
        SELECT 
            execution_id as run,
            AVG(frontend_parse_us)::BIGINT as parse,
            AVG(topological_sort_us)::BIGINT as sort,
            AVG(ddl_generation_us)::BIGINT as ddl,
            AVG(total_compilation_us)::BIGINT as total
        FROM telemetry_logs
        GROUP BY execution_id
        ORDER BY MAX(timestamp_utc) DESC
        LIMIT 7
    ",
    )
    .fetch_all(&state.sqlx_pool)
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
    Ok(Json(performance_data))
}

pub async fn handle_telemetry_risk(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
) -> Result<Json<Vec<RiskPayload>>, (StatusCode, &'static str)> {
    let risk_rows: Vec<sqlx::postgres::PgRow> = sqlx::query(
        "SELECT risk_level, COUNT(*)::BIGINT as count FROM telemetry_logs GROUP BY risk_level",
    )
    .fetch_all(&state.sqlx_pool)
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
    Ok(Json(risk_data))
}

pub async fn handle_telemetry_velocity(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
) -> Result<Json<Vec<VelocityPayload>>, (StatusCode, &'static str)> {
    let rows: Vec<sqlx::postgres::PgRow> = sqlx::query(
        r"
        SELECT 
            TO_CHAR(timestamp_utc, 'Dy') as day,
            SUM(CASE WHEN risk_score <= 20.0 THEN 1 ELSE 0 END)::BIGINT as trivial,
            SUM(CASE WHEN risk_score > 20.0 AND risk_score <= 100.0 THEN 1 ELSE 0 END)::BIGINT as standard,
            SUM(CASE WHEN risk_score > 100.0 THEN 1 ELSE 0 END)::BIGINT as elevated
        FROM telemetry_logs
        GROUP BY day
        LIMIT 7
        ",
    )
    .fetch_all(&state.sqlx_pool)
    .await
    .unwrap_or_default();

    let mut data = Vec::new();
    for row in rows {
        data.push(VelocityPayload {
            date: row.try_get::<String, _>("day").unwrap_or_default(),
            autonomous: row.try_get::<i64, _>("autonomous").unwrap_or(0),
            manual: row.try_get::<i64, _>("manual").unwrap_or(0),
        });
    }
    data.reverse();
    Ok(Json(data))
}

pub async fn handle_telemetry_finops(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
) -> Result<Json<Vec<FinOpsPayload>>, (StatusCode, &'static str)> {
    let rows: Vec<sqlx::postgres::PgRow> = sqlx::query(
        r"
        SELECT 
            TO_CHAR(created_at, 'Dy') as day,
            SUM(baseline_compute_cost)::FLOAT as baseline,
            SUM(optimized_compute_cost)::FLOAT as optimized,
            SUM(total_savings_dollars)::FLOAT as savings
        FROM finops_metrics
        GROUP BY day
        LIMIT 7
        ",
    )
    .fetch_all(&state.sqlx_pool)
    .await
    .unwrap_or_default();

    let mut data = Vec::new();
    for row in rows {
        data.push(FinOpsPayload {
            date: row.try_get::<String, _>("day").unwrap_or_default(),
            baseline: row.try_get::<f64, _>("baseline").unwrap_or(0.0),
            optimized: row.try_get::<f64, _>("optimized").unwrap_or(0.0),
        });
    }
    data.reverse();
    Ok(Json(data))
}

pub async fn handle_telemetry_executions(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    Query(query): Query<PaginationQuery>,
) -> Result<Json<ExecutionsResponse>, (StatusCode, &'static str)> {
    let page = query.page.unwrap_or(1).max(1);
    let limit = query.limit.unwrap_or(20).clamp(1, 100);
    #[allow(clippy::arithmetic_side_effects)]
    let offset = (page - 1) * limit;

    let count_row: sqlx::postgres::PgRow =
        sqlx::query("SELECT COUNT(*) as count FROM telemetry_logs")
            .fetch_one(&state.sqlx_pool)
            .await
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Count query failed"))?;

    let total_count = count_row.try_get::<i64, _>("count").unwrap_or(0);
    #[allow(clippy::cast_precision_loss)]
    #[allow(clippy::cast_possible_truncation)]
    let total_pages = (total_count as f64 / limit as f64).ceil() as i64;

    let rows: Vec<sqlx::postgres::PgRow> = sqlx::query(
        "SELECT 
            t.execution_id,
            t.timestamp_utc::text as timestamp,
            t.environment,
            t.total_compilation_us,
            t.risk_level,
            t.risk_score,
            t.mutated_tables_count,
            t.heavy_rewrites_detected,
            f.cloud_provider,
            f.projected_annual_savings::FLOAT
        FROM telemetry_logs t
        LEFT JOIN finops_metrics f ON t.execution_id = f.execution_id
        ORDER BY t.timestamp_utc DESC
        LIMIT $1 OFFSET $2
    ",
    )
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.sqlx_pool)
    .await
    .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Fetch query failed "))?;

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
            cloud_provider: row.try_get("cloud_provider").unwrap_or(None),
            projected_annual_savings: row.try_get("projected_annual_savings").unwrap_or(None),
        });
    }

    Ok(Json(ExecutionsResponse { data, total_count, page, total_pages }))
}
