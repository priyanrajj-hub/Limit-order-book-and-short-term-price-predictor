-- 0003_capstone_retention_and_compression.sql
-- Disable all data-deletion retention policies for the capstone period.
-- Compress agg_trades and depth_updates chunks older than 1 day without deleting rows.

SELECT remove_retention_policy('depth_updates', if_exists => TRUE);
SELECT remove_retention_policy('agg_trades',    if_exists => TRUE);
SELECT remove_retention_policy('features',      if_exists => TRUE);
SELECT remove_retention_policy('predictions',   if_exists => TRUE);

SELECT remove_compression_policy('agg_trades',    if_exists => TRUE);
SELECT remove_compression_policy('depth_updates', if_exists => TRUE);

SELECT add_compression_policy('agg_trades',    INTERVAL '1 day', if_not_exists => TRUE);
SELECT add_compression_policy('depth_updates', INTERVAL '1 day', if_not_exists => TRUE);
