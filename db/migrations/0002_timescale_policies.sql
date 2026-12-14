-- 0002_timescale_policies.sql
-- Convert time-series tables to hypertables, add indexes, compression, retention, and continuous aggregates.

SELECT create_hypertable('agg_trades',     'ts',        chunk_time_interval => INTERVAL '1 day',   if_not_exists => TRUE);
SELECT create_hypertable('klines_1m',      'open_time', chunk_time_interval => INTERVAL '30 days', if_not_exists => TRUE);
SELECT create_hypertable('depth_updates',  'ts',        chunk_time_interval => INTERVAL '6 hours', if_not_exists => TRUE);
SELECT create_hypertable('book_snapshots', 'ts',        chunk_time_interval => INTERVAL '1 day',   if_not_exists => TRUE);
SELECT create_hypertable('features',       'ts',        chunk_time_interval => INTERVAL '1 day',   if_not_exists => TRUE);
SELECT create_hypertable('predictions',    'ts',        chunk_time_interval => INTERVAL '1 day',   if_not_exists => TRUE);

-- Query indexes for replay, sequence lookup, and time-range scans
CREATE INDEX IF NOT EXISTS idx_depth_updates_seq ON depth_updates (symbol_id, final_update_id DESC, ts DESC);
CREATE INDEX IF NOT EXISTS idx_book_snapshots_lookup ON book_snapshots (symbol_id, ts DESC, last_update_id DESC);
CREATE INDEX IF NOT EXISTS idx_agg_trades_symbol_ts ON agg_trades (symbol_id, ts DESC);
CREATE INDEX IF NOT EXISTS idx_features_symbol_ts ON features (symbol_id, ts DESC);
CREATE INDEX IF NOT EXISTS idx_predictions_symbol_horizon_ts ON predictions (symbol_id, horizon_ms, ts DESC);

-- Enable native TimescaleDB columnar compression (segmentby symbol_id matches FK constraint cleanly)
ALTER TABLE agg_trades SET (
    timescaledb.compress,
    timescaledb.compress_segmentby = 'symbol_id',
    timescaledb.compress_orderby = 'ts ASC, agg_trade_id ASC'
);
ALTER TABLE klines_1m SET (
    timescaledb.compress,
    timescaledb.compress_segmentby = 'symbol_id',
    timescaledb.compress_orderby = 'open_time ASC'
);
ALTER TABLE depth_updates SET (
    timescaledb.compress,
    timescaledb.compress_segmentby = 'symbol_id',
    timescaledb.compress_orderby = 'ts ASC, final_update_id ASC'
);
ALTER TABLE book_snapshots SET (
    timescaledb.compress,
    timescaledb.compress_segmentby = 'symbol_id',
    timescaledb.compress_orderby = 'ts ASC, last_update_id ASC'
);
ALTER TABLE features SET (
    timescaledb.compress,
    timescaledb.compress_segmentby = 'symbol_id',
    timescaledb.compress_orderby = 'ts ASC'
);
ALTER TABLE predictions SET (
    timescaledb.compress,
    timescaledb.compress_segmentby = 'symbol_id, model_run_id, horizon_ms',
    timescaledb.compress_orderby = 'ts ASC'
);

-- Compression policies
SELECT add_compression_policy('agg_trades',     INTERVAL '7 days',  if_not_exists => TRUE);
SELECT add_compression_policy('klines_1m',      INTERVAL '30 days', if_not_exists => TRUE);
SELECT add_compression_policy('depth_updates',  INTERVAL '1 day',   if_not_exists => TRUE);
SELECT add_compression_policy('book_snapshots', INTERVAL '3 days',  if_not_exists => TRUE);
SELECT add_compression_policy('features',       INTERVAL '7 days',  if_not_exists => TRUE);
SELECT add_compression_policy('predictions',    INTERVAL '7 days',  if_not_exists => TRUE);

-- Retention policies
SELECT add_retention_policy('depth_updates', INTERVAL '90 days',  if_not_exists => TRUE);
SELECT add_retention_policy('features',      INTERVAL '90 days',  if_not_exists => TRUE);
SELECT add_retention_policy('predictions',   INTERVAL '90 days',  if_not_exists => TRUE);
SELECT add_retention_policy('agg_trades',    INTERVAL '365 days', if_not_exists => TRUE);

-- Continuous aggregate 1: 5-minute OHLCV candles from 1-minute klines
CREATE MATERIALIZED VIEW IF NOT EXISTS klines_5m_cagg
WITH (timescaledb.continuous) AS
SELECT
    symbol_id,
    time_bucket('5 minutes', open_time) AS bucket,
    first(open_scaled, open_time)       AS open_scaled,
    max(high_scaled)                    AS high_scaled,
    min(low_scaled)                     AS low_scaled,
    last(close_scaled, open_time)       AS close_scaled,
    sum(volume_scaled)                  AS volume_scaled,
    sum(trade_count)                    AS trade_count
FROM klines_1m
GROUP BY symbol_id, bucket
WITH NO DATA;

SELECT add_continuous_aggregate_policy('klines_5m_cagg',
    start_offset => INTERVAL '180 days',
    end_offset   => INTERVAL '5 minutes',
    schedule_interval => INTERVAL '5 minutes',
    if_not_exists => TRUE
);

-- Continuous aggregate 2: 1-minute depth ingestion rate & receipt lag telemetry
CREATE MATERIALIZED VIEW IF NOT EXISTS depth_health_1m_cagg
WITH (timescaledb.continuous) AS
SELECT
    symbol_id,
    time_bucket('1 minute', ts) AS bucket,
    count(*)::BIGINT            AS event_count,
    min(first_update_id)        AS min_update_id,
    max(final_update_id)        AS max_update_id,
    avg(EXTRACT(EPOCH FROM (received_at - ts)) * 1000.0) AS avg_lag_ms,
    max(EXTRACT(EPOCH FROM (received_at - ts)) * 1000.0) AS max_lag_ms
FROM depth_updates
GROUP BY symbol_id, bucket
WITH NO DATA;

SELECT add_continuous_aggregate_policy('depth_health_1m_cagg',
    start_offset => INTERVAL '7 days',
    end_offset   => INTERVAL '1 minute',
    schedule_interval => INTERVAL '1 minute',
    if_not_exists => TRUE
);
