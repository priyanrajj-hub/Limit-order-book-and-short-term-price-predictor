use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::postgres::PgPoolOptions;
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct SymbolMeta {
    pub symbol_id: i16,
    pub symbol: String,
    pub base_asset: String,
    pub quote_asset: String,
    pub price_scale: i64,
    pub qty_scale: i64,
    pub tick_size_scaled: i64,
    pub step_size_scaled: i64,
    pub is_active: bool,
}

#[derive(Debug, Clone)]
pub struct DepthUpdateRow {
    pub symbol_id: i16,
    pub ts: DateTime<Utc>,
    pub received_at: DateTime<Utc>,
    pub first_update_id: i64,
    pub final_update_id: i64,
    pub bid_prices_scaled: Vec<i64>,
    pub bid_qtys_scaled: Vec<i64>,
    pub ask_prices_scaled: Vec<i64>,
    pub ask_qtys_scaled: Vec<i64>,
}

#[derive(Debug, Clone)]
pub struct AggTradeRow {
    pub symbol_id: i16,
    pub agg_trade_id: i64,
    pub ts: DateTime<Utc>,
    pub price_scaled: i64,
    pub qty_scaled: i64,
    pub first_trade_id: i64,
    pub last_trade_id: i64,
    pub is_buyer_maker: bool,
    pub is_best_match: bool,
    pub source: &'static str,
}

#[derive(Debug, Clone)]
pub struct GapInsert {
    pub symbol_id: i16,
    pub expected_next_id: Option<i64>,
    pub received_first_id: Option<i64>,
    pub reason: String,
    pub details: Option<String>,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct SymbolStatus {
    pub symbol: String,
    pub depth_update_count: i64,
    pub snapshot_count: i64,
    pub agg_trade_count: i64,
    pub gap_count: i64,
    pub min_depth_ts: Option<DateTime<Utc>>,
    pub max_depth_ts: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct SymbolGapCount {
    pub symbol: String,
    pub reason: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthSummary {
    pub symbols: Vec<SymbolStatus>,
    pub gaps_by_reason: Vec<SymbolGapCount>,
}

pub async fn connect_pool(database_url: &str, max_connections: u32) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(Duration::from_secs(10))
        .connect(database_url)
        .await
}

pub async fn run_migrations(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    sqlx::migrate!("../../db/migrations").run(pool).await
}

pub async fn load_active_symbols(
    pool: &PgPool,
    filter: &[String],
) -> Result<HashMap<String, SymbolMeta>, sqlx::Error> {
    let rows = sqlx::query_as::<_, SymbolMeta>(
        r#"
        SELECT symbol_id, symbol, base_asset, quote_asset,
               price_scale, qty_scale, tick_size_scaled, step_size_scaled, is_active
        FROM symbols
        WHERE is_active = TRUE
        ORDER BY symbol_id
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut out = HashMap::new();
    for row in rows {
        if filter.is_empty() || filter.iter().any(|s| s.eq_ignore_ascii_case(&row.symbol)) {
            out.insert(row.symbol.clone(), row);
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_book_snapshot(
    pool: &PgPool,
    symbol_id: i16,
    ts: DateTime<Utc>,
    last_update_id: i64,
    snapshot_kind: &str,
    bid_prices_scaled: &[i64],
    bid_qtys_scaled: &[i64],
    ask_prices_scaled: &[i64],
    ask_qtys_scaled: &[i64],
) -> Result<u64, sqlx::Error> {
    let res = sqlx::query(
        r#"
        INSERT INTO book_snapshots (
            symbol_id, ts, last_update_id, snapshot_kind,
            bid_prices_scaled, bid_qtys_scaled, ask_prices_scaled, ask_qtys_scaled
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        ON CONFLICT (symbol_id, ts, last_update_id) DO NOTHING
        "#,
    )
    .bind(symbol_id)
    .bind(ts)
    .bind(last_update_id)
    .bind(snapshot_kind)
    .bind(bid_prices_scaled)
    .bind(bid_qtys_scaled)
    .bind(ask_prices_scaled)
    .bind(ask_qtys_scaled)
    .execute(pool)
    .await?;

    Ok(res.rows_affected())
}

pub async fn insert_depth_updates_batch(
    pool: &PgPool,
    rows: &[DepthUpdateRow],
) -> Result<u64, sqlx::Error> {
    if rows.is_empty() {
        return Ok(0);
    }

    let mut total_affected = 0u64;
    for chunk in rows.chunks(500) {
        let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(
            "INSERT INTO depth_updates (
                symbol_id, ts, received_at, first_update_id, final_update_id,
                bid_prices_scaled, bid_qtys_scaled, ask_prices_scaled, ask_qtys_scaled
            ) ",
        );
        qb.push_values(chunk, |mut b, row| {
            b.push_bind(row.symbol_id)
                .push_bind(row.ts)
                .push_bind(row.received_at)
                .push_bind(row.first_update_id)
                .push_bind(row.final_update_id)
                .push_bind(&row.bid_prices_scaled)
                .push_bind(&row.bid_qtys_scaled)
                .push_bind(&row.ask_prices_scaled)
                .push_bind(&row.ask_qtys_scaled);
        });
        qb.push(" ON CONFLICT (symbol_id, ts, final_update_id) DO NOTHING");
        let res = qb.build().execute(pool).await?;
        total_affected += res.rows_affected();
    }

    Ok(total_affected)
}

pub async fn insert_agg_trades_batch(
    pool: &PgPool,
    rows: &[AggTradeRow],
) -> Result<u64, sqlx::Error> {
    if rows.is_empty() {
        return Ok(0);
    }

    let mut total_affected = 0u64;
    for chunk in rows.chunks(1000) {
        let mut symbol_ids = Vec::with_capacity(chunk.len());
        let mut agg_ids = Vec::with_capacity(chunk.len());
        let mut timestamps = Vec::with_capacity(chunk.len());
        let mut prices = Vec::with_capacity(chunk.len());
        let mut qtys = Vec::with_capacity(chunk.len());
        let mut first_ids = Vec::with_capacity(chunk.len());
        let mut last_ids = Vec::with_capacity(chunk.len());
        let mut buyer_makers = Vec::with_capacity(chunk.len());
        let mut best_matches = Vec::with_capacity(chunk.len());
        let mut sources = Vec::with_capacity(chunk.len());

        for r in chunk {
            symbol_ids.push(r.symbol_id);
            agg_ids.push(r.agg_trade_id);
            timestamps.push(r.ts);
            prices.push(r.price_scaled);
            qtys.push(r.qty_scaled);
            first_ids.push(r.first_trade_id);
            last_ids.push(r.last_trade_id);
            buyer_makers.push(r.is_buyer_maker);
            best_matches.push(r.is_best_match);
            sources.push(r.source);
        }

        let res = sqlx::query(
            r#"
            INSERT INTO agg_trades (
                symbol_id, agg_trade_id, ts, price_scaled, qty_scaled,
                first_trade_id, last_trade_id, is_buyer_maker, is_best_match, source
            )
            SELECT * FROM UNNEST(
                $1::SMALLINT[], $2::BIGINT[], $3::TIMESTAMPTZ[], $4::BIGINT[], $5::BIGINT[],
                $6::BIGINT[], $7::BIGINT[], $8::BOOLEAN[], $9::BOOLEAN[], $10::TEXT[]
            )
            ON CONFLICT (symbol_id, ts, agg_trade_id) DO NOTHING
            "#,
        )
        .bind(&symbol_ids)
        .bind(&agg_ids)
        .bind(&timestamps)
        .bind(&prices)
        .bind(&qtys)
        .bind(&first_ids)
        .bind(&last_ids)
        .bind(&buyer_makers)
        .bind(&best_matches)
        .bind(&sources)
        .execute(pool)
        .await?;

        total_affected += res.rows_affected();
    }

    Ok(total_affected)
}

pub async fn insert_data_gap(pool: &PgPool, gap: &GapInsert) -> Result<i64, sqlx::Error> {
    let gap_id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO data_gaps (symbol_id, expected_next_id, received_first_id, reason, details)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING gap_id
        "#,
    )
    .bind(gap.symbol_id)
    .bind(gap.expected_next_id)
    .bind(gap.received_first_id)
    .bind(&gap.reason)
    .bind(&gap.details)
    .fetch_one(pool)
    .await?;

    Ok(gap_id)
}

pub async fn mark_gap_recovered(pool: &PgPool, gap_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        UPDATE data_gaps
        SET recovered_at = NOW()
        WHERE gap_id = $1 AND recovered_at IS NULL
        "#,
    )
    .bind(gap_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn latest_depth_update_id(
    pool: &PgPool,
    symbol_id: i16,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        r#"
        SELECT final_update_id
        FROM depth_updates
        WHERE symbol_id = $1
        ORDER BY ts DESC, final_update_id DESC
        LIMIT 1
        "#,
    )
    .bind(symbol_id)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct IngestFileRecord {
    pub file_id: i64,
    pub symbol_id: i16,
    pub dataset_type: String,
    pub file_name: String,
    pub sha256_expected: String,
    pub sha256_actual: String,
    pub checksum_verified: bool,
    pub byte_size: i64,
    pub csv_row_count: i64,
    pub inserted_row_count: i64,
    pub status: String,
}

#[derive(Debug, Clone)]
pub struct IngestFileUpsert {
    pub symbol_id: i16,
    pub dataset_type: String,
    pub file_name: String,
    pub source_url: String,
    pub sha256_expected: String,
    pub sha256_actual: String,
    pub checksum_verified: bool,
    pub byte_size: i64,
    pub csv_row_count: i64,
    pub inserted_row_count: i64,
    pub status: String,
}

pub async fn get_loaded_ingest_file(
    pool: &PgPool,
    file_name: &str,
) -> Result<Option<IngestFileRecord>, sqlx::Error> {
    sqlx::query_as::<_, IngestFileRecord>(
        r#"
        SELECT file_id, symbol_id, dataset_type, file_name,
               sha256_expected::TEXT AS sha256_expected,
               sha256_actual::TEXT AS sha256_actual,
               checksum_verified, byte_size, csv_row_count, inserted_row_count, status
        FROM ingest_files
        WHERE file_name = $1
        "#,
    )
    .bind(file_name)
    .fetch_optional(pool)
    .await
}

pub async fn upsert_ingest_file(pool: &PgPool, rec: &IngestFileUpsert) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"
        INSERT INTO ingest_files (
            symbol_id, dataset_type, file_name, source_url,
            sha256_expected, sha256_actual, checksum_verified,
            byte_size, csv_row_count, inserted_row_count, status, loaded_at
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, NOW())
        ON CONFLICT (file_name) DO UPDATE SET
            sha256_expected = EXCLUDED.sha256_expected,
            sha256_actual = EXCLUDED.sha256_actual,
            checksum_verified = EXCLUDED.checksum_verified,
            byte_size = EXCLUDED.byte_size,
            csv_row_count = EXCLUDED.csv_row_count,
            inserted_row_count = EXCLUDED.inserted_row_count,
            status = EXCLUDED.status,
            loaded_at = NOW()
        RETURNING file_id
        "#,
    )
    .bind(rec.symbol_id)
    .bind(&rec.dataset_type)
    .bind(&rec.file_name)
    .bind(&rec.source_url)
    .bind(&rec.sha256_expected)
    .bind(&rec.sha256_actual)
    .bind(rec.checksum_verified)
    .bind(rec.byte_size)
    .bind(rec.csv_row_count)
    .bind(rec.inserted_row_count)
    .bind(&rec.status)
    .fetch_one(pool)
    .await
}

pub async fn query_health_summary(pool: &PgPool) -> Result<HealthSummary, sqlx::Error> {
    let symbols = sqlx::query_as::<_, SymbolStatus>(
        r#"
        SELECT
            s.symbol,
            (SELECT COUNT(*) FROM depth_updates d WHERE d.symbol_id = s.symbol_id) AS depth_update_count,
            (SELECT COUNT(*) FROM book_snapshots b WHERE b.symbol_id = s.symbol_id) AS snapshot_count,
            (SELECT COUNT(*) FROM agg_trades t WHERE t.symbol_id = s.symbol_id) AS agg_trade_count,
            (SELECT COUNT(*) FROM data_gaps g WHERE g.symbol_id = s.symbol_id) AS gap_count,
            (SELECT MIN(ts) FROM depth_updates d WHERE d.symbol_id = s.symbol_id) AS min_depth_ts,
            (SELECT MAX(ts) FROM depth_updates d WHERE d.symbol_id = s.symbol_id) AS max_depth_ts
        FROM symbols s
        WHERE s.is_active = TRUE
        ORDER BY s.symbol_id
        "#,
    )
    .fetch_all(pool)
    .await?;

    let gaps_by_reason = sqlx::query_as::<_, SymbolGapCount>(
        r#"
        SELECT s.symbol, g.reason, COUNT(*)::BIGINT AS count
        FROM data_gaps g
        JOIN symbols s ON s.symbol_id = g.symbol_id
        GROUP BY s.symbol, g.reason
        ORDER BY s.symbol, g.reason
        "#,
    )
    .fetch_all(pool)
    .await?;

    Ok(HealthSummary {
        symbols,
        gaps_by_reason,
    })
}
