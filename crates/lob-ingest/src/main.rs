use std::time::Duration;

use clap::{Parser, Subcommand};
use lob_db::{connect_pool, load_active_symbols, query_health_summary, run_migrations};
use lob_ingest::config::IngestConfig;
use lob_ingest::recorder::run_live_recorder;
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
    }

    Ok(())
}
