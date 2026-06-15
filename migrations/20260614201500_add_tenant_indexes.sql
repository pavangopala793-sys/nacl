-- Migration: 20260614201500_add_tenant_indexes.sql
-- Add indexes on tenant_id columns to optimize dashboard querying under high-frequency workspace activity

CREATE INDEX IF NOT EXISTS idx_telemetry_logs_tenant ON telemetry_logs(tenant_id);
CREATE INDEX IF NOT EXISTS idx_index_recommendations_tenant ON index_recommendations(tenant_id);
CREATE INDEX IF NOT EXISTS idx_autonomous_prs_tenant ON autonomous_prs(tenant_id);
CREATE INDEX IF NOT EXISTS idx_chunked_migrations_tenant ON chunked_migrations_status(tenant_id);
