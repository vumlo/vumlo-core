-- Indexes for the hourly cleanup jobs (ADR-0007) and audit-log time queries (ADR-0053).
CREATE INDEX sessions_expires_at_idx ON auth.sessions (expires_at);
CREATE INDEX email_tokens_cleanup_idx ON auth.email_tokens (expires_at);
CREATE INDEX outbox_processed_at_idx ON events.outbox (processed_at) WHERE processed_at IS NOT NULL;
CREATE INDEX audit_log_at_idx ON events.audit_log (at);
