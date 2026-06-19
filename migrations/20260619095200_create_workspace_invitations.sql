-- Migration: 20260619095200_create_workspace_invitations.sql
-- Create enterprise invitation tables

CREATE TABLE IF NOT EXISTS workspace_invitations (
    id VARCHAR(255) PRIMARY KEY,
    workspace_id VARCHAR(255) NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    email VARCHAR(255) NOT NULL,
    role VARCHAR(50) NOT NULL,
    token_hash VARCHAR(64) NOT NULL UNIQUE,
    invited_by VARCHAR(255) NOT NULL,
    status VARCHAR(20) NOT NULL DEFAULT 'pending', -- 'pending', 'accepted', 'revoked', 'expired'
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX IF NOT EXISTS idx_invitations_token_hash ON workspace_invitations(token_hash);
CREATE UNIQUE INDEX IF NOT EXISTS idx_invitations_ws_email_pending ON workspace_invitations(workspace_id, email) WHERE status = 'pending';
