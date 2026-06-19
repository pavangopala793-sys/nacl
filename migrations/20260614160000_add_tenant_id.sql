-- Migration: 20260614160000_add_tenant_id.sql
-- Add tenant_id columns to isolate workspaces/tenants and support teams

ALTER TABLE telemetry_logs ADD COLUMN IF NOT EXISTS tenant_id VARCHAR(255) NOT NULL DEFAULT 'admin';
ALTER TABLE index_recommendations ADD COLUMN IF NOT EXISTS tenant_id VARCHAR(255) NOT NULL DEFAULT 'admin';
ALTER TABLE autonomous_prs ADD COLUMN IF NOT EXISTS tenant_id VARCHAR(255) NOT NULL DEFAULT 'admin';
ALTER TABLE chunked_migrations_status ADD COLUMN IF NOT EXISTS tenant_id VARCHAR(255) NOT NULL DEFAULT 'admin';
