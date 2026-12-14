use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDate, Utc};
use futures_util::StreamExt;
use lob_db::{
    IngestFileUpsert, SymbolMeta, get_loaded_ingest_file, parse_binance_ts_utc, parse_scaled_1e8,
    upsert_ingest_file,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tracing::{info, warn};
use zip::ZipArchive;

use crate::config::IngestConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatasetKind {
    Klines1m,
    AggTrades,
}

impl DatasetKind {
    pub fn as_db_str(self) -> &'static str {
        match self {
            DatasetKind::Klines1m => "klines_1m",
            DatasetKind::AggTrades => "aggTrades",
        }
    }

    pub fn parse_cli(s: &str) -> anyhow::Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "klines_1m" | "klines" | "1m" => Ok(DatasetKind::Klines1m),
            "aggtrades" | "agg_trades" => Ok(DatasetKind::AggTrades),
            other => anyhow::bail!("unsupported dataset kind: {other}"),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ArchiveSpec {
    pub symbol: String,
    pub dataset: String,
    pub month: String,
    pub file_name: String,
    pub zip_url: String,
    pub checksum_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileEstimate {
    pub symbol: String,
    pub dataset: String,
    pub month: String,
    pub file_name: String,
    pub zip_bytes: u64,
    pub est_csv_bytes: u64,
    pub est_rows: u64,
    pub est_db_uncompressed_bytes: u64,
    pub est_db_compressed_bytes: u64,
    pub est_load_secs_low: u64,
    pub est_load_secs_high: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HistoricalEstimateReport {
    pub current_data_dir_bytes: u64,
    pub warn_budget_bytes: u64,
    pub hard_budget_bytes: u64,
    pub files: Vec<FileEstimate>,
    pub total_zip_bytes: u64,
    pub total_est_rows: u64,
    pub total_est_db_uncompressed_bytes: u64,
    pub total_est_db_compressed_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileLoadReport {
    pub file_name: String,
    pub symbol: String,
    pub dataset: String,
    pub sha256_expected: String,
    pub sha256_actual: String,
    pub checksum_verified: bool,
    pub zip_bytes: u64,
    pub csv_row_count: i64,
    pub inserted_row_count: i64,
    pub table_count_before: i64,
    pub table_count_after: i64,
    pub elapsed_secs: f64,
    pub data_dir_bytes_after: u64,
    pub skipped_already_loaded: bool,
    pub rerun_verification: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetStatus {
    Ok,
    Warning,
    Exceeded,
}

pub fn directory_size_bytes(path: &Path) -> std::io::Result<u64> {
    directory_size_bytes_filtered(path, false)
}

pub fn directory_size_bytes_excluding_pgdata(path: &Path) -> std::io::Result<u64> {
    directory_size_bytes_filtered(path, true)
}

fn directory_size_bytes_filtered(path: &Path, skip_pgdata: bool) -> std::io::Result<u64> {
    if !path.exists() {
        return Ok(0);
    }
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(it) => it,
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied && skip_pgdata => {
                continue;
            }
            Err(err) => return Err(err),
        };
        for entry in entries {
            let entry = entry?;
            if skip_pgdata && entry.file_name() == "pgdata" {
                continue;
            }
            let meta = entry.metadata()?;
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    Ok(total)
}

pub async fn project_data_bytes(pool: &PgPool, data_dir: &Path) -> anyhow::Result<u64> {
    let db_and_wal: i64 = sqlx::query_scalar(
        r#"
        SELECT (
            COALESCE(pg_database_size(current_database()), 0)
            + COALESCE((SELECT SUM(size)::BIGINT FROM pg_ls_waldir()), 0)
        )::BIGINT
        "#,
    )
    .fetch_one(pool)
    .await?;
    let local_files = directory_size_bytes_excluding_pgdata(data_dir)?;
    Ok((db_and_wal.max(0) as u64).saturating_add(local_files))
}

pub async fn check_project_data_budget(
    pool: &PgPool,
    data_dir: &Path,
    warn_bytes: u64,
    hard_bytes: u64,
    extra_projected_bytes: u64,
) -> anyhow::Result<(u64, BudgetStatus)> {
    let used = project_data_bytes(pool, data_dir).await?;
    evaluate_data_budget(used, warn_bytes, hard_bytes, extra_projected_bytes)
}

pub fn check_data_budget(
    data_dir: &Path,
    warn_bytes: u64,
    hard_bytes: u64,
    extra_projected_bytes: u64,
) -> anyhow::Result<(u64, BudgetStatus)> {
    let used = directory_size_bytes(data_dir)?;
    evaluate_data_budget(used, warn_bytes, hard_bytes, extra_projected_bytes)
}

fn evaluate_data_budget(
    used: u64,
    warn_bytes: u64,
    hard_bytes: u64,
    extra_projected_bytes: u64,
) -> anyhow::Result<(u64, BudgetStatus)> {
    let projected = used.saturating_add(extra_projected_bytes);
    if used >= hard_bytes || projected >= hard_bytes {
        anyhow::bail!(
            "data budget hard limit reached: current={:.2} GiB, projected={:.2} GiB, limit={:.2} GiB",
            used as f64 / 1_073_741_824.0,
            projected as f64 / 1_073_741_824.0,
            hard_bytes as f64 / 1_073_741_824.0,
        );
    }
    if used >= warn_bytes || projected >= warn_bytes {
        warn!(
            used_gib = format!("{:.2}", used as f64 / 1_073_741_824.0),
            projected_gib = format!("{:.2}", projected as f64 / 1_073_741_824.0),
            warn_gib = format!("{:.2}", warn_bytes as f64 / 1_073_741_824.0),
            "approaching 25 GiB project data budget"
        );
        return Ok((used, BudgetStatus::Warning));
    }
    Ok((used, BudgetStatus::Ok))
}

pub fn build_archive_specs(
    vision_base: &str,
    symbols: &[String],
    months: &[String],
    datasets: &[DatasetKind],
) -> Vec<ArchiveSpec> {
    let mut specs = Vec::new();
    for month in months {
        for sym in symbols {
            for ds in datasets {
                let (file_name, rel_path) = match ds {
                    DatasetKind::Klines1m => (
                        format!("{sym}-1m-{month}.zip"),
                        format!("data/spot/monthly/klines/{sym}/1m/{sym}-1m-{month}.zip"),
                    ),
                    DatasetKind::AggTrades => (
                        format!("{sym}-aggTrades-{month}.zip"),
                        format!("data/spot/monthly/aggTrades/{sym}/{sym}-aggTrades-{month}.zip"),
                    ),
                };
                let zip_url = format!("{vision_base}/{rel_path}");
                let checksum_url = format!("{zip_url}.CHECKSUM");
                specs.push(ArchiveSpec {
                    symbol: sym.clone(),
                    dataset: ds.as_db_str().to_string(),
                    month: month.clone(),
                    file_name,
                    zip_url,
                    checksum_url,
                });
            }
        }
    }
    specs
}

pub fn parse_checksum_file(contents: &str) -> anyhow::Result<String> {
    let token = contents
        .split_whitespace()
        .next()
        .ok_or_else(|| anyhow::anyhow!("empty checksum file"))?
        .to_ascii_lowercase();
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        anyhow::bail!("invalid SHA-256 hex token in checksum file: {token:?}");
    }
    Ok(token)
}

pub fn compute_file_sha256(path: &Path) -> anyhow::Result<String> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(1024 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub async fn estimate_historical(
    pool: &PgPool,
    cfg: &IngestConfig,
    symbols: &[String],
    months: &[String],
    datasets: &[DatasetKind],
) -> anyhow::Result<HistoricalEstimateReport> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("loblab-ingest/0.1")
        .build()?;

    let current_data_dir_bytes = project_data_bytes(pool, &cfg.data_dir).await?;
    let specs = build_archive_specs(&cfg.vision_base, symbols, months, datasets);
    let mut files = Vec::with_capacity(specs.len());

    let mut total_zip_bytes = 0u64;
    let mut total_est_rows = 0u64;
    let mut total_est_db_uncompressed_bytes = 0u64;
    let mut total_est_db_compressed_bytes = 0u64;

    for spec in specs {
        let head = http.head(&spec.zip_url).send().await?.error_for_status()?;
        let zip_bytes = head
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or_else(|| anyhow::anyhow!("missing Content-Length for {}", spec.zip_url))?;

        let (est_csv_bytes, est_rows, est_db_uncomp, est_db_comp, low_s, high_s) =
            if spec.dataset == "klines_1m" {
                let csv_b = (zip_bytes as f64 * 3.19) as u64;
                let rows = 43_200; // 30d * 1440m
                (csv_b, rows, rows * 180, rows * 40, 1, 3)
            } else {
                // Empirical 2026-12-10 daily sample: 5.88x zip->csv, ~82 B/CSV row
                let csv_b = (zip_bytes as f64 * 5.88) as u64;
                let rows = csv_b / 82;
                // Heap + PK + time index ~150 B/row uncompressed, ~30 B/row Timescale compressed
                (
                    csv_b,
                    rows,
                    rows * 150,
                    rows * 30,
                    (rows / 100_000).max(5),
                    (rows / 35_000).max(15),
                )
            };

        total_zip_bytes += zip_bytes;
        total_est_rows += est_rows;
        total_est_db_uncompressed_bytes += est_db_uncomp;
        total_est_db_compressed_bytes += est_db_comp;

        files.push(FileEstimate {
            symbol: spec.symbol,
            dataset: spec.dataset,
            month: spec.month,
            file_name: spec.file_name,
            zip_bytes,
            est_csv_bytes,
            est_rows,
            est_db_uncompressed_bytes: est_db_uncomp,
            est_db_compressed_bytes: est_db_comp,
            est_load_secs_low: low_s,
            est_load_secs_high: high_s,
        });
    }

    Ok(HistoricalEstimateReport {
        current_data_dir_bytes,
        warn_budget_bytes: cfg.data_budget_warn_bytes,
        hard_budget_bytes: cfg.data_budget_hard_bytes,
        files,
        total_zip_bytes,
        total_est_rows,
        total_est_db_uncompressed_bytes,
        total_est_db_compressed_bytes,
    })
}

pub async fn load_historical(
    pool: &PgPool,
    cfg: &IngestConfig,
    symbols_map: &HashMap<String, SymbolMeta>,
    symbols: &[String],
    months: &[String],
    datasets: &[DatasetKind],
    verify_rerun: bool,
) -> anyhow::Result<Vec<FileLoadReport>> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .user_agent("loblab-ingest/0.1")
        .build()?;

    let tmp_dir = cfg.data_dir.join("tmp");
    fs::create_dir_all(&tmp_dir)?;

    let specs = build_archive_specs(&cfg.vision_base, symbols, months, datasets);
    let mut reports = Vec::with_capacity(specs.len());

    for spec in specs {
        let meta = symbols_map
            .get(&spec.symbol)
            .ok_or_else(|| anyhow::anyhow!("symbol {} not found in symbols table", spec.symbol))?;

        if !verify_rerun
            && let Some(existing) = get_loaded_ingest_file(pool, &spec.file_name).await?
            && existing.status == "loaded"
            && existing.checksum_verified
        {
            info!(file = %spec.file_name, csv_rows = existing.csv_row_count, "already loaded and checksum verified; skipping");
            let cur_bytes = project_data_bytes(pool, &cfg.data_dir).await?;
            let count =
                count_symbol_month_rows(pool, &spec.dataset, meta.symbol_id, &spec.month).await?;
            reports.push(FileLoadReport {
                file_name: spec.file_name,
                symbol: spec.symbol,
                dataset: spec.dataset,
                sha256_expected: existing.sha256_expected,
                sha256_actual: existing.sha256_actual,
                checksum_verified: true,
                zip_bytes: existing.byte_size as u64,
                csv_row_count: existing.csv_row_count,
                inserted_row_count: 0,
                table_count_before: count,
                table_count_after: count,
                elapsed_secs: 0.0,
                data_dir_bytes_after: cur_bytes,
                skipped_already_loaded: true,
                rerun_verification: false,
            });
            continue;
        }

        let started = Instant::now();
        let (used_before, _) = check_project_data_budget(
            pool,
            &cfg.data_dir,
            cfg.data_budget_warn_bytes,
            cfg.data_budget_hard_bytes,
            0,
        )
        .await?;
        info!(
            file = %spec.file_name,
            data_dir_gib = format!("{:.3}", used_before as f64 / 1_073_741_824.0),
            "downloading checksum and archive (one file at a time)"
        );

        let checksum_text = http
            .get(&spec.checksum_url)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let sha256_expected = parse_checksum_file(&checksum_text)?;

        let zip_path = tmp_dir.join(&spec.file_name);
        let checksum_path = tmp_dir.join(format!("{}.CHECKSUM", spec.file_name));
        fs::write(&checksum_path, &checksum_text)?;

        let zip_bytes = download_to_file(&http, &spec.zip_url, &zip_path).await?;
        check_project_data_budget(
            pool,
            &cfg.data_dir,
            cfg.data_budget_warn_bytes,
            cfg.data_budget_hard_bytes,
            0,
        )
        .await?;

        let sha256_actual = compute_file_sha256(&zip_path)?;
        if sha256_actual != sha256_expected {
            let _ = fs::remove_file(&zip_path);
            let _ = fs::remove_file(&checksum_path);
            anyhow::bail!(
                "SHA-256 mismatch for {}: expected {}, actual {}",
                spec.file_name,
                sha256_expected,
                sha256_actual
            );
        }
        info!(file = %spec.file_name, sha256 = %sha256_actual, zip_bytes, "checksum verified");

        let table_count_before =
            count_symbol_month_rows(pool, &spec.dataset, meta.symbol_id, &spec.month).await?;

        let file_id = if verify_rerun {
            get_loaded_ingest_file(pool, &spec.file_name)
                .await?
                .map(|r| r.file_id)
                .unwrap_or(0)
        } else {
            upsert_ingest_file(
                pool,
                &IngestFileUpsert {
                    symbol_id: meta.symbol_id,
                    dataset_type: spec.dataset.clone(),
                    file_name: spec.file_name.clone(),
                    source_url: spec.zip_url.clone(),
                    sha256_expected: sha256_expected.clone(),
                    sha256_actual: sha256_actual.clone(),
                    checksum_verified: true,
                    byte_size: zip_bytes as i64,
                    csv_row_count: 0,
                    inserted_row_count: 0,
                    status: "verified".to_string(),
                },
            )
            .await?
        };

        let ingest_file_id_opt = if file_id > 0 { Some(file_id) } else { None };
        let (csv_rows, inserted_rows) = if spec.dataset == "klines_1m" {
            load_klines_zip(pool, cfg, meta.symbol_id, ingest_file_id_opt, &zip_path).await?
        } else {
            load_agg_trades_zip(pool, cfg, meta.symbol_id, ingest_file_id_opt, &zip_path).await?
        };

        let table_count_after =
            count_symbol_month_rows(pool, &spec.dataset, meta.symbol_id, &spec.month).await?;
        if !verify_rerun && table_count_after != csv_rows {
            anyhow::bail!(
                "row count mismatch after loading {}: month_table_count={} vs csv_rows={} (delta={})",
                spec.file_name,
                table_count_after,
                csv_rows,
                table_count_after - table_count_before
            );
        }
        if verify_rerun && (inserted_rows != 0 || table_count_after != table_count_before) {
            anyhow::bail!(
                "idempotency check failed on rerun of {}: inserted_rows={}, delta={}",
                spec.file_name,
                inserted_rows,
                table_count_after - table_count_before
            );
        }

        if !verify_rerun {
            upsert_ingest_file(
                pool,
                &IngestFileUpsert {
                    symbol_id: meta.symbol_id,
                    dataset_type: spec.dataset.clone(),
                    file_name: spec.file_name.clone(),
                    source_url: spec.zip_url.clone(),
                    sha256_expected: sha256_expected.clone(),
                    sha256_actual: sha256_actual.clone(),
                    checksum_verified: true,
                    byte_size: zip_bytes as i64,
                    csv_row_count: csv_rows,
                    inserted_row_count: inserted_rows,
                    status: "loaded".to_string(),
                },
            )
            .await?;
        }

        // Delete ZIP and CHECKSUM immediately after checksum + row count verification
        fs::remove_file(&zip_path)?;
        fs::remove_file(&checksum_path)?;
        let data_dir_bytes_after = project_data_bytes(pool, &cfg.data_dir).await?;
        let elapsed_secs = started.elapsed().as_secs_f64();

        info!(
            file = %spec.file_name,
            csv_rows,
            inserted_rows,
            table_count_after,
            elapsed_secs = format!("{elapsed_secs:.2}"),
            data_dir_gib = format!("{:.3}", data_dir_bytes_after as f64 / 1_073_741_824.0),
            "loaded, verified, and deleted temporary archive"
        );

        reports.push(FileLoadReport {
            file_name: spec.file_name,
            symbol: spec.symbol,
            dataset: spec.dataset,
            sha256_expected,
            sha256_actual,
            checksum_verified: true,
            zip_bytes,
            csv_row_count: csv_rows,
            inserted_row_count: inserted_rows,
            table_count_before,
            table_count_after,
            elapsed_secs,
            data_dir_bytes_after,
            skipped_already_loaded: false,
            rerun_verification: verify_rerun,
        });
    }

    Ok(reports)
}

async fn download_to_file(http: &reqwest::Client, url: &str, dest: &Path) -> anyhow::Result<u64> {
    let resp = http.get(url).send().await?.error_for_status()?;
    let mut stream = resp.bytes_stream();
    let mut out = File::create(dest)?;
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let bytes = chunk?;
        out.write_all(&bytes)?;
        total += bytes.len() as u64;
    }
    out.flush()?;
    Ok(total)
}

pub fn month_bounds_utc(month: &str) -> anyhow::Result<(DateTime<Utc>, DateTime<Utc>)> {
    let parts: Vec<&str> = month.split('-').collect();
    anyhow::ensure!(parts.len() == 2, "invalid YYYY-MM month: {month:?}");
    let year: i32 = parts[0].parse()?;
    let m: u32 = parts[1].parse()?;
    let start_date = NaiveDate::from_ymd_opt(year, m, 1)
        .ok_or_else(|| anyhow::anyhow!("invalid month date: {month:?}"))?;
    let (next_year, next_month) = if m == 12 {
        (year + 1, 1)
    } else {
        (year, m + 1)
    };
    let end_date = NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .ok_or_else(|| anyhow::anyhow!("invalid next month date: {month:?}"))?;
    Ok((
        start_date.and_hms_opt(0, 0, 0).expect("valid").and_utc(),
        end_date.and_hms_opt(0, 0, 0).expect("valid").and_utc(),
    ))
}

async fn count_symbol_month_rows(
    pool: &PgPool,
    dataset: &str,
    symbol_id: i16,
    month: &str,
) -> anyhow::Result<i64> {
    let (start_ts, end_ts) = month_bounds_utc(month)?;
    let count: i64 = match dataset {
        "klines_1m" => {
            sqlx::query_scalar(
                "SELECT COUNT(*)::BIGINT FROM klines_1m WHERE symbol_id = $1 AND open_time >= $2 AND open_time < $3",
            )
            .bind(symbol_id)
            .bind(start_ts)
            .bind(end_ts)
            .fetch_one(pool)
            .await?
        }
        "aggTrades" => {
            sqlx::query_scalar(
                "SELECT COUNT(*)::BIGINT FROM agg_trades WHERE symbol_id = $1 AND ts >= $2 AND ts < $3 AND source = 'historical'",
            )
            .bind(symbol_id)
            .bind(start_ts)
            .bind(end_ts)
            .fetch_one(pool)
            .await?
        }
        other => anyhow::bail!("unknown dataset: {other}"),
    };
    Ok(count)
}

async fn load_klines_zip(
    pool: &PgPool,
    cfg: &IngestConfig,
    symbol_id: i16,
    ingest_file_id: Option<i64>,
    zip_path: &Path,
) -> anyhow::Result<(i64, i64)> {
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)?;
    anyhow::ensure!(archive.len() == 1, "expected 1 CSV entry inside klines zip");
    let entry = archive.by_index(0)?;
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_reader(BufReader::with_capacity(256 * 1024, entry));

    let mut csv_buf = String::with_capacity(2 * 1024 * 1024);
    let mut total_rows = 0i64;
    let mut rec = csv::StringRecord::new();
    while rdr.read_record(&mut rec)? {
        if total_rows == 0
            && rec
                .get(0)
                .is_some_and(|v| v.eq_ignore_ascii_case("open_time"))
        {
            continue;
        }
        format_kline_copy_line(&rec, symbol_id, ingest_file_id, &mut csv_buf)?;
        total_rows += 1;
    }

    check_project_data_budget(
        pool,
        &cfg.data_dir,
        cfg.data_budget_warn_bytes,
        cfg.data_budget_hard_bytes,
        0,
    )
    .await?;

    let mut tx = pool.begin().await?;
    sqlx::query(
        r#"
        CREATE TEMP TABLE staging_klines_1m (
            symbol_id             SMALLINT NOT NULL,
            open_time             TIMESTAMPTZ NOT NULL,
            close_time            TIMESTAMPTZ NOT NULL,
            open_scaled           BIGINT NOT NULL,
            high_scaled           BIGINT NOT NULL,
            low_scaled            BIGINT NOT NULL,
            close_scaled          BIGINT NOT NULL,
            volume_scaled         BIGINT NOT NULL,
            quote_volume          NUMERIC(24, 8) NOT NULL,
            trade_count           INTEGER NOT NULL,
            taker_buy_base_scaled BIGINT NOT NULL,
            taker_buy_quote       NUMERIC(24, 8) NOT NULL,
            ingest_file_id        BIGINT
        ) ON COMMIT DROP
        "#,
    )
    .execute(&mut *tx)
    .await?;

    {
        let mut copy = tx
            .copy_in_raw("COPY staging_klines_1m FROM STDIN (FORMAT csv)")
            .await?;
        copy.send(csv_buf.as_bytes()).await?;
        let copied = copy.finish().await?;
        anyhow::ensure!(
            copied as i64 == total_rows,
            "COPY staged {copied} kline rows vs parsed {total_rows}"
        );
    }

    let res = sqlx::query(
        r#"
        INSERT INTO klines_1m (
            symbol_id, open_time, close_time, open_scaled, high_scaled, low_scaled,
            close_scaled, volume_scaled, quote_volume, trade_count,
            taker_buy_base_scaled, taker_buy_quote, ingest_file_id
        )
        SELECT
            symbol_id, open_time, close_time, open_scaled, high_scaled, low_scaled,
            close_scaled, volume_scaled, quote_volume, trade_count,
            taker_buy_base_scaled, taker_buy_quote, ingest_file_id
        FROM staging_klines_1m
        ON CONFLICT (symbol_id, open_time) DO NOTHING
        "#,
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok((total_rows, res.rows_affected() as i64))
}

async fn load_agg_trades_zip(
    pool: &PgPool,
    cfg: &IngestConfig,
    symbol_id: i16,
    ingest_file_id: Option<i64>,
    zip_path: &Path,
) -> anyhow::Result<(i64, i64)> {
    const BATCH_ROWS: usize = 100_000;

    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)?;
    anyhow::ensure!(
        archive.len() == 1,
        "expected 1 CSV entry inside aggTrades zip"
    );
    let entry = archive.by_index(0)?;
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_reader(BufReader::with_capacity(1024 * 1024, entry));

    let mut total_rows = 0i64;
    let mut total_inserted = 0i64;
    let mut batch_rows = 0usize;
    let mut csv_buf = String::with_capacity(12 * 1024 * 1024);
    let mut rec = csv::StringRecord::new();

    while rdr.read_record(&mut rec)? {
        if total_rows == 0
            && rec
                .get(0)
                .is_some_and(|v| v.eq_ignore_ascii_case("agg_trade_id"))
        {
            continue;
        }
        format_agg_trade_copy_line(&rec, symbol_id, ingest_file_id, &mut csv_buf)?;
        total_rows += 1;
        batch_rows += 1;

        if batch_rows >= BATCH_ROWS {
            let ins = flush_agg_staging_batch(pool, &csv_buf, batch_rows).await?;
            total_inserted += ins;
            csv_buf.clear();
            batch_rows = 0;

            if total_rows % 1_000_000 == 0 {
                let (used, _) = check_project_data_budget(
                    pool,
                    &cfg.data_dir,
                    cfg.data_budget_warn_bytes,
                    cfg.data_budget_hard_bytes,
                    0,
                )
                .await?;
                info!(
                    rows_processed = total_rows,
                    inserted_so_far = total_inserted,
                    data_dir_gib = format!("{:.3}", used as f64 / 1_073_741_824.0),
                    "aggTrades COPY staging progress"
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    if batch_rows > 0 {
        let ins = flush_agg_staging_batch(pool, &csv_buf, batch_rows).await?;
        total_inserted += ins;
    }

    Ok((total_rows, total_inserted))
}

async fn flush_agg_staging_batch(
    pool: &PgPool,
    csv_payload: &str,
    expected_rows: usize,
) -> anyhow::Result<i64> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        r#"
        CREATE TEMP TABLE staging_agg_trades (
            symbol_id      SMALLINT NOT NULL,
            agg_trade_id   BIGINT NOT NULL,
            ts             TIMESTAMPTZ NOT NULL,
            price_scaled   BIGINT NOT NULL,
            qty_scaled     BIGINT NOT NULL,
            first_trade_id BIGINT NOT NULL,
            last_trade_id  BIGINT NOT NULL,
            is_buyer_maker BOOLEAN NOT NULL,
            is_best_match  BOOLEAN NOT NULL,
            source         TEXT NOT NULL,
            ingest_file_id BIGINT
        ) ON COMMIT DROP
        "#,
    )
    .execute(&mut *tx)
    .await?;

    {
        let mut copy = tx
            .copy_in_raw("COPY staging_agg_trades FROM STDIN (FORMAT csv)")
            .await?;
        for chunk in csv_payload.as_bytes().chunks(4 * 1024 * 1024) {
            copy.send(chunk).await?;
        }
        let copied = copy.finish().await?;
        anyhow::ensure!(
            copied as usize == expected_rows,
            "COPY staged {copied} agg_trade rows vs expected {expected_rows}"
        );
    }

    let res = sqlx::query(
        r#"
        INSERT INTO agg_trades (
            symbol_id, agg_trade_id, ts, price_scaled, qty_scaled,
            first_trade_id, last_trade_id, is_buyer_maker, is_best_match, source, ingest_file_id
        )
        SELECT
            symbol_id, agg_trade_id, ts, price_scaled, qty_scaled,
            first_trade_id, last_trade_id, is_buyer_maker, is_best_match, source, ingest_file_id
        FROM staging_agg_trades
        ON CONFLICT (symbol_id, ts, agg_trade_id) DO NOTHING
        "#,
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(res.rows_affected() as i64)
}

fn format_kline_copy_line(
    rec: &csv::StringRecord,
    symbol_id: i16,
    ingest_file_id: Option<i64>,
    out: &mut String,
) -> anyhow::Result<()> {
    use std::fmt::Write as _;
    anyhow::ensure!(rec.len() >= 11, "invalid kline record len={}", rec.len());
    let open_ts = parse_binance_ts_utc(rec[0].trim().parse::<i64>()?)?;
    let open = parse_scaled_1e8(&rec[1])?;
    let high = parse_scaled_1e8(&rec[2])?;
    let low = parse_scaled_1e8(&rec[3])?;
    let close = parse_scaled_1e8(&rec[4])?;
    let vol = parse_scaled_1e8(&rec[5])?;
    let close_ts = parse_binance_ts_utc(rec[6].trim().parse::<i64>()?)?;
    let quote_vol = rec[7].trim();
    let trade_cnt = rec[8].trim().parse::<i32>()?;
    let taker_base = parse_scaled_1e8(&rec[9])?;
    let taker_quote = rec[10].trim();

    let file_id_str = ingest_file_id.map_or(String::new(), |v| v.to_string());
    writeln!(
        out,
        "{symbol_id},{},{},{open},{high},{low},{close},{vol},{quote_vol},{trade_cnt},{taker_base},{taker_quote},{file_id_str}",
        open_ts.to_rfc3339(),
        close_ts.to_rfc3339(),
    )?;
    Ok(())
}

fn format_agg_trade_copy_line(
    rec: &csv::StringRecord,
    symbol_id: i16,
    ingest_file_id: Option<i64>,
    out: &mut String,
) -> anyhow::Result<()> {
    use std::fmt::Write as _;
    anyhow::ensure!(rec.len() >= 8, "invalid aggTrade record len={}", rec.len());
    let agg_id = rec[0].trim().parse::<i64>()?;
    let price = parse_scaled_1e8(&rec[1])?;
    let qty = parse_scaled_1e8(&rec[2])?;
    let first_id = rec[3].trim().parse::<i64>()?;
    let last_id = rec[4].trim().parse::<i64>()?;
    let ts = parse_binance_ts_utc(rec[5].trim().parse::<i64>()?)?;
    let is_buyer_maker = parse_py_bool(&rec[6])?;
    let is_best_match = parse_py_bool(&rec[7])?;
    let file_id_str = ingest_file_id.map_or(String::new(), |v| v.to_string());

    writeln!(
        out,
        "{symbol_id},{agg_id},{},{price},{qty},{first_id},{last_id},{is_buyer_maker},{is_best_match},historical,{file_id_str}",
        ts.to_rfc3339(),
    )?;
    Ok(())
}

fn parse_py_bool(s: &str) -> anyhow::Result<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "t" => Ok(true),
        "false" | "0" | "f" => Ok(false),
        other => anyhow::bail!("invalid boolean value: {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_and_rejects_bad_checksum() {
        let valid = "3df0dc85c91e2bbfa94ffeeb2ad8892361cd53321858765585f4dac472cf20ab  BTCUSDT-1m-2026-11.zip\n";
        assert_eq!(
            parse_checksum_file(valid).unwrap(),
            "3df0dc85c91e2bbfa94ffeeb2ad8892361cd53321858765585f4dac472cf20ab"
        );
        assert!(parse_checksum_file("not_a_hash  foo.zip").is_err());
    }

    #[test]
    fn formats_agg_trade_and_kline_copy_lines_with_microseconds() {
        let rec = csv::StringRecord::from(vec![
            "4161163610",
            "50431.94000000",
            "0.00633000",
            "7006745040",
            "7006745041",
            "1796860800250145",
            "True",
            "True",
        ]);
        let mut out = String::new();
        format_agg_trade_copy_line(&rec, 1, Some(42), &mut out).unwrap();
        assert!(out.starts_with("1,4161163610,2026-12-10T00:00:00.250145+00:00,5043194000000,633000,7006745040,7006745041,true,true,historical,42"));

        let krec = csv::StringRecord::from(vec![
            "1793491200000000",
            "77582.02000000",
            "77582.03000000",
            "77533.64000000",
            "77533.64000000",
            "6.73064000",
            "1793491259999999",
            "522009.30140610",
            "1456",
            "2.05071000",
            "159052.97504430",
            "0",
        ]);
        let mut kout = String::new();
        format_kline_copy_line(&krec, 1, Some(7), &mut kout).unwrap();
        assert!(kout.starts_with("1,2026-11-01T00:00:00+00:00,2026-11-01T00:00:59.999999+00:00,7758202000000,7758203000000,7753364000000,7753364000000,673064000,522009.30140610,1456,205071000,159052.97504430,7"));
    }

    #[test]
    fn enforces_20g_warn_and_25g_hard_budget() {
        let dir = std::env::temp_dir().join("loblab_budget_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.bin");
        fs::write(&file, vec![0u8; 1024]).unwrap();

        let (sz, st) = check_data_budget(&dir, 2000, 3000, 0).unwrap();
        assert_eq!(sz, 1024);
        assert_eq!(st, BudgetStatus::Ok);

        let (_, st_warn) = check_data_budget(&dir, 1500, 3000, 600).unwrap();
        assert_eq!(st_warn, BudgetStatus::Warning);

        assert!(check_data_budget(&dir, 1500, 2000, 1000).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn computes_utc_month_bounds() {
        let (s, e) = month_bounds_utc("2026-11").unwrap();
        assert_eq!(s.to_rfc3339(), "2026-11-01T00:00:00+00:00");
        assert_eq!(e.to_rfc3339(), "2026-12-01T00:00:00+00:00");
        let (s2, e2) = month_bounds_utc("2026-12").unwrap();
        assert_eq!(s2.to_rfc3339(), "2026-12-01T00:00:00+00:00");
        assert_eq!(e2.to_rfc3339(), "2027-01-01T00:00:00+00:00");
    }
}
