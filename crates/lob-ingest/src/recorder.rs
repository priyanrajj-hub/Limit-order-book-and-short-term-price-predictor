use std::collections::{HashMap, VecDeque};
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
    next_snapshot_allowed_at: Instant,
    consecutive_snap_failures: u32,
}

enum SnapshotReply {
    Success {
        symbol: String,
        kind: &'static str,
        snapshot: ParsedDepthSnapshot,
    },
    Error {
        symbol: String,
        kind: &'static str,
        error: String,
        status_code: Option<u16>,
        retry_after_secs: Option<u64>,
    },
}

enum DepthWriteItem {
    DepthBatch(Vec<DepthUpdateRow>),
    Snapshot {
        symbol_id: i16,
        ts: chrono::DateTime<Utc>,
        last_update_id: i64,
        kind: String,
        bid_prices: Vec<i64>,
        bid_qtys: Vec<i64>,
        ask_prices: Vec<i64>,
        ask_qtys: Vec<i64>,
    },
}

/// Computes snapshot retry cooldown and whether it applies globally across all symbols.
pub(crate) fn compute_snapshot_cooldown(
    status_code: Option<u16>,
    retry_after_secs: Option<u64>,
    consecutive_failures: u32,
) -> (Duration, bool) {
    match status_code {
        Some(418) => {
            let secs = retry_after_secs.unwrap_or(300).saturating_add(5).max(120);
            (Duration::from_secs(secs), true)
        }
        Some(429) => {
            let secs = retry_after_secs.unwrap_or(60).saturating_add(2).max(30);
            (Duration::from_secs(secs), true)
        }
        _ => {
            let exp = consecutive_failures.saturating_sub(1).min(5);
            let secs = (2u64 << exp).min(60);
            (Duration::from_secs(secs), false)
        }
    }
}

fn spawn_retry_writer<T, F, Fut>(
    mut rx: mpsc::Receiver<T>,
    gap_alert_tx: Option<mpsc::Sender<String>>,
    label: &'static str,
    mut write_fn: F,
) -> tokio::task::JoinHandle<()>
where
    T: Send + 'static,
    F: FnMut(&T) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<(), sqlx::Error>> + Send,
{
    tokio::spawn(async move {
        let mut retry_queue: VecDeque<T> = VecDeque::new();
        let mut backoff = Duration::from_secs(1);

        loop {
            let item = if let Some(front) = retry_queue.pop_front() {
                front
            } else {
                match rx.recv().await {
                    Some(v) => v,
                    None => break,
                }
            };

            match write_fn(&item).await {
                Ok(()) => {
                    backoff = Duration::from_secs(1);
                }
                Err(err) => {
                    error!(
                        writer = label,
                        error = %err,
                        queue_len = retry_queue.len(),
                        "async DB write failed; buffering for retry"
                    );
                    if retry_queue.len() >= 500 {
                        warn!(
                            writer = label,
                            "DB retry queue full (500 batches); dropping buffered writes"
                        );
                        retry_queue.clear();
                        while rx.try_recv().is_ok() {}
                        if let Some(alert_tx) = &gap_alert_tx {
                            let _ = alert_tx.try_send(err.to_string());
                        }
                    } else {
                        retry_queue.push_front(item);
                    }
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(10));
                }
            }
        }
    })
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
        let now = Instant::now();
        contexts.insert(
            sym.clone(),
            SymbolContext {
                meta,
                sync: SymbolSyncEngine::new(sym),
                pending_gap_id: None,
                prior_recorded_update_id,
                last_periodic_snapshot: now,
                next_snapshot_allowed_at: now,
                consecutive_snap_failures: 0,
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
    let (depth_tx, depth_rx) = mpsc::channel::<DepthWriteItem>(512);
    let (trade_tx, trade_rx) = mpsc::channel::<Vec<AggTradeRow>>(512);
    let (db_alert_tx, mut db_alert_rx) = mpsc::channel::<String>(8);

    let depth_pool = pool.clone();
    let depth_writer_handle =
        spawn_retry_writer(depth_rx, Some(db_alert_tx.clone()), "depth", move |item| {
            let p = depth_pool.clone();
            let owned = match item {
                DepthWriteItem::DepthBatch(rows) => DepthWriteItem::DepthBatch(rows.clone()),
                DepthWriteItem::Snapshot {
                    symbol_id,
                    ts,
                    last_update_id,
                    kind,
                    bid_prices,
                    bid_qtys,
                    ask_prices,
                    ask_qtys,
                } => DepthWriteItem::Snapshot {
                    symbol_id: *symbol_id,
                    ts: *ts,
                    last_update_id: *last_update_id,
                    kind: kind.clone(),
                    bid_prices: bid_prices.clone(),
                    bid_qtys: bid_qtys.clone(),
                    ask_prices: ask_prices.clone(),
                    ask_qtys: ask_qtys.clone(),
                },
            };
            async move {
                match owned {
                    DepthWriteItem::DepthBatch(rows) => {
                        insert_depth_updates_batch(&p, &rows).await.map(|_| ())
                    }
                    DepthWriteItem::Snapshot {
                        symbol_id,
                        ts,
                        last_update_id,
                        kind,
                        bid_prices,
                        bid_qtys,
                        ask_prices,
                        ask_qtys,
                    } => insert_book_snapshot(
                        &p,
                        symbol_id,
                        ts,
                        last_update_id,
                        &kind,
                        &bid_prices,
                        &bid_qtys,
                        &ask_prices,
                        &ask_qtys,
                    )
                    .await
                    .map(|_| ()),
                }
            }
        });

    let trade_pool = pool.clone();
    let trade_writer_handle = spawn_retry_writer(trade_rx, None, "agg_trades", move |rows| {
        let p = trade_pool.clone();
        let rows = rows.clone();
        async move { insert_agg_trades_batch(&p, &rows).await.map(|_| ()) }
    });

    let mut depth_batch: Vec<DepthUpdateRow> = Vec::with_capacity(cfg.batch_max_events);
    let mut trade_batch: Vec<AggTradeRow> = Vec::with_capacity(cfg.batch_max_events);
    let mut global_rest_cooldown_until = Instant::now();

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
            flush_batches(
                &depth_tx,
                &trade_tx,
                &db_alert_tx,
                &mut depth_batch,
                &mut trade_batch,
            );
            drop(depth_tx);
            drop(trade_tx);
            let _ = tokio::join!(depth_writer_handle, trade_writer_handle);
            return SessionOutcome::DurationElapsed;
        }
        if session_start.elapsed() >= rotate_after {
            flush_batches(
                &depth_tx,
                &trade_tx,
                &db_alert_tx,
                &mut depth_batch,
                &mut trade_batch,
            );
            drop(depth_tx);
            drop(trade_tx);
            let _ = tokio::join!(depth_writer_handle, trade_writer_handle);
            let _ = ws_sink.close().await;
            return SessionOutcome::Rotate24h;
        }

        tokio::select! {
            _ = shutdown_signal() => {
                flush_batches(&depth_tx, &trade_tx, &db_alert_tx, &mut depth_batch, &mut trade_batch);
                drop(depth_tx);
                drop(trade_tx);
                let _ = tokio::join!(depth_writer_handle, trade_writer_handle);
                let _ = ws_sink.close().await;
                return SessionOutcome::ShutdownSignal;
            }
            Some(db_err) = db_alert_rx.recv() => {
                while db_alert_rx.try_recv().is_ok() {}
                warn!(error = %db_err, "depth DB writer overflowed; cooling down 5s before resync");
                record_all_symbol_gaps(pool, contexts, "db_flush_error", Some(db_err)).await;
                let cooldown = Instant::now() + Duration::from_secs(5);
                for ctx in contexts.values_mut() {
                    ctx.sync.reset_on_disconnect();
                    ctx.next_snapshot_allowed_at = ctx.next_snapshot_allowed_at.max(cooldown);
                }
            }
            _ = flush_tick.tick() => {
                flush_batches(&depth_tx, &trade_tx, &db_alert_tx, &mut depth_batch, &mut trade_batch);
                if last_frame_at.elapsed() > idle_timeout {
                    drop(depth_tx);
                    drop(trade_tx);
                    let _ = tokio::join!(depth_writer_handle, trade_writer_handle);
                    return SessionOutcome::Disconnected("No WS frame received within 60s ping window".into());
                }
            }
            _ = periodic_snap_tick.tick() => {
                let now = Instant::now();
                if now < global_rest_cooldown_until {
                    continue;
                }
                let min_gap = Duration::from_secs(cfg.periodic_snapshot_interval_secs.saturating_sub(5));
                for (sym, ctx) in contexts.iter_mut() {
                    if ctx.sync.is_synced() && ctx.last_periodic_snapshot.elapsed() >= min_gap {
                        ctx.last_periodic_snapshot = now;
                        spawn_snapshot_fetch(http.clone(), cfg.depth_snapshot_url(sym), sym.clone(), "periodic_verify", snap_tx.clone());
                    }
                }
            }
            Some(reply) = snap_rx.recv() => {
                match reply {
                    SnapshotReply::Error { symbol, kind, error, status_code, retry_after_secs } => {
                        let now = Instant::now();
                        if let Some(ctx) = contexts.get_mut(&symbol) {
                            ctx.consecutive_snap_failures = ctx.consecutive_snap_failures.saturating_add(1);
                            let (cooldown, is_global) = compute_snapshot_cooldown(
                                status_code,
                                retry_after_secs,
                                ctx.consecutive_snap_failures,
                            );
                            let until = now + cooldown;
                            ctx.next_snapshot_allowed_at = ctx.next_snapshot_allowed_at.max(until);
                            if is_global {
                                global_rest_cooldown_until = global_rest_cooldown_until.max(until);
                            }
                            warn!(
                                symbol = %symbol,
                                kind,
                                status_code = ?status_code,
                                cooldown_secs = cooldown.as_secs(),
                                error = %error,
                                "REST depth snapshot fetch failed; applying cooldown"
                            );
                            if kind != "periodic_verify" {
                                ctx.sync.reset_on_disconnect();
                            }
                        }
                    }
                    SnapshotReply::Success { symbol, kind, snapshot } => {
                        if let Some(ctx) = contexts.get_mut(&symbol) {
                            ctx.consecutive_snap_failures = 0;
                            ctx.next_snapshot_allowed_at = Instant::now();
                            if kind == "periodic_verify" {
                                enqueue_snapshot(&depth_tx, ctx.meta.symbol_id, kind, &snapshot);
                                continue;
                            }
                            let actions = ctx.sync.on_snapshot(snapshot);
                            handle_sync_actions(
                                pool,
                                &depth_tx,
                                http,
                                cfg,
                                &snap_tx,
                                ctx,
                                actions,
                                &mut depth_batch,
                                global_rest_cooldown_until,
                            )
                            .await;
                        }
                    }
                }
            }
            frame = ws_source.next() => {
                match frame {
                    Some(Ok(Message::Ping(payload))) => {
                        last_frame_at = Instant::now();
                        if let Err(err) = ws_sink.send(Message::Pong(payload)).await {
                            flush_batches(&depth_tx, &trade_tx, &db_alert_tx, &mut depth_batch, &mut trade_batch);
                            drop(depth_tx);
                            drop(trade_tx);
                            let _ = tokio::join!(depth_writer_handle, trade_writer_handle);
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
                                flush_batches(&depth_tx, &trade_tx, &db_alert_tx, &mut depth_batch, &mut trade_batch);
                                drop(depth_tx);
                                drop(trade_tx);
                                let _ = tokio::join!(depth_writer_handle, trade_writer_handle);
                                return SessionOutcome::ServerShutdown(ev.shutdown_time);
                            }
                            Ok(Some(StreamMessage::DepthUpdate(ev))) => {
                                if let Some(ctx) = contexts.get_mut(&ev.symbol) {
                                    let now = Instant::now();
                                    let allowed_at = global_rest_cooldown_until.max(ctx.next_snapshot_allowed_at);
                                    if !ctx.sync.is_synced() && now < allowed_at {
                                        // Wait out REST rate-limit/retry cooldown without growing an unbounded buffer.
                                        continue;
                                    }
                                    let actions = ctx.sync.on_depth_event(ev);
                                    handle_sync_actions(
                                        pool,
                                        &depth_tx,
                                        http,
                                        cfg,
                                        &snap_tx,
                                        ctx,
                                        actions,
                                        &mut depth_batch,
                                        global_rest_cooldown_until,
                                    )
                                    .await;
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
                            flush_batches(&depth_tx, &trade_tx, &db_alert_tx, &mut depth_batch, &mut trade_batch);
                        }
                    }
                    Some(Ok(Message::Close(cf))) => {
                        flush_batches(&depth_tx, &trade_tx, &db_alert_tx, &mut depth_batch, &mut trade_batch);
                        drop(depth_tx);
                        drop(trade_tx);
                        let _ = tokio::join!(depth_writer_handle, trade_writer_handle);
                        return SessionOutcome::Disconnected(format!("server closed WS: {cf:?}"));
                    }
                    Some(Ok(_)) => {
                        last_frame_at = Instant::now();
                    }
                    Some(Err(err)) => {
                        flush_batches(&depth_tx, &trade_tx, &db_alert_tx, &mut depth_batch, &mut trade_batch);
                        drop(depth_tx);
                        drop(trade_tx);
                        let _ = tokio::join!(depth_writer_handle, trade_writer_handle);
                        return SessionOutcome::Disconnected(format!("WS stream error: {err}"));
                    }
                    None => {
                        flush_batches(&depth_tx, &trade_tx, &db_alert_tx, &mut depth_batch, &mut trade_batch);
                        drop(depth_tx);
                        drop(trade_tx);
                        let _ = tokio::join!(depth_writer_handle, trade_writer_handle);
                        return SessionOutcome::Disconnected("WS stream ended unexpectedly".into());
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_sync_actions(
    pool: &PgPool,
    depth_tx: &mpsc::Sender<DepthWriteItem>,
    http: &reqwest::Client,
    cfg: &IngestConfig,
    snap_tx: &mpsc::Sender<SnapshotReply>,
    ctx: &mut SymbolContext,
    actions: Vec<SyncAction>,
    depth_batch: &mut Vec<DepthUpdateRow>,
    global_rest_cooldown_until: Instant,
) {
    for action in actions {
        match action {
            SyncAction::NeedSnapshot => {
                let allowed_at = global_rest_cooldown_until.max(ctx.next_snapshot_allowed_at);
                if !ctx.sync.snapshot_in_flight() && Instant::now() >= allowed_at {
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
                let allowed_at = global_rest_cooldown_until.max(ctx.next_snapshot_allowed_at);
                if Instant::now() < allowed_at {
                    ctx.sync.reset_on_disconnect();
                    continue;
                }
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
                enqueue_snapshot(depth_tx, ctx.meta.symbol_id, snap_kind, &snapshot);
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

fn parse_retry_after_secs(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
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
        let resp = match http.get(&url).send().await {
            Ok(r) => r,
            Err(err) => {
                let _ = tx
                    .send(SnapshotReply::Error {
                        symbol,
                        kind,
                        error: err.to_string(),
                        status_code: err.status().map(|s| s.as_u16()),
                        retry_after_secs: None,
                    })
                    .await;
                return;
            }
        };

        let status = resp.status();
        if !status.is_success() {
            let retry_after_secs = parse_retry_after_secs(resp.headers());
            let _ = tx
                .send(SnapshotReply::Error {
                    symbol,
                    kind,
                    error: format!("HTTP {status} for {url}"),
                    status_code: Some(status.as_u16()),
                    retry_after_secs,
                })
                .await;
            return;
        }

        let parsed = async {
            let raw: RestDepthSnapshot = resp.json().await?;
            raw.into_parsed(symbol.clone(), fetched_at)
                .map_err(anyhow::Error::from)
        }
        .await;

        let msg = match parsed {
            Ok(snapshot) => SnapshotReply::Success {
                symbol,
                kind,
                snapshot,
            },
            Err(err) => SnapshotReply::Error {
                symbol,
                kind,
                error: err.to_string(),
                status_code: None,
                retry_after_secs: None,
            },
        };
        let _ = tx.send(msg).await;
    });
}

fn enqueue_snapshot(
    depth_tx: &mpsc::Sender<DepthWriteItem>,
    symbol_id: i16,
    kind: &str,
    snap: &ParsedDepthSnapshot,
) {
    let item = DepthWriteItem::Snapshot {
        symbol_id,
        ts: snap.ts,
        last_update_id: snap.last_update_id as i64,
        kind: kind.to_string(),
        bid_prices: snap.bid_prices.clone(),
        bid_qtys: snap.bid_qtys.clone(),
        ask_prices: snap.ask_prices.clone(),
        ask_qtys: snap.ask_qtys.clone(),
    };
    if let Err(err) = depth_tx.try_send(item) {
        error!(error = %err, symbol_id, "failed enqueueing book_snapshots write");
    }
}

fn flush_batches(
    depth_tx: &mpsc::Sender<DepthWriteItem>,
    trade_tx: &mpsc::Sender<Vec<AggTradeRow>>,
    db_alert_tx: &mpsc::Sender<String>,
    depth_batch: &mut Vec<DepthUpdateRow>,
    trade_batch: &mut Vec<AggTradeRow>,
) {
    if !depth_batch.is_empty() {
        let rows = std::mem::take(depth_batch);
        if let Err(err) = depth_tx.try_send(DepthWriteItem::DepthBatch(rows)) {
            error!(error = %err, "failed enqueueing depth_updates batch");
            let _ = db_alert_tx.try_send(format!("depth channel overflow: {err}"));
        }
    }
    if !trade_batch.is_empty() {
        let rows = std::mem::take(trade_batch);
        if let Err(err) = trade_tx.try_send(rows) {
            error!(error = %err, "failed enqueueing agg_trades batch");
        }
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

#[cfg(test)]
mod tests {
    use super::compute_snapshot_cooldown;
    use std::time::Duration;

    #[test]
    fn snapshot_cooldown_honors_rate_limits_and_exponential_backoff() {
        assert_eq!(
            compute_snapshot_cooldown(Some(429), Some(45), 1),
            (Duration::from_secs(47), true)
        );
        assert_eq!(
            compute_snapshot_cooldown(Some(429), None, 1),
            (Duration::from_secs(62), true)
        );
        assert_eq!(
            compute_snapshot_cooldown(Some(418), Some(600), 1),
            (Duration::from_secs(605), true)
        );
        assert_eq!(
            compute_snapshot_cooldown(Some(418), None, 1),
            (Duration::from_secs(305), true)
        );
        assert_eq!(
            compute_snapshot_cooldown(None, None, 1),
            (Duration::from_secs(2), false)
        );
        assert_eq!(
            compute_snapshot_cooldown(None, None, 4),
            (Duration::from_secs(16), false)
        );
        assert_eq!(
            compute_snapshot_cooldown(None, None, 99),
            (Duration::from_secs(60), false)
        );
    }
}
