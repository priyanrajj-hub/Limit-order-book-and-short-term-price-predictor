use chrono::Utc;
use lob_db::{
    AggTradeRow, DepthUpdateRow, GapInsert, connect_pool, insert_agg_trades_batch,
    insert_book_snapshot, insert_data_gap, insert_depth_updates_batch, latest_depth_update_id,
    load_active_symbols, mark_gap_recovered, query_health_summary, run_migrations,
};
use lob_ingest::binance::{DepthUpdateEvent, ParsedDepthSnapshot};
use lob_ingest::sync::{SymbolSyncEngine, SyncAction};

#[tokio::test]
async fn db_migrations_sync_gap_recovery_and_idempotency() -> anyhow::Result<()> {
    let Ok(database_url) = std::env::var("DATABASE_URL") else {
        eprintln!("skipping DB integration test: DATABASE_URL is not set");
        return Ok(());
    };

    let pool = connect_pool(&database_url, 4).await?;
    // Migrations must succeed cleanly and remain idempotent across re-runs.
    run_migrations(&pool).await?;
    run_migrations(&pool).await?;

    let symbols = load_active_symbols(&pool, &["BTCUSDT".into(), "ETHUSDT".into()]).await?;
    let btc = symbols.get("BTCUSDT").expect("BTCUSDT seeded");
    let _eth = symbols.get("ETHUSDT").expect("ETHUSDT seeded");

    // Verify sync engine gap -> DB gap insert -> resync -> mark_gap_recovered
    let mut eng = SymbolSyncEngine::new("BTCUSDT");
    let now = Utc::now();
    let ev1 = DepthUpdateEvent {
        symbol: "BTCUSDT".into(),
        ts: now,
        received_at: now,
        first_update_id: 900_000_000_001,
        final_update_id: 900_000_000_005,
        bid_prices: vec![4_700_000_000_000],
        bid_qtys: vec![100_000_000],
        ask_prices: vec![4_700_100_000_000],
        ask_qtys: vec![150_000_000],
    };
    assert_eq!(eng.on_depth_event(ev1), vec![SyncAction::NeedSnapshot]);
    eng.mark_snapshot_requested();
    let snap = ParsedDepthSnapshot {
        symbol: "BTCUSDT".into(),
        ts: now,
        last_update_id: 900_000_000_002,
        bid_prices: vec![4_700_000_000_000],
        bid_qtys: vec![100_000_000],
        ask_prices: vec![4_700_100_000_000],
        ask_qtys: vec![150_000_000],
    };
    let synced = eng.on_snapshot(snap);
    assert_eq!(synced.len(), 1);
    assert!(eng.is_synced());

    // Persist snapshot and depth update twice to verify ON CONFLICT DO NOTHING idempotency
    let snap_rows = insert_book_snapshot(
        &pool,
        btc.symbol_id,
        now,
        900_000_000_002,
        "sync_init",
        &[4_700_000_000_000],
        &[100_000_000],
        &[4_700_100_000_000],
        &[150_000_000],
    )
    .await?;
    assert!(snap_rows <= 1);

    let depth_row = DepthUpdateRow {
        symbol_id: btc.symbol_id,
        ts: now,
        received_at: now,
        first_update_id: 900_000_000_001,
        final_update_id: 900_000_000_005,
        bid_prices_scaled: vec![4_700_000_000_000],
        bid_qtys_scaled: vec![100_000_000],
        ask_prices_scaled: vec![4_700_100_000_000],
        ask_qtys_scaled: vec![150_000_000],
    };
    let _ = insert_depth_updates_batch(&pool, std::slice::from_ref(&depth_row)).await?;
    let dup_inserted = insert_depth_updates_batch(&pool, std::slice::from_ref(&depth_row)).await?;
    assert_eq!(dup_inserted, 0);
    assert!(
        latest_depth_update_id(&pool, btc.symbol_id)
            .await?
            .is_some()
    );

    // Trigger forced gap (U = 900_000_000_020 > 900_000_000_005 + 1)
    let gap_ev = DepthUpdateEvent {
        symbol: "BTCUSDT".into(),
        ts: now,
        received_at: now,
        first_update_id: 900_000_000_020,
        final_update_id: 900_000_000_025,
        bid_prices: vec![4_700_000_000_000],
        bid_qtys: vec![120_000_000],
        ask_prices: vec![4_700_100_000_000],
        ask_qtys: vec![140_000_000],
    };
    let gap_actions = eng.on_depth_event(gap_ev);
    let gap_id = match &gap_actions[0] {
        SyncAction::GapDetected {
            expected_next_id,
            received_first_id,
            reason,
            details,
        } => {
            insert_data_gap(
                &pool,
                &GapInsert {
                    symbol_id: btc.symbol_id,
                    expected_next_id: *expected_next_id,
                    received_first_id: *received_first_id,
                    reason: (*reason).to_string(),
                    details: Some(details.clone()),
                },
            )
            .await?
        }
        other => panic!("expected GapDetected, got {other:?}"),
    };

    // Recover & mark recovered
    mark_gap_recovered(&pool, gap_id).await?;
    let recovered_at: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT recovered_at FROM data_gaps WHERE gap_id = $1")
            .bind(gap_id)
            .fetch_one(&pool)
            .await?;
    assert!(recovered_at.is_some());

    // Idempotent agg_trades batch
    let tr = AggTradeRow {
        symbol_id: btc.symbol_id,
        agg_trade_id: 900_000_000_999,
        ts: now,
        price_scaled: 4_700_050_000_000,
        qty_scaled: 50_000_000,
        first_trade_id: 1,
        last_trade_id: 1,
        is_buyer_maker: false,
        is_best_match: true,
        source: "live_ws",
    };
    let _ = insert_agg_trades_batch(&pool, std::slice::from_ref(&tr)).await?;
    let dup_trades = insert_agg_trades_batch(&pool, std::slice::from_ref(&tr)).await?;
    assert_eq!(dup_trades, 0);

    // Clean up test synthetic rows so live recorded tables stay pure
    sqlx::query("DELETE FROM data_gaps WHERE gap_id = $1")
        .bind(gap_id)
        .execute(&pool)
        .await?;
    sqlx::query("DELETE FROM depth_updates WHERE symbol_id = $1 AND ts = $2 AND final_update_id = 900000000005")
        .bind(btc.symbol_id)
        .bind(now)
        .execute(&pool)
        .await?;
    sqlx::query("DELETE FROM book_snapshots WHERE symbol_id = $1 AND ts = $2 AND last_update_id = 900000000002")
        .bind(btc.symbol_id)
        .bind(now)
        .execute(&pool)
        .await?;
    sqlx::query(
        "DELETE FROM agg_trades WHERE symbol_id = $1 AND ts = $2 AND agg_trade_id = 900000000999",
    )
    .bind(btc.symbol_id)
    .bind(now)
    .execute(&pool)
    .await?;

    let summary = query_health_summary(&pool).await?;
    assert!(summary.symbols.len() >= 2);
    Ok(())
}
