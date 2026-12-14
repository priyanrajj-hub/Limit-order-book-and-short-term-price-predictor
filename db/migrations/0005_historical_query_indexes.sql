-- Phase 2 query optimization indexes verified with EXPLAIN (ANALYZE, BUFFERS).
--
-- 1) Primary key (symbol_id, ts, agg_trade_id) places ts before agg_trade_id, so
--    point lookups or reconciliation queries filtering on (symbol_id, agg_trade_id)
--    without a timestamp predicate must scan every chunk's PK subtree.
CREATE INDEX IF NOT EXISTS idx_agg_trades_symbol_agg_id
    ON agg_trades (symbol_id, agg_trade_id);

-- 2) Partial covering index for large block-trade scans (>= 10.0 base asset units
--    at 1e-8 scale = 1_000_000_000), allowing index-only scans in DESC order while
--    keeping the index footprint minimal across 56M+ rows.
CREATE INDEX IF NOT EXISTS idx_agg_trades_whale_qty
    ON agg_trades (symbol_id, ts DESC, qty_scaled)
    INCLUDE (agg_trade_id, price_scaled)
    WHERE qty_scaled >= 1000000000;
