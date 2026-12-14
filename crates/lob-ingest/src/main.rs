use std::time::Duration;

use clap::{Parser, Subcommand};
use lob_db::{connect_pool, load_active_symbols, query_health_summary, run_migrations};
use lob_ingest::config::IngestConfig;
use lob_ingest::historical::{DatasetKind, estimate_historical, load_historical};
use lob_ingest::recorder::run_live_recorder;
use lob_ingest::verify::verify_periodic_snapshots;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "lob-ingest",
    version,
    about = "LOBLab market-data recorder and loader"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run database schema & TimescaleDB migrations only
    Migrate,
    /// Run continuous Binance Spot live order-book & aggTrade recorder
    Record {
        /// Optional duration cap in seconds (omit for continuous 24/7 recording)
        #[arg(long)]
        duration_secs: Option<u64>,
    },
    /// Print current database ingestion & gap summary as JSON
    Status,
    /// Replay stored sync_init/resync snapshots + depth_updates and verify level-by-level against periodic_verify
    VerifySnapshots,
    /// Estimate rows, disk usage, and load time before downloading historical archives
    EstimateHistorical {
        /// Comma-separated symbols (defaults to LOB_SYMBOLS)
        #[arg(long)]
        symbols: Option<String>,
        /// Comma-separated YYYY-MM months (defaults to HISTORICAL_MONTHS)
        #[arg(long)]
        months: Option<String>,
        /// Comma-separated datasets: klines_1m,aggTrades
        #[arg(long, default_value = "klines_1m,aggTrades")]
        datasets: String,
    },
    /// Download, verify SHA-256, COPY into staging, and load historical data idempotently
    LoadHistorical {
        /// Comma-separated symbols (defaults to LOB_SYMBOLS)
        #[arg(long)]
        symbols: Option<String>,
        /// Comma-separated YYYY-MM months (defaults to HISTORICAL_MONTHS)
        #[arg(long)]
        months: Option<String>,
        /// Comma-separated datasets: klines_1m,aggTrades
        #[arg(long, default_value = "klines_1m,aggTrades")]
        datasets: String,
        /// Re-stream already-loaded files through COPY + ON CONFLICT DO NOTHING to prove 0 rows added
        #[arg(long, default_value_t = false)]
        verify_rerun: bool,
    },
    /// Compress TimescaleDB agg_trades and depth_updates chunks older than 1 day
    CompressHistorical,
}

fn parse_csv_list(raw: Option<String>, fallback: &[String], upper: bool) -> Vec<String> {
    match raw {
        Some(s) => s
            .split(',')
            .map(|x| {
                let t = x.trim();
                if upper {
                    t.to_ascii_uppercase()
                } else {
                    t.to_string()
                }
            })
            .filter(|x| !x.is_empty())
            .collect(),
        None => fallback.to_vec(),
    }
}

fn parse_datasets(raw: &str) -> anyhow::Result<Vec<DatasetKind>> {
    raw.split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(DatasetKind::parse_cli)
        .collect()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let _ = dotenvy::dotenv();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn")),
        )
        .init();

    let cli = Cli::parse();
    let cfg = IngestConfig::from_env()?;
    let pool = connect_pool(&cfg.database_url, 8).await?;

    match cli.command {
        Commands::Migrate => {
            info!("running database migrations");
            run_migrations(&pool).await?;
            info!("migrations completed successfully");
        }
        Commands::Record { duration_secs } => {
            info!("running migrations before starting live recorder");
            run_migrations(&pool).await?;
            let symbols = load_active_symbols(&pool, &cfg.symbols).await?;
            anyhow::ensure!(
                symbols.len() == cfg.symbols.len(),
                "some configured symbols were missing in symbols table: configured={:?}, found={:?}",
                cfg.symbols,
                symbols.keys().collect::<Vec<_>>()
            );
            info!(symbols = ?symbols.keys().collect::<Vec<_>>(), "starting live recorder");
            run_live_recorder(pool, cfg, symbols, duration_secs.map(Duration::from_secs)).await?;
        }
        Commands::Status => {
            let summary = query_health_summary(&pool).await?;
            println!("{}", serde_json::to_string_pretty(&summary)?);
        }
        Commands::VerifySnapshots => {
            let reports = verify_periodic_snapshots(&pool).await?;
            println!("{}", serde_json::to_string_pretty(&reports)?);
        }
        Commands::EstimateHistorical {
            symbols,
            months,
            datasets,
        } => {
            let syms = parse_csv_list(symbols, &cfg.symbols, true);
            let mths = parse_csv_list(months, &cfg.historical_months, false);
            let ds = parse_datasets(&datasets)?;
            let est = estimate_historical(&pool, &cfg, &syms, &mths, &ds).await?;
            println!("{}", serde_json::to_string_pretty(&est)?);
        }
        Commands::LoadHistorical {
            symbols,
            months,
            datasets,
            verify_rerun,
        } => {
            run_migrations(&pool).await?;
            let syms = parse_csv_list(symbols, &cfg.symbols, true);
            let mths = parse_csv_list(months, &cfg.historical_months, false);
            let ds = parse_datasets(&datasets)?;
            let symbols_map = load_active_symbols(&pool, &syms).await?;
            let reports =
                load_historical(&pool, &cfg, &symbols_map, &syms, &mths, &ds, verify_rerun).await?;
            println!("{}", serde_json::to_string_pretty(&reports)?);
        }
        Commands::CompressHistorical => {
            let agg_chunks: Vec<String> = sqlx::query_scalar(
                "SELECT compress_chunk(c, if_not_compressed => true)::TEXT FROM show_chunks('agg_trades', older_than => INTERVAL '1 day') c",
            )
            .fetch_all(&pool)
            .await?;
            let depth_chunks: Vec<String> = sqlx::query_scalar(
                "SELECT compress_chunk(c, if_not_compressed => true)::TEXT FROM show_chunks('depth_updates', older_than => INTERVAL '1 day') c",
            )
            .fetch_all(&pool)
            .await?;
            let kline_chunks: Vec<String> = sqlx::query_scalar(
                "SELECT compress_chunk(c, if_not_compressed => true)::TEXT FROM show_chunks('klines_1m', older_than => INTERVAL '1 day') c",
            )
            .fetch_all(&pool)
            .await?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "compressed_agg_trades_chunks": agg_chunks.len(),
                    "compressed_depth_updates_chunks": depth_chunks.len(),
                    "compressed_klines_1m_chunks": kline_chunks.len(),
                }))?
            );
        }
    }

    Ok(())
}
