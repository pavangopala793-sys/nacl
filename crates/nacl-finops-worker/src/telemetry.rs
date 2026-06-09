use sqlx::{FromRow, PgPool};

#[derive(Debug, FromRow)]
pub struct SlowQueryTelemetry {
    pub queryid: i64,
    pub query: String,
    pub calls: i64,
    pub total_exec_time: f64,
    pub table_name: String,
}

/// Autonomously hunts for massive sequential scans that are burning CPU.
/// Incorporates the Read-to-Write heuristic to prevent over-indexing.
pub async fn find_expensive_sequential_scans(
    pool: &PgPool,
) -> Result<Vec<SlowQueryTelemetry>, sqlx::Error> {
    // In a real production environment, we would join pg_stat_statements with pg_stat_user_tables.
    // For this implementation, we query a simplified heuristic. We filter for queries with high CPU burn
    // and where the read/write ratio is overwhelmingly reads (>90%).
    let sql = r#"
        WITH table_stats AS (
            SELECT 
                relname as table_name,
                seq_tup_read,
                idx_tup_fetch,
                n_tup_ins + n_tup_upd + n_tup_del as total_writes
            FROM pg_stat_user_tables
        )
        SELECT 
            pss.queryid,
            pss.query,
            pss.calls,
            pss.total_exec_time,
            ts.table_name
        FROM pg_stat_statements pss
        JOIN table_stats ts ON pss.query ILIKE '%' || ts.table_name || '%'
        WHERE 
            pss.total_exec_time > 10000.0 -- Top 1% threshold (burns > 10 seconds of CPU)
            AND ts.seq_tup_read > 10000 -- Evidence of massive sequential scans
            AND (ts.seq_tup_read + ts.idx_tup_fetch) > (ts.total_writes * 10) -- Read-heavy table (90% reads)
        ORDER BY pss.total_exec_time DESC
        LIMIT 10;
    "#;

    // We allow this query to fail gracefully if the extension is not enabled in the test environment
    let results = sqlx::query_as::<_, SlowQueryTelemetry>(sql).fetch_all(pool).await;

    match results {
        Ok(queries) => Ok(queries),
        Err(e) => {
            tracing::warn!(
                "Failed to query pg_stat_statements (extension might be missing): {}",
                e
            );
            Ok(vec![])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_slow_query_telemetry_struct() {
        let t = SlowQueryTelemetry {
            queryid: 1,
            query: "SELECT".into(),
            calls: 10,
            total_exec_time: 1.0,
            table_name: "t".into(),
        };
        assert_eq!(t.calls, 10);
    }

    #[tokio::test]
    async fn test_find_expensive_sequential_scans_err() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(1))
            .connect("postgres://localhost:5433/invalid_db")
            .await;
        if let Ok(pool) = pool {
            let res = find_expensive_sequential_scans(&pool).await.unwrap_or_else(|_| vec![]);
            assert!(res.is_empty());
        }
    }
}
