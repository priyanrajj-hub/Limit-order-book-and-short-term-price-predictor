-- 0001_initial_schema.sql
-- LOBLab normalized + time-series schema (exact scaled integers for all prices/quantities)
-- Fixed-point convention: price_scaled and qty_scaled use 1e8 scale (1 unit = 10^-8).

CREATE EXTENSION IF NOT EXISTS timescaledb;
CREATE EXTENSION IF NOT EXISTS pgcrypto;

-- 1. Reference metadata for tracked Spot symbols
CREATE TABLE IF NOT EXISTS symbols (
    symbol_id          SMALLINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    symbol             TEXT NOT NULL UNIQUE,
    base_asset         TEXT NOT NULL,
    quote_asset        TEXT NOT NULL,
    price_scale        BIGINT NOT NULL DEFAULT 100000000 CHECK (price_scale > 0),
    qty_scale          BIGINT NOT NULL DEFAULT 100000000 CHECK (qty_scale > 0),
    tick_size_scaled   BIGINT NOT NULL CHECK (tick_size_scaled > 0),
    step_size_scaled   BIGINT NOT NULL CHECK (step_size_scaled > 0),
    is_active          BOOLEAN NOT NULL DEFAULT TRUE,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

INSERT INTO symbols (symbol, base_asset, quote_asset, price_scale, qty_scale, tick_size_scaled, step_size_scaled)
VALUES
    ('BTCUSDT', 'BTC', 'USDT', 100000000, 100000000, 1000000, 1000),
    ('ETHUSDT', 'ETH', 'USDT', 100000000, 100000000, 1000000, 10000)
ON CONFLICT (symbol) DO NOTHING;

-- 2. Provenance & SHA-256 checksum audit log for idempotent historical file loads
CREATE TABLE IF NOT EXISTS ingest_files (
    file_id            BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    symbol_id          SMALLINT NOT NULL REFERENCES symbols(symbol_id) ON DELETE RESTRICT,
    dataset_type       TEXT NOT NULL CHECK (dataset_type IN ('aggTrades', 'klines_1m', 'fi2010')),
    file_name          TEXT NOT NULL UNIQUE,
    source_url         TEXT NOT NULL,
    sha256_expected    CHAR(64) NOT NULL,
    sha256_actual      CHAR(64) NOT NULL,
    checksum_verified  BOOLEAN NOT NULL,
    byte_size          BIGINT NOT NULL CHECK (byte_size >= 0),
    csv_row_count      BIGINT NOT NULL CHECK (csv_row_count >= 0),
    inserted_row_count BIGINT NOT NULL CHECK (inserted_row_count >= 0),
    status             TEXT NOT NULL CHECK (status IN ('pending', 'verified', 'loaded', 'failed')),
    loaded_at          TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- 3. Historical & live aggregate trades (hypertable)
CREATE TABLE IF NOT EXISTS agg_trades (
    symbol_id          SMALLINT NOT NULL REFERENCES symbols(symbol_id) ON DELETE RESTRICT,
    agg_trade_id       BIGINT NOT NULL,
    ts                 TIMESTAMPTZ NOT NULL,
    price_scaled       BIGINT NOT NULL CHECK (price_scaled > 0),
    qty_scaled         BIGINT NOT NULL CHECK (qty_scaled > 0),
    first_trade_id     BIGINT NOT NULL,
    last_trade_id      BIGINT NOT NULL CHECK (last_trade_id >= first_trade_id),
    is_buyer_maker     BOOLEAN NOT NULL,
    is_best_match      BOOLEAN NOT NULL DEFAULT TRUE,
    source             TEXT NOT NULL DEFAULT 'historical' CHECK (source IN ('historical', 'live_ws')),
    ingest_file_id     BIGINT,
    PRIMARY KEY (symbol_id, ts, agg_trade_id)
);

-- 4. 1-minute spot klines (hypertable)
CREATE TABLE IF NOT EXISTS klines_1m (
    symbol_id             SMALLINT NOT NULL REFERENCES symbols(symbol_id) ON DELETE RESTRICT,
    open_time             TIMESTAMPTZ NOT NULL,
    close_time            TIMESTAMPTZ NOT NULL CHECK (close_time >= open_time),
    open_scaled           BIGINT NOT NULL CHECK (open_scaled > 0),
    high_scaled           BIGINT NOT NULL CHECK (high_scaled > 0),
    low_scaled            BIGINT NOT NULL CHECK (low_scaled > 0),
    close_scaled          BIGINT NOT NULL CHECK (close_scaled > 0),
    volume_scaled         BIGINT NOT NULL CHECK (volume_scaled >= 0),
    quote_volume          NUMERIC(24, 8) NOT NULL CHECK (quote_volume >= 0),
    trade_count           INTEGER NOT NULL CHECK (trade_count >= 0),
    taker_buy_base_scaled BIGINT NOT NULL CHECK (taker_buy_base_scaled >= 0),
    taker_buy_quote       NUMERIC(24, 8) NOT NULL CHECK (taker_buy_quote >= 0),
    ingest_file_id        BIGINT,
    PRIMARY KEY (symbol_id, open_time)
);

-- 5. Live L2 diff depth updates (hypertable; intentional 1NF array denormalisation justified in docs)
CREATE TABLE IF NOT EXISTS depth_updates (
    symbol_id          SMALLINT NOT NULL REFERENCES symbols(symbol_id) ON DELETE RESTRICT,
    ts                 TIMESTAMPTZ NOT NULL,
    received_at        TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    first_update_id    BIGINT NOT NULL,
    final_update_id    BIGINT NOT NULL CHECK (final_update_id >= first_update_id),
    bid_prices_scaled  BIGINT[] NOT NULL,
    bid_qtys_scaled    BIGINT[] NOT NULL,
    ask_prices_scaled  BIGINT[] NOT NULL,
    ask_qtys_scaled    BIGINT[] NOT NULL,
    PRIMARY KEY (symbol_id, ts, final_update_id),
    CONSTRAINT chk_depth_bids_len CHECK (array_length(bid_prices_scaled, 1) IS NOT DISTINCT FROM array_length(bid_qtys_scaled, 1)),
    CONSTRAINT chk_depth_asks_len CHECK (array_length(ask_prices_scaled, 1) IS NOT DISTINCT FROM array_length(ask_qtys_scaled, 1))
);

-- 6. Periodic & sync-boundary REST L2 snapshots (hypertable)
CREATE TABLE IF NOT EXISTS book_snapshots (
    symbol_id          SMALLINT NOT NULL REFERENCES symbols(symbol_id) ON DELETE RESTRICT,
    ts                 TIMESTAMPTZ NOT NULL,
    last_update_id     BIGINT NOT NULL,
    snapshot_kind      TEXT NOT NULL CHECK (snapshot_kind IN ('sync_init', 'periodic_verify', 'resync')),
    bid_prices_scaled  BIGINT[] NOT NULL,
    bid_qtys_scaled    BIGINT[] NOT NULL,
    ask_prices_scaled  BIGINT[] NOT NULL,
    ask_qtys_scaled    BIGINT[] NOT NULL,
    PRIMARY KEY (symbol_id, ts, last_update_id),
    CONSTRAINT chk_snap_bids_len CHECK (array_length(bid_prices_scaled, 1) IS NOT DISTINCT FROM array_length(bid_qtys_scaled, 1)),
    CONSTRAINT chk_snap_asks_len CHECK (array_length(ask_prices_scaled, 1) IS NOT DISTINCT FROM array_length(ask_qtys_scaled, 1))
);

-- 7. Sequence discontinuity & WebSocket session gap audit log
CREATE TABLE IF NOT EXISTS data_gaps (
    gap_id             BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    symbol_id          SMALLINT NOT NULL REFERENCES symbols(symbol_id) ON DELETE RESTRICT,
    detected_at        TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    recovered_at       TIMESTAMPTZ,
    expected_next_id   BIGINT,
    received_first_id  BIGINT,
    reason             TEXT NOT NULL CHECK (reason IN (
        'sequence_gap', 'ws_disconnect', 'ws_error', 'server_shutdown',
        'snapshot_stale', '24h_rotation', 'ping_timeout', 'startup_gap', 'manual_fault_test'
    )),
    details            TEXT
);

-- 8. Computed microstructure features (hypertable; prices/volumes scaled BIGINT, dimensionless ratios DOUBLE PRECISION)
CREATE TABLE IF NOT EXISTS features (
    symbol_id                SMALLINT NOT NULL REFERENCES symbols(symbol_id) ON DELETE RESTRICT,
    ts                       TIMESTAMPTZ NOT NULL,
    mid_price_scaled         BIGINT NOT NULL CHECK (mid_price_scaled > 0),
    spread_scaled            BIGINT NOT NULL CHECK (spread_scaled >= 0),
    microprice_scaled        BIGINT NOT NULL CHECK (microprice_scaled > 0),
    obi_l1                   DOUBLE PRECISION NOT NULL,
    obi_l3                   DOUBLE PRECISION NOT NULL,
    obi_l5                   DOUBLE PRECISION NOT NULL,
    obi_l10                  DOUBLE PRECISION NOT NULL,
    ofi_1s                   DOUBLE PRECISION NOT NULL,
    trade_signed_vol_scaled  BIGINT NOT NULL,
    rolling_vol_5s           DOUBLE PRECISION NOT NULL,
    rolling_vol_10s          DOUBLE PRECISION NOT NULL,
    PRIMARY KEY (symbol_id, ts)
);

-- 9. Trained ML model metadata & evaluation metrics
CREATE TABLE IF NOT EXISTS model_runs (
    model_run_id       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    model_name         TEXT NOT NULL,
    model_version      TEXT NOT NULL,
    dataset_kind       TEXT NOT NULL CHECK (dataset_kind IN ('binance_live', 'fi2010')),
    horizon_ms         INTEGER NOT NULL CHECK (horizon_ms IN (1000, 5000, 10000)),
    train_start        TIMESTAMPTZ,
    train_end          TIMESTAMPTZ,
    test_start         TIMESTAMPTZ,
    test_end           TIMESTAMPTZ,
    embargo_ms         INTEGER NOT NULL CHECK (embargo_ms >= 0),
    macro_f1           NUMERIC(10, 6) NOT NULL,
    metrics_json       JSONB NOT NULL,
    onnx_path          TEXT,
    onnx_sha256        CHAR(64),
    is_active          BOOLEAN NOT NULL DEFAULT FALSE,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (model_name, model_version, horizon_ms, dataset_kind)
);

-- 10. Real-time & replay model predictions (hypertable)
CREATE TABLE IF NOT EXISTS predictions (
    symbol_id             SMALLINT NOT NULL REFERENCES symbols(symbol_id) ON DELETE RESTRICT,
    ts                    TIMESTAMPTZ NOT NULL,
    model_run_id          UUID NOT NULL REFERENCES model_runs(model_run_id) ON DELETE RESTRICT,
    horizon_ms            INTEGER NOT NULL CHECK (horizon_ms IN (1000, 5000, 10000)),
    prob_down             NUMERIC(10, 8) NOT NULL CHECK (prob_down >= 0 AND prob_down <= 1),
    prob_flat             NUMERIC(10, 8) NOT NULL CHECK (prob_flat >= 0 AND prob_flat <= 1),
    prob_up               NUMERIC(10, 8) NOT NULL CHECK (prob_up >= 0 AND prob_up <= 1),
    predicted_class       SMALLINT NOT NULL CHECK (predicted_class IN (-1, 0, 1)),
    mid_price_scaled      BIGINT NOT NULL CHECK (mid_price_scaled > 0),
    inference_latency_us  INTEGER NOT NULL CHECK (inference_latency_us >= 0),
    PRIMARY KEY (symbol_id, ts, model_run_id, horizon_ms)
);

-- 11. Paper-trading simulated orders (3NF)
CREATE TABLE IF NOT EXISTS sim_orders (
    order_id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    symbol_id          SMALLINT NOT NULL REFERENCES symbols(symbol_id) ON DELETE RESTRICT,
    mode               TEXT NOT NULL CHECK (mode IN ('live', 'replay')),
    side               TEXT NOT NULL CHECK (side IN ('buy', 'sell')),
    order_type         TEXT NOT NULL CHECK (order_type IN ('limit', 'market', 'ioc', 'fok')),
    limit_price_scaled BIGINT CHECK (limit_price_scaled IS NULL OR limit_price_scaled > 0),
    qty_scaled         BIGINT NOT NULL CHECK (qty_scaled > 0),
    filled_qty_scaled  BIGINT NOT NULL DEFAULT 0 CHECK (filled_qty_scaled >= 0 AND filled_qty_scaled <= qty_scaled),
    status             TEXT NOT NULL CHECK (status IN ('open', 'partial', 'filled', 'cancelled', 'rejected')),
    fee_bps            NUMERIC(8, 4) NOT NULL DEFAULT 10.0000 CHECK (fee_bps >= 0),
    created_at         TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- 12. Paper-trading simulated fills (3NF)
CREATE TABLE IF NOT EXISTS sim_fills (
    fill_id            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    order_id           UUID NOT NULL REFERENCES sim_orders(order_id) ON DELETE CASCADE,
    symbol_id          SMALLINT NOT NULL REFERENCES symbols(symbol_id) ON DELETE RESTRICT,
    side               TEXT NOT NULL CHECK (side IN ('buy', 'sell')) ,
    fill_price_scaled  BIGINT NOT NULL CHECK (fill_price_scaled > 0),
    fill_qty_scaled    BIGINT NOT NULL CHECK (fill_qty_scaled > 0),
    fee_quote_scaled   BIGINT NOT NULL CHECK (fee_quote_scaled >= 0),
    liquidity_role     TEXT NOT NULL CHECK (liquidity_role IN ('maker', 'taker')),
    ts                 TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Supporting non-hypertable lookup indexes
CREATE INDEX IF NOT EXISTS idx_data_gaps_symbol_time ON data_gaps (symbol_id, detected_at DESC);
CREATE INDEX IF NOT EXISTS idx_sim_orders_symbol_status ON sim_orders (symbol_id, status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_sim_fills_order_id ON sim_fills (order_id, ts DESC);
CREATE INDEX IF NOT EXISTS idx_ingest_files_symbol_type ON ingest_files (symbol_id, dataset_type, loaded_at DESC);
