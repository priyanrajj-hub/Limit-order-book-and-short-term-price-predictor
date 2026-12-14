-- 0004_db_flush_gap_reason.sql
-- Allow logging db_flush_error when database unavailability interrupts batch persistence.

ALTER TABLE data_gaps DROP CONSTRAINT IF EXISTS data_gaps_reason_check;
ALTER TABLE data_gaps ADD CONSTRAINT data_gaps_reason_check CHECK (reason IN (
    'sequence_gap', 'ws_disconnect', 'ws_error', 'server_shutdown',
    'snapshot_stale', '24h_rotation', 'ping_timeout', 'startup_gap',
    'manual_fault_test', 'db_flush_error'
));
