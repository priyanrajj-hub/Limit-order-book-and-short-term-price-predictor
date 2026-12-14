use std::env;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct IngestConfig {
    pub database_url: String,
    pub symbols: Vec<String>,
    pub rest_base: String,
    pub ws_base: String,
    pub vision_base: String,
    pub data_dir: PathBuf,
    pub historical_months: Vec<String>,
    pub data_budget_warn_bytes: u64,
    pub data_budget_hard_bytes: u64,
    pub depth_snapshot_limit: u32,
    pub depth_stream_interval: String,
    pub periodic_snapshot_interval_secs: u64,
    pub ws_rotate_hours: u64,
    pub batch_flush_ms: u64,
    pub batch_max_events: usize,
}

impl IngestConfig {
    pub fn from_env() -> anyhow::Result<Self> {
        let database_url =
            env::var("DATABASE_URL").map_err(|_| anyhow::anyhow!("DATABASE_URL must be set"))?;
        let symbols_raw = env::var("LOB_SYMBOLS").unwrap_or_else(|_| "BTCUSDT,ETHUSDT".into());
        let symbols: Vec<String> = symbols_raw
            .split(',')
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .collect();
        if symbols.is_empty() {
            anyhow::bail!("LOB_SYMBOLS cannot be empty");
        }

        let rest_base = env::var("BINANCE_REST_BASE")
            .unwrap_or_else(|_| "https://data-api.binance.vision".into())
            .trim_end_matches('/')
            .to_string();
        let ws_base = env::var("BINANCE_WS_BASE")
            .unwrap_or_else(|_| "wss://data-stream.binance.vision".into())
            .trim_end_matches('/')
            .to_string();
        let vision_base = env::var("BINANCE_VISION_BASE")
            .unwrap_or_else(|_| "https://data.binance.vision".into())
            .trim_end_matches('/')
            .to_string();
        let data_dir = PathBuf::from(env::var("DATA_DIR").unwrap_or_else(|_| "./data".into()));

        let months_raw = env::var("HISTORICAL_MONTHS").unwrap_or_else(|_| "2026-11".into());
        let historical_months: Vec<String> = months_raw
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let warn_gb = env::var("DATA_BUDGET_WARN_GB")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(20);
        let hard_gb = env::var("DATA_BUDGET_HARD_GB")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(25);
        let gib = 1024_u64 * 1024 * 1024;

        let depth_snapshot_limit = env::var("DEPTH_SNAPSHOT_LIMIT")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(5000);
        let depth_stream_interval =
            env::var("DEPTH_STREAM_INTERVAL").unwrap_or_else(|_| "100ms".into());
        let periodic_snapshot_interval_secs = env::var("PERIODIC_SNAPSHOT_INTERVAL_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(900);
        let ws_rotate_hours = env::var("WS_ROTATE_HOURS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(23);

        Ok(Self {
            database_url,
            symbols,
            rest_base,
            ws_base,
            vision_base,
            data_dir,
            historical_months,
            data_budget_warn_bytes: warn_gb * gib,
            data_budget_hard_bytes: hard_gb * gib,
            depth_snapshot_limit,
            depth_stream_interval,
            periodic_snapshot_interval_secs,
            ws_rotate_hours,
            batch_flush_ms: 250,
            batch_max_events: 200,
        })
    }

    pub fn combined_ws_url(&self) -> String {
        let mut streams = Vec::with_capacity(self.symbols.len() * 2);
        for sym in &self.symbols {
            let lower = sym.to_ascii_lowercase();
            streams.push(format!("{lower}@depth@{}", self.depth_stream_interval));
            streams.push(format!("{lower}@aggTrade"));
        }
        format!("{}/stream?streams={}", self.ws_base, streams.join("/"))
    }

    pub fn depth_snapshot_url(&self, symbol: &str) -> String {
        format!(
            "{}/api/v3/depth?symbol={}&limit={}",
            self.rest_base,
            symbol.to_ascii_uppercase(),
            self.depth_snapshot_limit
        )
    }
}
