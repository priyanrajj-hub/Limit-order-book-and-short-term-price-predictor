use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use lob_engine::{BTreeBook, CFfiLadderBook, LazyHeapBook, PriceLevelBook, Side};
use serde::Serialize;
use sqlx::{FromRow, PgPool};

#[derive(Debug, Clone, FromRow)]
pub struct StoredSnapshotRow {
    pub symbol_id: i16,
    pub symbol: String,
    pub ts: DateTime<Utc>,
    pub last_update_id: i64,
    pub snapshot_kind: String,
    pub bid_prices_scaled: Vec<i64>,
    pub bid_qtys_scaled: Vec<i64>,
    pub ask_prices_scaled: Vec<i64>,
    pub ask_qtys_scaled: Vec<i64>,
}

#[derive(Debug, Clone, FromRow)]
pub struct StoredDepthRow {
    pub ts: DateTime<Utc>,
    pub first_update_id: i64,
    pub final_update_id: i64,
    pub bid_prices_scaled: Vec<i64>,
    pub bid_qtys_scaled: Vec<i64>,
    pub ask_prices_scaled: Vec<i64>,
    pub ask_qtys_scaled: Vec<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SnapshotDiffReport {
    pub symbol: String,
    pub base_snapshot_kind: String,
    pub base_update_id: i64,
    pub verify_ts: DateTime<Utc>,
    pub verify_update_id: i64,
    pub aligned_local_update_id: i64,
    pub events_replayed: usize,
    pub sequence_gaps_in_window: usize,
    pub bid_matched_levels: usize,
    pub bid_overlap_mismatches: usize,
    pub bid_outer_tail_only_in_rest: usize,
    pub ask_matched_levels: usize,
    pub ask_overlap_mismatches: usize,
    pub ask_outer_tail_only_in_rest: usize,
    pub total_overlap_mismatches: usize,
    pub cross_engine_mismatches: usize,
    pub engine_backends_verified: Vec<&'static str>,
    pub sample_mismatches: Vec<String>,
}

/// Level-by-level comparison between a replayed `BTreeMap` book and a REST snapshot,
/// aligned on `last_update_id`. Distinguishes levels inside `base`'s initial 5,000-level
/// price coverage (must match 100%) from deeper resting levels beyond `base`'s tail
/// that never received a diff event during the interval.
pub fn compare_book_to_snapshot(
    local_bids: &BTreeMap<i64, i64>,
    local_asks: &BTreeMap<i64, i64>,
    base_min_bid: Option<i64>,
    base_max_ask: Option<i64>,
    snap: &StoredSnapshotRow,
) -> (usize, usize, usize, usize, usize, usize, Vec<String>) {
    let mut sample_mismatches = Vec::new();

    let mut snap_bids = BTreeMap::new();
    for (&p, &q) in snap.bid_prices_scaled.iter().zip(&snap.bid_qtys_scaled) {
        if q > 0 {
            snap_bids.insert(p, q);
        }
    }
    let mut snap_asks = BTreeMap::new();
    for (&p, &q) in snap.ask_prices_scaled.iter().zip(&snap.ask_qtys_scaled) {
        if q > 0 {
            snap_asks.insert(p, q);
        }
    }

    let (bid_matched, bid_overlap_mm, bid_outer) =
        compare_side_bids(local_bids, &snap_bids, base_min_bid, &mut sample_mismatches);
    let (ask_matched, ask_overlap_mm, ask_outer) =
        compare_side_asks(local_asks, &snap_asks, base_max_ask, &mut sample_mismatches);

    (
        bid_matched,
        bid_overlap_mm,
        bid_outer,
        ask_matched,
        ask_overlap_mm,
        ask_outer,
        sample_mismatches,
    )
}

fn compare_side_bids(
    local: &BTreeMap<i64, i64>,
    snap: &BTreeMap<i64, i64>,
    base_min_bid: Option<i64>,
    samples: &mut Vec<String>,
) -> (usize, usize, usize) {
    let Some(snap_lo) = snap.keys().next().copied() else {
        return (0, 0, 0);
    };
    let Some(snap_hi) = snap.keys().next_back().copied() else {
        return (0, 0, 0);
    };
    let overlap_lo = base_min_bid.map_or(snap_lo, |b| b.max(snap_lo));

    let mut matched = 0usize;
    let mut overlap_mismatches = 0usize;
    let mut outer_tail = 0usize;

    for (&price, &snap_qty) in snap {
        match local.get(&price).copied() {
            Some(local_qty) if local_qty == snap_qty => matched += 1,
            other => {
                if price < overlap_lo {
                    outer_tail += 1;
                } else {
                    overlap_mismatches += 1;
                    if samples.len() < 10 {
                        samples.push(format!(
                            "bid price={price}: snap={snap_qty}, local={other:?}"
                        ));
                    }
                }
            }
        }
    }

    for (&price, &local_qty) in local.range(snap_lo..=snap_hi) {
        if local_qty > 0 && !snap.contains_key(&price) && price >= overlap_lo {
            overlap_mismatches += 1;
            if samples.len() < 10 {
                samples.push(format!(
                    "bid price={price}: extra local_qty={local_qty} inside overlap [{overlap_lo}, {snap_hi}]"
                ));
            }
        }
    }

    (matched, overlap_mismatches, outer_tail)
}

fn compare_side_asks(
    local: &BTreeMap<i64, i64>,
    snap: &BTreeMap<i64, i64>,
    base_max_ask: Option<i64>,
    samples: &mut Vec<String>,
) -> (usize, usize, usize) {
    let Some(snap_lo) = snap.keys().next().copied() else {
        return (0, 0, 0);
    };
    let Some(snap_hi) = snap.keys().next_back().copied() else {
        return (0, 0, 0);
    };
    let overlap_hi = base_max_ask.map_or(snap_hi, |b| b.min(snap_hi));

    let mut matched = 0usize;
    let mut overlap_mismatches = 0usize;
    let mut outer_tail = 0usize;

    for (&price, &snap_qty) in snap {
        match local.get(&price).copied() {
            Some(local_qty) if local_qty == snap_qty => matched += 1,
            other => {
                if price > overlap_hi {
                    outer_tail += 1;
                } else {
                    overlap_mismatches += 1;
                    if samples.len() < 10 {
                        samples.push(format!(
                            "ask price={price}: snap={snap_qty}, local={other:?}"
                        ));
                    }
                }
            }
        }
    }

    for (&price, &local_qty) in local.range(snap_lo..=snap_hi) {
        if local_qty > 0 && !snap.contains_key(&price) && price <= overlap_hi {
            overlap_mismatches += 1;
            if samples.len() < 10 {
                samples.push(format!(
                    "ask price={price}: extra local_qty={local_qty} inside overlap [{snap_lo}, {overlap_hi}]"
                ));
            }
        }
    }

    (matched, overlap_mismatches, outer_tail)
}

pub async fn verify_periodic_snapshots(pool: &PgPool) -> anyhow::Result<Vec<SnapshotDiffReport>> {
    let snapshots = sqlx::query_as::<_, StoredSnapshotRow>(
        r#"
        SELECT b.symbol_id, s.symbol, b.ts, b.last_update_id, b.snapshot_kind,
               b.bid_prices_scaled, b.bid_qtys_scaled,
               b.ask_prices_scaled, b.ask_qtys_scaled
        FROM book_snapshots b
        JOIN symbols s ON s.symbol_id = b.symbol_id
        ORDER BY b.symbol_id, b.last_update_id ASC
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut by_symbol: BTreeMap<i16, Vec<StoredSnapshotRow>> = BTreeMap::new();
    for s in snapshots {
        by_symbol.entry(s.symbol_id).or_default().push(s);
    }

    let mut reports = Vec::new();
    for (symbol_id, snaps) in by_symbol {
        for (idx, target) in snaps.iter().enumerate() {
            if target.snapshot_kind != "periodic_verify" {
                continue;
            }
            let Some(base) = snaps[..idx]
                .iter()
                .rev()
                .find(|s| s.snapshot_kind == "sync_init" || s.snapshot_kind == "resync")
            else {
                continue;
            };

            let updates = sqlx::query_as::<_, StoredDepthRow>(
                r#"
                SELECT ts, first_update_id, final_update_id,
                       bid_prices_scaled, bid_qtys_scaled,
                       ask_prices_scaled, ask_qtys_scaled
                FROM depth_updates
                WHERE symbol_id = $1
                  AND final_update_id > $2
                  AND first_update_id <= $3
                ORDER BY ts ASC, final_update_id ASC
                "#,
            )
            .bind(symbol_id)
            .bind(base.last_update_id)
            .bind(target.last_update_id)
            .fetch_all(pool)
            .await?;

            let mut btree_book = BTreeBook::new();
            let mut heap_book = LazyHeapBook::new();
            let mut cffi_book = CFfiLadderBook::new();

            btree_book.apply_snapshot(
                &base.bid_prices_scaled,
                &base.bid_qtys_scaled,
                &base.ask_prices_scaled,
                &base.ask_qtys_scaled,
            )?;
            heap_book.apply_snapshot(
                &base.bid_prices_scaled,
                &base.bid_qtys_scaled,
                &base.ask_prices_scaled,
                &base.ask_qtys_scaled,
            )?;
            cffi_book.apply_snapshot(
                &base.bid_prices_scaled,
                &base.bid_qtys_scaled,
                &base.ask_prices_scaled,
                &base.ask_qtys_scaled,
            )?;

            let base_min_bid = btree_book
                .side_as_btreemap(Side::Bid)
                .keys()
                .next()
                .copied();
            let base_max_ask = btree_book
                .side_as_btreemap(Side::Ask)
                .keys()
                .next_back()
                .copied();

            let mut local_id = base.last_update_id;
            let mut gaps = 0usize;
            let mut applied = 0usize;

            for ev in &updates {
                if ev.final_update_id <= local_id {
                    continue;
                }
                if ev.first_update_id > local_id + 1 {
                    gaps += 1;
                }
                btree_book.apply_batch(
                    &ev.bid_prices_scaled,
                    &ev.bid_qtys_scaled,
                    &ev.ask_prices_scaled,
                    &ev.ask_qtys_scaled,
                )?;
                heap_book.apply_batch(
                    &ev.bid_prices_scaled,
                    &ev.bid_qtys_scaled,
                    &ev.ask_prices_scaled,
                    &ev.ask_qtys_scaled,
                )?;
                cffi_book.apply_batch(
                    &ev.bid_prices_scaled,
                    &ev.bid_qtys_scaled,
                    &ev.ask_prices_scaled,
                    &ev.ask_qtys_scaled,
                )?;
                local_id = ev.final_update_id;
                applied += 1;
            }

            let bids = btree_book.side_as_btreemap(Side::Bid);
            let asks = btree_book.side_as_btreemap(Side::Ask);
            let mut cross_engine_mismatches = 0usize;
            if heap_book.side_as_btreemap(Side::Bid) != bids
                || heap_book.side_as_btreemap(Side::Ask) != asks
            {
                cross_engine_mismatches += 1;
            }
            if cffi_book.side_as_btreemap(Side::Bid) != bids
                || cffi_book.side_as_btreemap(Side::Ask) != asks
            {
                cross_engine_mismatches += 1;
            }

            let (
                bid_matched,
                bid_overlap_mm,
                bid_outer,
                ask_matched,
                ask_overlap_mm,
                ask_outer,
                sample_mismatches,
            ) = compare_book_to_snapshot(&bids, &asks, base_min_bid, base_max_ask, target);

            reports.push(SnapshotDiffReport {
                symbol: target.symbol.clone(),
                base_snapshot_kind: base.snapshot_kind.clone(),
                base_update_id: base.last_update_id,
                verify_ts: target.ts,
                verify_update_id: target.last_update_id,
                aligned_local_update_id: local_id,
                events_replayed: applied,
                sequence_gaps_in_window: gaps,
                bid_matched_levels: bid_matched,
                bid_overlap_mismatches: bid_overlap_mm,
                bid_outer_tail_only_in_rest: bid_outer,
                ask_matched_levels: ask_matched,
                ask_overlap_mismatches: ask_overlap_mm,
                ask_outer_tail_only_in_rest: ask_outer,
                total_overlap_mismatches: bid_overlap_mm + ask_overlap_mm,
                cross_engine_mismatches,
                engine_backends_verified: vec!["BTreeMap", "LazyHeap", "C17ArrayLadder"],
                sample_mismatches,
            });
        }
    }

    Ok(reports)
}
