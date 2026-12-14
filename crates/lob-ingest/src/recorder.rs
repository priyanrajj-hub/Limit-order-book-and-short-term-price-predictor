use std::collections::HashMap;
use std::time::{Duration, Instant};

use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use lob_db::{
    AggTradeRow, DepthUpdateRow, GapInsert, SymbolMeta, insert_agg_trades_batch,
    insert_book_snapshot, insert_data_gap, insert_depth_updates_batch, latest_depth_update_id,
    mark_gap_recovered,
};
use rand::RngExt;
use sqlx::PgPool;
use tokio::sync::mpsc;
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tracing::{error, info, warn};

use crate::binance::{
    AggTradeEvent, DepthUpdateEvent, ParsedDepthSnapshot, RestDepthSnapshot, StreamMessage,
    decode_combined_message,
};
use crate::config::IngestConfig;
use crate::sync::{SymbolSyncEngine, SyncAction};

struct SymbolContext {
    meta: SymbolMeta,
    sync: SymbolSyncEngine,
    pending_gap_id: Option<i64>,
    prior_recorded_update_id: Option<i64>,
    last_periodic_snapshot: Instant,
}

enum SnapshotReply {
    Success {
        symbol: String,
        kind: &'static str,
        snapshot: ParsedDepthSnapshot,
    },
    Error {
        symbol: String,
        error: String,
    },
}

pub async fn run_live_recorder(
    pool: PgPool,
    cfg: IngestConfig,
    symbols: HashMap<String, SymbolMeta>,
    max_duration: Option<Duration>,
) -> anyhow::Result<()> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("loblab-ingest/0.1")
        .build()?;

    let mut contexts = HashMap::with_capacity(symbols.len());
    for (sym, meta) in symbols {
        let prior_recorded_update_id = latest_depth_update_id(&pool, meta.symbol_id).await?;
        if let Some(prev_id) = prior_recorded_update_id {
            info!(symbol = %sym, prev_id, "found prior recorded depth_updates state; startup gap will be audited on first sync");
        }
        contexts.insert(
            sym.clone(),
            SymbolContext {
                meta,
                sync: SymbolSyncEngine::new(sym),
                pending_gap_id: None,
                prior_recorded_update_id,
                last_periodic_snapshot: Instant::now(),
            },
        );
    }

    let started_at = Instant::now();
    let mut backoff_secs = 1u64;
    let mut is_initial_session = true;

    loop {
        if let Some(limit) = max_duration
            && started_at.elapsed() >= limit
        {
            info!("recorder reached requested duration limit; exiting cleanly");
            return Ok(());
        }

        let ws_url = cfg.combined_ws_url();
        info!(url = %ws_url, "connecting to Binance Spot combined market stream");

        let connect_res = connect_async(&ws_url).await;
        let (ws_stream, _) = match connect_res {
            Ok(pair) => {
                backoff_secs = 1;
                pair
            }
            Err(err) => {
                warn!(error = %err, backoff_secs, "WebSocket connection failed; retrying");
                if !is_initial_session {
                    record_all_symbol_gaps(&pool, &mut contexts, "ws_error", Some(err.to_string()))
                        .await;
                }
                let jitter_ms: u64 = rand::rng().random_range(0..500);
                tokio::time::sleep(
                    Duration::from_secs(backoff_secs) + Duration::from_millis(jitter_ms),
                )
                .await;
                backoff_secs = (backoff_secs * 2).min(60);
                continue;
            }
        };

        if !is_initial_session {
            for ctx in contexts.values_mut() {
                ctx.sync.reset_on_disconnect();
            }
        }
        is_initial_session = false;

        let session_result = run_ws_session(
            &pool,
            &http,
            &cfg,
            &mut contexts,
            ws_stream,
            started_at,
            max_duration,
        )
        .await;

        match session_result {
            SessionOutcome::ShutdownSignal => {
                info!("shutdown signal received; exiting recorder cleanly");
                return Ok(());
            }
            SessionOutcome::DurationElapsed => {
                info!("max duration reached during session; exiting cleanly");
                return Ok(());
            }
            SessionOutcome::Rotate24h => {
                warn!("proactive WebSocket 24h rotation triggered; reconnecting");
                record_all_symbol_gaps(
                    &pool,
                    &mut contexts,
                    "24h_rotation",
                    Some("Proactive reconnect before Binance 24h connection limit".into()),
                )
                .await;
            }
            SessionOutcome::ServerShutdown(ts_ms) => {
                warn!(
                    shutdown_ts = ts_ms,
                    "received Binance serverShutdown event; reconnecting"
                );
                record_all_symbol_gaps(
                    &pool,
                    &mut contexts,
                    "server_shutdown",
                    Some(format!("Binance serverShutdown T={ts_ms}")),
                )
                .await;
            }
            SessionOutcome::Disconnected(reason) => {
                warn!(reason = %reason, backoff_secs, "WebSocket disconnected; scheduling resync");
                record_all_symbol_gaps(&pool, &mut contexts, "ws_disconnect", Some(reason)).await;
                let jitter_ms: u64 = rand::rng().random_range(0..500);
                tokio::time::sleep(
                    Duration::from_secs(backoff_secs) + Duration::from_millis(jitter_ms),
                )
                .await;
                backoff_secs = (backoff_secs * 2).min(60);
            }
        }
    }
}

enum SessionOutcome {
    ShutdownSignal,
    DurationElapsed,
    Rotate24h,
    ServerShutdown(i64),
    Disconnected(String),
}

async fn run_ws_session(
    pool: &PgPool,
    http: &reqwest::Client,
    cfg: &IngestConfig,
    contexts: &mut HashMap<String, SymbolContext>,
    ws_stream: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    recorder_started_at: Instant,
    max_duration: Option<Duration>,
) -> SessionOutcome {
    let (mut ws_sink, mut ws_source) = ws_stream.split();
    let (snap_tx, mut snap_rx) = mpsc::channel::<SnapshotReply>(32);

    let mut depth_batch: Vec<DepthUpdateRow> = Vec::with_capacity(cfg.batch_max_events);
    let mut trade_batch: Vec<AggTradeRow> = Vec::with_capacity(cfg.batch_max_events);

    let mut flush_tick = tokio::time::interval(Duration::from_millis(cfg.batch_flush_ms));
    let mut periodic_snap_tick = tokio::time::interval(Duration::from_secs(
        cfg.periodic_snapshot_interval_secs.max(30),
    ));
    periodic_snap_tick.tick().await; // consume initial immediate tick

    let rotate_after = Duration::from_secs(cfg.ws_rotate_hours.saturating_mul(3600).max(60));
    let session_start = Instant::now();
    let mut last_frame_at = Instant::now();
    let idle_timeout = Duration::from_secs(60);

    loop {
        if let Some(limit) = max_duration
            && recorder_started_at.elapsed() >= limit
        {
            flush_batches(pool, &mut depth_batch, &mut trade_batch).await;
            return SessionOutcome::DurationElapsed;
        }
        if session_start.elapsed() >= rotate_after {
            flush_batches(pool, &mut depth_batch, &mut trade_batch).await;
            let _ = ws_sink.close().await;
            return SessionOutcome::Rotate24h;
        }

        tokio::select! {
            _ = shutdown_signal() => {
                flush_batches(pool, &mut depth_batch, &mut trade_batch).await;
                let _ = ws_sink.close().await;
                return SessionOutcome::ShutdownSignal;
            }
            _ = flush_tick.tick() => {
                flush_batches(pool, &mut depth_batch, &mut trade_batch).await;
                if last_frame_at.elapsed() > idle_timeout {
                    return SessionOutcome::Disconnected("No WS frame received within 60s ping window".into());
                }
            }
            _ = periodic_snap_tick.tick() => {
                for (sym, ctx) in contexts.iter_mut() {
                    if ctx.sync.is_synced() && ctx.last_periodic_snapshot.elapsed() >= Duration::from_secs(cfg.periodic_snapshot_interval_secs) {
                        ctx.last_periodic_snapshot = Instant::now();
                        spawn_snapshot_fetch(http.clone(), cfg.depth_snapshot_url(sym), sym.clone(), "periodic_verify", snap_tx.clone());
                    }
                }
            }
            Some(reply) = snap_rx.recv() => {
                match reply {
                    SnapshotReply::Error { symbol, error } => {
                        warn!(symbol = %symbol, error = %error, "REST depth snapshot fetch failed");
                        if let Some(ctx) = contexts.get_mut(&symbol) {
                            ctx.sync.reset_on_disconnect();
                        }
                    }
                    SnapshotReply::Success { symbol, kind, snapshot } => {
                        if kind == "periodic_verify" {
                            if let Some(ctx) = contexts.get(&symbol) {
                                persist_snapshot_row(pool, ctx.meta.symbol_id, kind, &snapshot).await;
                            }
                            continue;
                        }
                        if let Some(ctx) = contexts.get_mut(&symbol) {
                            let actions = ctx.sync.on_snapshot(snapshot);
                            handle_sync_actions(
                                pool, http, cfg, &snap_tx, ctx, actions, &mut depth_batch,
                            ).await;
                        }
                    }
                }
            }
            frame = ws_source.next() => {
                match frame {
                    Some(Ok(Message::Ping(payload))) => {
                        last_frame_at = Instant::now();
                        if let Err(err) = ws_sink.send(Message::Pong(payload)).await {
                            flush_batches(pool, &mut depth_batch, &mut trade_batch).await;
                            return SessionOutcome::Disconnected(format!("failed sending pong: {err}"));
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {
                        last_frame_at = Instant::now();
                    }
                    Some(Ok(Message::Text(text))) => {
                        last_frame_at = Instant::now();
                        let received_at = Utc::now();
                        match decode_combined_message(&text, received_at) {
                            Ok(Some(StreamMessage::ServerShutdown(ev))) => {
                                flush_batches(pool, &mut depth_batch, &mut trade_batch).await;
                                return SessionOutcome::ServerShutdown(ev.shutdown_time);
                            }
                            Ok(Some(StreamMessage::DepthUpdate(ev))) => {
                                if let Some(ctx) = contexts.get_mut(&ev.symbol) {
                                    let actions = ctx.sync.on_depth_event(ev);
                                    handle_sync_actions(
                                        pool, http, cfg, &snap_tx, ctx, actions, &mut depth_batch,
                                    ).await;
                                }
                            }
                            Ok(Some(StreamMessage::AggTrade(tr))) => {
                                if let Some(ctx) = contexts.get(&tr.symbol) {
                                    trade_batch.push(to_agg_trade_row(ctx.meta.symbol_id, tr));
                                }
                            }
                            Ok(None) => {}
                            Err(err) => {
                                warn!(error = %err, "failed to decode WebSocket payload");
                            }
                        }

                        if depth_batch.len() >= cfg.batch_max_events || trade_batch.len() >= cfg.batch_max_events {
                            flush_batches(pool, &mut depth_batch, &mut trade_batch).await;
                        }
                    }
                    Some(Ok(Message::Close(cf))) => {
                        flush_batches(pool, &mut depth_batch, &mut trade_batch).await;
                        return SessionOutcome::Disconnected(format!("server closed WS: {cf:?}"));
                    }
                    Some(Ok(_)) => {
                        last_frame_at = Instant::now();
                    }
                    Some(Err(err)) => {
                        flush_batches(pool, &mut depth_batch, &mut trade_batch).await;
                        return SessionOutcome::Disconnected(format!("WS stream error: {err}"));
                    }
                    None => {
                        flush_batches(pool, &mut depth_batch, &mut trade_batch).await;
                        return SessionOutcome::Disconnected("WS stream ended unexpectedly".into());
                    }
                }
            }
        }
    }
}

async fn handle_sync_actions(
    pool: &PgPool,
    http: &reqwest::Client,
    cfg: &IngestConfig,
    snap_tx: &mpsc::Sender<SnapshotReply>,
    ctx: &mut SymbolContext,
    actions: Vec<SyncAction>,
    depth_batch: &mut Vec<DepthUpdateRow>,
) {
    for action in actions {
        match action {
            SyncAction::NeedSnapshot => {
                if !ctx.sync.snapshot_in_flight() {
                    ctx.sync.mark_snapshot_requested();
                    spawn_snapshot_fetch(
                        http.clone(),
                        cfg.depth_snapshot_url(&ctx.meta.symbol),
                        ctx.meta.symbol.clone(),
                        "sync_init",
                        snap_tx.clone(),
                    );
                }
            }
            SyncAction::RefetchSnapshot {
                snapshot_last_update_id,
                first_buffered_u,
            } => {
                warn!(
                    symbol = %ctx.meta.symbol,
                    snapshot_last_update_id,
                    first_buffered_u,
                    "snapshot older than first buffered event; refetching"
                );
                ctx.sync.mark_snapshot_requested();
                spawn_snapshot_fetch(
                    http.clone(),
                    cfg.depth_snapshot_url(&ctx.meta.symbol),
                    ctx.meta.symbol.clone(),
                    "resync",
                    snap_tx.clone(),
                );
            }
            SyncAction::IgnoreStale => {}
            SyncAction::ApplyUpdate(ev) => {
                depth_batch.push(to_depth_row(ctx.meta.symbol_id, ev));
            }
            SyncAction::ApplySyncedSnapshotAndUpdates { snapshot, updates } => {
                info!(
                    symbol = %ctx.meta.symbol,
                    last_update_id = snapshot.last_update_id,
                    buffered_applied = updates.len(),
                    "symbol order book synchronised"
                );
                let snap_kind = if ctx.pending_gap_id.is_some() {
                    "resync"
                } else {
                    "sync_init"
                };
                persist_snapshot_row(pool, ctx.meta.symbol_id, snap_kind, &snapshot).await;
                for ev in updates {
                    depth_batch.push(to_depth_row(ctx.meta.symbol_id, ev));
                }
                if let Some(prev_id) = ctx.prior_recorded_update_id.take()
                    && (snapshot.last_update_id as i64) > prev_id + 1
                {
                    let startup_gap = GapInsert {
                        symbol_id: ctx.meta.symbol_id,
                        expected_next_id: Some(prev_id + 1),
                        received_first_id: Some(snapshot.last_update_id as i64),
                        reason: "startup_gap".to_string(),
                        details: Some(format!(
                            "{} offline gap between prior recording u={} and new sync snapshot lastUpdateId={}",
                            ctx.meta.symbol, prev_id, snapshot.last_update_id
                        )),
                    };
                    match insert_data_gap(pool, &startup_gap).await {
                        Ok(id) => {
                            let _ = mark_gap_recovered(pool, id).await;
                        }
                        Err(err) => error!(error = %err, "failed recording startup_gap"),
                    }
                }
                if let Some(gap_id) = ctx.pending_gap_id.take()
                    && let Err(err) = mark_gap_recovered(pool, gap_id).await
                {
                    error!(error = %err, gap_id, "failed marking data_gap recovered");
                }
            }
            SyncAction::GapDetected {
                expected_next_id,
                received_first_id,
                reason,
                details,
            } => {
                warn!(symbol = %ctx.meta.symbol, reason, details = %details, "order book gap detected");
                match insert_data_gap(
                    pool,
                    &GapInsert {
                        symbol_id: ctx.meta.symbol_id,
                        expected_next_id,
                        received_first_id,
                        reason: reason.to_string(),
                        details: Some(details),
                    },
                )
                .await
                {
                    Ok(gap_id) => {
                        ctx.pending_gap_id = Some(gap_id);
                    }
                    Err(err) => {
                        error!(error = %err, "failed inserting data_gaps row");
                    }
                }
            }
        }
    }
}

fn spawn_snapshot_fetch(
    http: reqwest::Client,
    url: String,
    symbol: String,
    kind: &'static str,
    tx: mpsc::Sender<SnapshotReply>,
) {
    tokio::spawn(async move {
        let fetched_at = Utc::now();
        let res = async {
            let resp = http.get(&url).send().await?.error_for_status()?;
            let raw: RestDepthSnapshot = resp.json().await?;
            raw.into_parsed(symbol.clone(), fetched_at)
                .map_err(anyhow::Error::from)
        }
        .await;

        let msg = match res {
            Ok(snapshot) => SnapshotReply::Success {
                symbol,
                kind,
                snapshot,
            },
            Err(err) => SnapshotReply::Error {
                symbol,
                error: err.to_string(),
            },
        };
        let _ = tx.send(msg).await;
    });
}

async fn persist_snapshot_row(
    pool: &PgPool,
    symbol_id: i16,
    kind: &str,
    snap: &ParsedDepthSnapshot,
) {
    if let Err(err) = insert_book_snapshot(
        pool,
        symbol_id,
        snap.ts,
        snap.last_update_id as i64,
        kind,
        &snap.bid_prices,
        &snap.bid_qtys,
        &snap.ask_prices,
        &snap.ask_qtys,
    )
    .await
    {
        error!(error = %err, symbol_id, "failed persisting book_snapshots row");
    }
}

async fn flush_batches(
    pool: &PgPool,
    depth_batch: &mut Vec<DepthUpdateRow>,
    trade_batch: &mut Vec<AggTradeRow>,
) {
    if !depth_batch.is_empty() {
        if let Err(err) = insert_depth_updates_batch(pool, depth_batch).await {
            error!(error = %err, count = depth_batch.len(), "failed flushing depth_updates batch");
        }
        depth_batch.clear();
    }
    if !trade_batch.is_empty() {
        if let Err(err) = insert_agg_trades_batch(pool, trade_batch).await {
            error!(error = %err, count = trade_batch.len(), "failed flushing agg_trades batch");
        }
        trade_batch.clear();
    }
}

async fn record_all_symbol_gaps(
    pool: &PgPool,
    contexts: &mut HashMap<String, SymbolContext>,
    reason: &str,
    details: Option<String>,
) {
    for ctx in contexts.values_mut() {
        if ctx.pending_gap_id.is_some() {
            continue;
        }
        match insert_data_gap(
            pool,
            &GapInsert {
                symbol_id: ctx.meta.symbol_id,
                expected_next_id: None,
                received_first_id: None,
                reason: reason.to_string(),
                details: details.clone(),
            },
        )
        .await
        {
            Ok(id) => ctx.pending_gap_id = Some(id),
            Err(err) => error!(error = %err, "failed recording gap for symbol {}", ctx.meta.symbol),
        }
    }
}

fn to_depth_row(symbol_id: i16, ev: DepthUpdateEvent) -> DepthUpdateRow {
    DepthUpdateRow {
        symbol_id,
        ts: ev.ts,
        received_at: ev.received_at,
        first_update_id: ev.first_update_id as i64,
        final_update_id: ev.final_update_id as i64,
        bid_prices_scaled: ev.bid_prices,
        bid_qtys_scaled: ev.bid_qtys,
        ask_prices_scaled: ev.ask_prices,
        ask_qtys_scaled: ev.ask_qtys,
    }
}

fn to_agg_trade_row(symbol_id: i16, tr: AggTradeEvent) -> AggTradeRow {
    AggTradeRow {
        symbol_id,
        agg_trade_id: tr.agg_trade_id,
        ts: tr.ts,
        price_scaled: tr.price_scaled,
        qty_scaled: tr.qty_scaled,
        first_trade_id: tr.first_trade_id,
        last_trade_id: tr.last_trade_id,
        is_buyer_maker: tr.is_buyer_maker,
        is_best_match: tr.is_best_match,
        source: "live_ws",
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
