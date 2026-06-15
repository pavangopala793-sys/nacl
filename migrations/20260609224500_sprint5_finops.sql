-- =============================================================================
-- Sprint 5: FinOps Telemetry Schema Extensions
-- Migration: 20260609224500_sprint5_finops.sql
-- Ticket: NAC-101
--
-- Chief Scientist Notes:
--   - execution_id is NULLABLE to support global pg_stat_statements scans
--     that originate from background traffic bypassing the NACL compiler proxy.
--   - metadata JSONB stores raw LLM confidence tokens and query AST for
--     future reinforcement learning model training.
--
-- Chief Architect Notes:
--   - chunked_migrations_status.last_id acts as a resumable execution cursor.
--     On worker recovery, the scheduler reads last_id and resumes from that
--     offset rather than restarting the update from scratch.
--   - All telemetry writes remain async/non-blocking via the finops worker.
-- =============================================================================

-- -----------------------------------------------------------------------------
-- Table 1: index_recommendations
-- Stores AI-generated index proposals produced by:
--   find_expensive_sequential_scans -> CachedLlmGateway -> validate_and_correct_index
-- -----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS index_recommendations (
    recommendation_id       UUID PRIMARY KEY DEFAULT gen_random_uuid(),

    -- Nullable FK: supports recommendations from global pg_stat_statements
    -- traffic that bypasses the NACL compiler proxy (Chief Scientist guidance)
    execution_id            VARCHAR(255)
                            REFERENCES telemetry_logs(execution_id)
                            ON DELETE SET NULL,

    -- The table and slow query that triggered this recommendation
    table_name              VARCHAR(255) NOT NULL,
    slow_query              TEXT NOT NULL,

    -- The safe, AI-corrected DDL (always includes CONCURRENTLY via AI Firewall)
    proposed_ddl            TEXT NOT NULL,

    -- Storage & performance impact
    reclaimed_ssd_bytes     BIGINT NOT NULL DEFAULT 0,
    confidence_score        DECIMAL(5, 2) NOT NULL DEFAULT 0.0,

    -- JSONB metadata for LLM confidence tokens, query AST, and model version
    -- Enables future reinforcement learning model auditing (Chief Scientist guidance)
    metadata                JSONB,

    -- Lifecycle: pending_approval -> applied | rejected
    status                  VARCHAR(20) NOT NULL DEFAULT 'pending_approval'
                            CHECK (status IN ('pending_approval', 'applied', 'rejected')),

    created_at              TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at              TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);

-- Index for fast filtering by status and table
CREATE INDEX IF NOT EXISTS idx_index_recommendations_status
    ON index_recommendations(status);

CREATE INDEX IF NOT EXISTS idx_index_recommendations_table
    ON index_recommendations(table_name);

-- -----------------------------------------------------------------------------
-- Table 2: chunked_migrations_status
-- Tracks cursor-based zero-spike chunked UPDATE jobs (NACL-50).
--
-- Chief Architect Note:
--   last_id is our resumable execution cursor. On pod crash/restart, the
--   worker reads last_id and resumes from that offset. This prevents
--   redundant full-table scans and avoids CPU spikes on recovery.
-- -----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS chunked_migrations_status (
    job_id                  VARCHAR(100) PRIMARY KEY,
    table_name              VARCHAR(255) NOT NULL,
    set_clause              TEXT NOT NULL,

    -- Resumable cursor: survives pod restarts and network partitions
    last_id                 BIGINT NOT NULL DEFAULT 0,
    chunk_size              INTEGER NOT NULL DEFAULT 5000,
    rows_updated            BIGINT NOT NULL DEFAULT 0,
    total_rows_estimated    BIGINT,

    -- Lifecycle: running -> completed | failed | paused
    status                  VARCHAR(20) NOT NULL DEFAULT 'running'
                            CHECK (status IN ('running', 'completed', 'failed', 'paused')),

    started_at              TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    completed_at            TIMESTAMPTZ,
    last_heartbeat_at       TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);

-- Index for active jobs query (used by real-time progress tracker)
CREATE INDEX IF NOT EXISTS idx_chunked_migrations_status_active
    ON chunked_migrations_status(status)
    WHERE status = 'running';

-- -----------------------------------------------------------------------------
-- Table 3: autonomous_prs
-- Logs Pull Requests created by the weekly PR Batcher (nacl-finops-worker).
-- Supports both GitHub API mode and local .sql patch file fallback.
-- -----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS autonomous_prs (
    pr_id                   VARCHAR(100) PRIMARY KEY,
    title                   VARCHAR(255) NOT NULL,

    -- GitHub PR URL (null in local dev fallback mode)
    github_url              TEXT,

    -- Local patch file path (used when NACL_LOCAL_DEV=true)
    local_patch_path        TEXT,

    proposed_changes_count  INTEGER NOT NULL DEFAULT 0,

    -- Flagged when any proposed index is predicted to exceed 10 GB disk usage
    is_massive_storage_warn BOOLEAN NOT NULL DEFAULT FALSE,

    -- Lifecycle: open -> merged | closed
    status                  VARCHAR(20) NOT NULL DEFAULT 'open'
                            CHECK (status IN ('open', 'merged', 'closed')),

    created_at              TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    merged_at               TIMESTAMPTZ,
    closed_at               TIMESTAMPTZ
);

-- Index for open PR queries (used by the UI PR Tracker)
CREATE INDEX IF NOT EXISTS idx_autonomous_prs_status
    ON autonomous_prs(status);

-- -----------------------------------------------------------------------------
-- Table 4: Link index recommendations to their originating PR
-- Many-to-many: one PR contains multiple index recommendations
-- -----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS autonomous_pr_recommendations (
    pr_id               VARCHAR(100)
                        REFERENCES autonomous_prs(pr_id) ON DELETE CASCADE,
    recommendation_id   UUID
                        REFERENCES index_recommendations(recommendation_id) ON DELETE CASCADE,
    PRIMARY KEY (pr_id, recommendation_id)
);

-- -----------------------------------------------------------------------------
-- Extension: Add reclaimed_storage_bytes to finops_metrics
-- Logs physical disk storage saved by PaddingOptimizer column alignment
-- and dead index pruning (NACL-47). Stored in finops_metrics to keep
-- FinOps monetary data co-located (Chief Scientist & Architect guidance).
-- -----------------------------------------------------------------------------
ALTER TABLE finops_metrics
    ADD COLUMN IF NOT EXISTS reclaimed_storage_bytes BIGINT NOT NULL DEFAULT 0;
