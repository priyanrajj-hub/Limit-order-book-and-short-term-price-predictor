# LOBLab Entity-Relationship & DBMS Architecture Report

> Documented against live PostgreSQL 17 + TimescaleDB 2.32.3 schema (`0001`–`0005` migrations) and measured Phase 2 `2026-11` historical + live ingestion data.

---

## 1. Entity-Relationship Diagram (12 Tables)

```mermaid
erDiagram
    symbols ||--o{ ingest_files : "symbol_id"
    symbols ||--o{ agg_trades : "symbol_id"
    symbols ||--o{ klines_1m : "symbol_id"
    symbols ||--o{ depth_updates : "symbol_id"
    symbols ||--o{ book_snapshots : "symbol_id"
    symbols ||--o{ data_gaps : "symbol_id"
    symbols ||--o{ features : "symbol_id"
    symbols ||--o{ predictions : "symbol_id"
    symbols ||--o{ sim_orders : "symbol_id"
    symbols ||--o{ sim_fills : "symbol_id"

    ingest_files ||--o{ agg_trades : "ingest_file_id (logical)"
    ingest_files ||--o{ klines_1m : "ingest_file_id (logical)"

    model_runs ||--o{ predictions : "model_run_id"
    sim_orders ||--o{ sim_fills : "order_id"

    symbols {
        smallint symbol_id PK
        text symbol UK
        text base_asset
        text quote_asset
        bigint price_scale
        bigint qty_scale
        bigint tick_size_scaled
        bigint step_size_scaled
        boolean is_active
        timestamptz created_at
    }

    ingest_files {
        bigint file_id PK
        smallint symbol_id FK
        text dataset_type
        text file_name UK
        text source_url
        char64 sha256_expected
        char64 sha256_actual
        boolean checksum_verified
        bigint byte_size
        bigint csv_row_count
        bigint inserted_row_count
        text status
        timestamptz loaded_at
    }

    agg_trades {
        smallint symbol_id PK,FK
        timestamptz ts PK
        bigint agg_trade_id PK
        bigint price_scaled
        bigint qty_scaled
        bigint first_trade_id
        bigint last_trade_id
        boolean is_buyer_maker
        boolean is_best_match
        text source
        bigint ingest_file_id
    }

    klines_1m {
        smallint symbol_id PK,FK
        timestamptz open_time PK
        timestamptz close_time
        bigint open_scaled
        bigint high_scaled
        bigint low_scaled
        bigint close_scaled
        bigint volume_scaled
        numeric quote_volume
        integer trade_count
        bigint taker_buy_base_scaled
        numeric taker_buy_quote
        bigint ingest_file_id
    }

    depth_updates {
        smallint symbol_id PK,FK
        timestamptz ts PK
        bigint final_update_id PK
        timestamptz received_at
        bigint first_update_id
        bigint_arr bid_prices_scaled
        bigint_arr bid_qtys_scaled
        bigint_arr ask_prices_scaled
        bigint_arr ask_qtys_scaled
    }

    book_snapshots {
        smallint symbol_id PK,FK
        timestamptz ts PK
        bigint last_update_id PK
        text snapshot_kind
        bigint_arr bid_prices_scaled
        bigint_arr bid_qtys_scaled
        bigint_arr ask_prices_scaled
        bigint_arr ask_qtys_scaled
    }

    data_gaps {
        bigint gap_id PK
        smallint symbol_id FK
        timestamptz detected_at
        timestamptz recovered_at
        bigint expected_next_id
        bigint received_first_id
        text reason
        text details
    }

    features {
        smallint symbol_id PK,FK
        timestamptz ts PK
        bigint mid_price_scaled
        bigint spread_scaled
        bigint microprice_scaled
        double obi_l1
        double obi_l3
        double obi_l5
        double obi_l10
        double ofi_1s
        bigint trade_signed_vol_scaled
        double rolling_vol_5s
        double rolling_vol_10s
    }

    model_runs {
        uuid model_run_id PK
        text model_name UK
        text model_version UK
        text dataset_kind UK
        integer horizon_ms UK
        timestamptz train_start
        timestamptz train_end
        timestamptz test_start
        timestamptz test_end
        integer embargo_ms
        numeric macro_f1
        jsonb metrics_json
        text onnx_path
        char64 onnx_sha256
        boolean is_active
        timestamptz created_at
    }

    predictions {
        smallint symbol_id PK,FK
        timestamptz ts PK
        uuid model_run_id PK,FK
        integer horizon_ms PK
        numeric prob_down
        numeric prob_flat
        numeric prob_up
        smallint predicted_class
        bigint mid_price_scaled
        integer inference_latency_us
    }

    sim_orders {
        uuid order_id PK
        smallint symbol_id FK
        text mode
        text side
        text order_type
        bigint limit_price_scaled
        bigint qty_scaled
        bigint filled_qty_scaled
        text status
        numeric fee_bps
        timestamptz created_at
        timestamptz updated_at
    }

    sim_fills {
        uuid fill_id PK
        uuid order_id FK
        smallint symbol_id FK
        text side
        bigint fill_price_scaled
        bigint fill_qty_scaled
        bigint fee_quote_scaled
        text liquidity_role
        timestamptz ts
    }
```

---

## 2. Keys, Constraints, and Exact Monetary/Quantity Types

Every price, quantity, volume, and monetary fee column is stored as either a fixed-scale `BIGINT` (`1e-8` units per integer tick via deterministic integer string parsing in `lob-db`, with scale metadata in `symbols.price_scale` / `symbols.qty_scale`) or exact PostgreSQL `NUMERIC` (`quote_volume`, `taker_buy_quote`, `fee_bps`, `prob_*`, `macro_f1`). IEEE-754 floating-point columns (`double precision`) are used strictly for continuous ML ratios and volatility statistics (`obi_*`, `ofi_1s`, `rolling_vol_*`), never for ledger, order-book, or trade quantities.

| Table | Primary Key | Unique / Foreign Keys | Domain Check Constraints |
|---|---|---|---|
| `symbols` | `(symbol_id)` | `UNIQUE (symbol)` | `price_scale > 0`, `qty_scale > 0`, `tick_size_scaled > 0`, `step_size_scaled > 0` |
| `ingest_files` | `(file_id)` | `UNIQUE (file_name)`, `FK symbol_id -> symbols` (`RESTRICT`) | `dataset_type IN ('aggTrades','klines_1m','fi2010')`, `status IN ('pending','verified','loaded','failed')`, counts & bytes `>= 0` |
| `agg_trades` | `(symbol_id, ts, agg_trade_id)` | `FK symbol_id -> symbols` (`RESTRICT`) | `price_scaled > 0`, `qty_scaled > 0`, `last_trade_id >= first_trade_id`, `source IN ('historical','live_ws')` |
| `klines_1m` | `(symbol_id, open_time)` | `FK symbol_id -> symbols` (`RESTRICT`) | `close_time >= open_time`, OHLC `> 0`, volumes & counts `>= 0` |
| `depth_updates` | `(symbol_id, ts, final_update_id)` | `FK symbol_id -> symbols` (`RESTRICT`) | `final_update_id >= first_update_id`, paired bid & ask `array_length` equality (`chk_depth_*_len`) |
| `book_snapshots` | `(symbol_id, ts, last_update_id)` | `FK symbol_id -> symbols` (`RESTRICT`) | `snapshot_kind IN ('sync_init','periodic_verify','resync')`, paired `array_length` equality (`chk_snap_*_len`) |
| `data_gaps` | `(gap_id)` | `FK symbol_id -> symbols` (`RESTRICT`) | `reason IN ('sequence_gap','ws_disconnect','ws_error','server_shutdown','snapshot_stale','24h_rotation','ping_timeout','startup_gap','manual_fault_test','db_flush_error')` |
| `features` | `(symbol_id, ts)` | `FK symbol_id -> symbols` (`RESTRICT`) | `mid_price_scaled > 0`, `microprice_scaled > 0`, `spread_scaled >= 0` |
| `model_runs` | `(model_run_id)` | `UNIQUE (model_name, model_version, horizon_ms, dataset_kind)` | `dataset_kind IN ('binance_live','fi2010')`, `horizon_ms IN (1000,5000,10000)`, `embargo_ms >= 0` |
| `predictions` | `(symbol_id, ts, model_run_id, horizon_ms)` | `FK symbol_id -> symbols` (`RESTRICT`), `FK model_run_id -> model_runs` (`RESTRICT`) | `horizon_ms IN (1000,5000,10000)`, `predicted_class IN (-1,0,1)`, `prob_* BETWEEN 0 AND 1`, `mid_price_scaled > 0`, `inference_latency_us >= 0` |
| `sim_orders` | `(order_id)` | `FK symbol_id -> symbols` (`RESTRICT`) | `mode IN ('live','replay')`, `side IN ('buy','sell')`, `order_type IN ('limit','market','ioc','fok')`, `status IN ('open','partial','filled','cancelled','rejected')`, `0 <= filled_qty_scaled <= qty_scaled`, `qty_scaled > 0`, `limit_price_scaled IS NULL OR > 0`, `fee_bps >= 0` |
| `sim_fills` | `(fill_id)` | `FK order_id -> sim_orders` (`CASCADE`), `FK symbol_id -> symbols` (`RESTRICT`) | `fill_price_scaled > 0`, `fill_qty_scaled > 0`, `fee_quote_scaled >= 0`, `side IN ('buy','sell')`, `liquidity_role IN ('maker','taker')` |

---

## 3. Third Normal Form (3NF) Analysis & Justified Denormalisations

All 12 tables satisfy 1NF–3NF across non-book operational entities: every non-key attribute depends solely on the table's full primary key, static symbol attributes (`symbol`, `base_asset`, `quote_asset`, scale/tick sizes) live in `symbols`, ingestion metadata lives in `ingest_files`, and model metadata lives in `model_runs`.

Three deliberate, strictly bounded denormalisations exist for write throughput and TimescaleDB compatibility:

1. **Paired `BIGINT[]` price/quantity arrays in `depth_updates` and `book_snapshots` (controlled 1NF relaxation):**
   Storing L2 depth levels in separate child tables would multiply row writes by ~10x–10,000x (each REST `limit=5000` snapshot contains 10,000 levels), breaking atomicity across one WebSocket update `u` and fragmenting TimescaleDB columnar compression. Keeping `bid_prices_scaled`, `bid_qtys_scaled`, `ask_prices_scaled`, and `ask_qtys_scaled` inline inside one row—guarded by `CHECK (NOT (array_length(prices, 1) IS DISTINCT FROM array_length(qtys, 1)))`—gives atomic single-row writes and compact delta/TOAST compression.

2. **`sim_fills.symbol_id` and `sim_orders.filled_qty_scaled` (controlled 2NF/3NF shortcut):**
   `sim_fills.symbol_id` is functionally determined by `sim_orders.symbol_id` via `order_id`, and `sim_orders.filled_qty_scaled` duplicates `SUM(sim_fills.fill_qty_scaled)`. Retaining `symbol_id` enables direct per-symbol fill/PnL queries without joining `sim_orders`, while `filled_qty_scaled` (constrained by `CHECK (filled_qty_scaled >= 0 AND filled_qty_scaled <= qty_scaled)`) avoids locking/aggregating `sim_fills` during concurrent order cancellation or partial-fill validation inside a single ACID transaction (planned in Phase 3/6).

3. **Unenforced `ingest_file_id` reference on compressed hypertables (`agg_trades`, `klines_1m`):**
   TimescaleDB restricts foreign-key triggers referencing/owned by compressed chunks; therefore `ingest_file_id` is populated cleanly by the loader as a provenance column rather than a hard `REFERENCES` constraint, while `ingest_files` remains authoritative for checksum and row-count audits.

---

## 4. TimescaleDB Hypertables, Compression, Retention & Continuous Aggregates

| Hypertable | Partition Key | Segment By | Order By | Compression Policy | Observed Compression (`2026-11` Load) |
|---|---|---|---|---|---|
| `agg_trades` | `ts` (1 day chunks) | `symbol_id` | `ts, agg_trade_id` | `compress_after = 1 day` (`job_id 1033`) | **14,940,413,952 B -> 836,943,872 B** (**17.85x** across 30 chunks) |
| `klines_1m` | `open_time` | `symbol_id` | `open_time` | `compress_after = 30 days` (`job_id 1001`) | **16,834,560 B -> 5,152,768 B** (**3.27x** across 2 chunks) |
| `depth_updates` | `ts` (6h chunks) | `symbol_id` | `ts, final_update_id` | `compress_after = 1 day` (`job_id 1034`) | 3 live uncompressed chunks (~23.5h recorded so far; 308,559,872 B) |
| `book_snapshots` | `ts` | `symbol_id` | `ts, last_update_id` | `compress_after = 3 days` (`job_id 1003`) | 2 live chunks |
| `features` | `ts` | `symbol_id` | `ts` | `compress_after = 7 days` (`job_id 1004`) | Populated in Phase 5 |
| `predictions` | `ts` | `symbol_id, model_run_id, horizon_ms` | `ts` | `compress_after = 7 days` (`job_id 1005`) | Populated in Phase 6 |

- **Capstone Retention Override (`0003_capstone_retention_and_compression.sql`):** All 4 user-table TimescaleDB retention policies (`agg_trades` `365d`, `depth_updates` `90d`, `features` `90d`, `predictions` `90d`) were removed so neither live recorded depth data nor `2026-06`–`2026-11` historical rows can ever be dropped automatically (`0` `policy_retention` jobs remain on user hypertables).
- **Continuous Aggregates (`materialized_only = true`):**
  - `klines_5m_cagg` (`job_id 1010`, 5m buckets over `klines_1m`): **17,280** materialized buckets covering `2026-11-01 00:00:00+00` to `2026-11-30 23:55:00+00` across `BTCUSDT` and `ETHUSDT`.
  - `depth_health_1m_cagg` (`job_id 1011`, 1m buckets over `depth_updates`): live event count, min/max update IDs, and average/max ingestion lag in ms.

---

## 5. Idempotent Historical Bulk Loader (`2026-11` Verified Run)

All monthly Spot archives were downloaded one file at a time from `data.binance.vision`, verified against official `.CHECKSUM` SHA-256 digests, streamed via PostgreSQL binary/CSV `COPY` into per-batch `TEMP TABLE staging_* ON COMMIT DROP`, inserted via `INSERT ... ON CONFLICT DO NOTHING` before chunk compression, matched against exact CSV line counts (`source = 'historical'`), and deleted immediately from `data/tmp` after verification:

| Archive (`2026-11`) | ZIP Bytes | SHA-256 Verified | CSV Rows | Final DB Historical Count | Rerun Added Rows |
|---|---|---|---|---|---|
| `BTCUSDT-1m-2026-11.zip` | `2,108,275` | `3df0dc85c91e2bbfa94ffeeb2ad8892361cd53321858765585f4dac472cf20ab` | `43,200` | `43,200` | `0` (`16.22s`) |
| `ETHUSDT-1m-2026-11.zip` | `1,988,239` | `3289e7714d09646ee1e7febc5c2c68fe72e16aa1d2cd9a1e17771978ac31d427` | `43,200` | `43,200` | `0` (`13.90s`) |
| `ETHUSDT-aggTrades-2026-11.zip` | `346,143,947` | `2407db110def14860dea2ce457cf2283898b4148e2009b54bb3ae915d8e44797` | `22,676,793` | `22,676,793` | `0` (`913.64s`) |
| `BTCUSDT-aggTrades-2026-11.zip` | `496,213,877` | `57098ff616e2fe6e7a7a9f8c4a92c16987ce7f5a3d3b9a74361a27c88b72d4c0` | `33,784,026` | `33,784,026` | `0` (`1,687.04s`) |
| **Total** | **`846,454,338`** | **4 / 4 verified** | **`56,547,219`** | **`56,547,219`** | **`0` rows added** |

Total PostgreSQL database size after indexing + TimescaleDB compression dropped from ~`14 GB` uncompressed to **`1,246 MB` (`1,306,801,843` bytes)**, with total `D:\LOBLab\data\pgdata` disk footprint (including WAL & system tables) at **`2.05 GiB`** and `D:\LOBLab\data\tmp` at **`0 B`**.

---

## 6. `EXPLAIN (ANALYZE, BUFFERS)` Before & After Indexing (`0005_historical_query_indexes.sql`)

Measured on live uncompressed `agg_trades` (`56.46M+` rows across 32 chunks) after running `ANALYZE agg_trades;`:

### Query 1: Trade-ID Point Lookup Without Timestamp Predicate

```sql
EXPLAIN (ANALYZE, BUFFERS)
SELECT agg_trade_id, ts, price_scaled, qty_scaled, is_buyer_maker
FROM agg_trades
WHERE symbol_id = 1 AND agg_trade_id = 4118713051;
```

- **Why slow before:** Composite primary key `(symbol_id, ts, agg_trade_id)` puts `ts` ahead of `agg_trade_id`, forcing PostgreSQL to walk every chunk's PK subtree (`shared read=304700`) or `Seq Scan` (`_hyper_1_35_chunk`, `396,750` rows filtered).
- **Index added:** `idx_agg_trades_symbol_agg_id ON agg_trades (symbol_id, agg_trade_id)` (`1,713 MB` across uncompressed chunks).

| Metric | Before `0005` | After `0005` | Speedup / Reduction |
|---|---|---|---|
| Plan Type | `Append` over PK + `Seq Scan` | `Append` over `Index Scan` (`idx_agg_trades_symbol_agg_id`) | Direct `(symbol_id, agg_trade_id)` seek |
| Shared Buffers | `shared hit=223 read=304700` (**304,923**) | `shared hit=5 read=94` (**99**) | **3,080x fewer pages** |
| Planning Time | `347.098 ms` | `153.430 ms` | `2.26x` |
| Execution Time | **`96,662.072 ms`** | **`39.586 ms`** | **`2,441.8x faster`** |

### Query 2: Large Block / Whale Print Scan (`>= 10.0` Base Asset Units)

```sql
EXPLAIN (ANALYZE, BUFFERS)
SELECT ts, agg_trade_id, price_scaled, qty_scaled
FROM agg_trades
WHERE symbol_id = 1
  AND ts >= '2026-11-10 00:00:00+00'
  AND ts < '2026-11-17 00:00:00+00'
  AND qty_scaled >= 1000000000
ORDER BY ts DESC
LIMIT 20;
```

- **Why slow before:** Scanning `idx_agg_trades_symbol_ts` DESC discarded **`4,250,407` rows** via filter before collecting 20 fills >= 10 BTC.
- **Index added:** Partial covering index `idx_agg_trades_whale_qty ON agg_trades (symbol_id, ts DESC, qty_scaled) INCLUDE (agg_trade_id, price_scaled) WHERE qty_scaled >= 1000000000` (`8,032 kB` total uncompressed footprint!).

| Metric | Before `0005` | After `0005` | Speedup / Reduction |
|---|---|---|---|
| Plan Type | `ChunkAppend` `Index Scan` + `Filter` | `ChunkAppend` **`Index Only Scan`** (`Heap Fetches: 1`) | Covering partial B-tree |
| Rows Discarded by Filter | `4,250,407` | `0` | Exact predicate match |
| Shared Buffers | `shared hit=463559 read=70437` (**533,996**) | `shared hit=4 read=7` (**11**) | **48,545x fewer pages** |
| Planning Time | `72.663 ms` | `0.656 ms` | `110.8x` |
| Execution Time | **`22,902.007 ms`** | **`6.604 ms`** | **`3,467.9x faster`** |
