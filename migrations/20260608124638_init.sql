-- Initialize Telemetry Logs Table
CREATE TABLE IF NOT EXISTS telemetry_logs (
    execution_id VARCHAR(255) PRIMARY KEY,
    timestamp_utc TIMESTAMPTZ NOT NULL,
    nacl_engine_version VARCHAR(50),
    environment VARCHAR(50),
    lineage_epoch_hash VARCHAR(64),
    frontend_parse_us BIGINT,
    topological_sort_us BIGINT,
    ddl_generation_us BIGINT,
    total_compilation_us BIGINT,
    risk_level VARCHAR(20),
    risk_score DOUBLE PRECISION,
    mutated_tables_count INTEGER,
    heavy_rewrites_detected BOOLEAN,
    infrastructure_exclusive_locks JSONB
);

-- Initialize FinOps Metrics Table (Upgraded for Sprint 2)
CREATE TABLE IF NOT EXISTS finops_metrics (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    execution_id VARCHAR(255) REFERENCES telemetry_logs(execution_id),
    cloud_provider VARCHAR(50) NOT NULL DEFAULT 'AWS',
    baseline_compute_cost DECIMAL(10, 2) NOT NULL,
    optimized_compute_cost DECIMAL(10, 2) NOT NULL,
    total_savings_dollars DECIMAL(10, 2) GENERATED ALWAYS AS (baseline_compute_cost - optimized_compute_cost) STORED,
    projected_annual_savings DECIMAL(10, 2) GENERATED ALWAYS AS ((baseline_compute_cost - optimized_compute_cost) * 12) STORED,
    savings_category VARCHAR(100) NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP
);
