use lob_engine::{
    BTreeBook, CFfiLadderBook, FIXED_POINT_SCALE, LazyHeapBook, MatchingEngine, OrderRequest,
    OrderStatus, OrderType, PriceLevelBook, Side, SlidingWindowTracker,
};
use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};

fn px(dollars: i64) -> i64 {
    dollars * FIXED_POINT_SCALE
}

fn qty(units: i64) -> i64 {
    units * FIXED_POINT_SCALE
}

fn run_order_types_and_fifo_scenario<B: PriceLevelBook>(book: B) {
    let mut engine = MatchingEngine::new(book);
    // Two resting asks at 101 (order 1 then order 2) + one at 102 (order 3)
    let o1 = engine
        .submit(OrderRequest {
            order_id: 1,
            side: Side::Ask,
            order_type: OrderType::Limit,
            price_scaled: Some(px(101)),
            qty_scaled: qty(3),
        })
        .unwrap();
    assert_eq!(o1.status, OrderStatus::Open);

    let o2 = engine
        .submit(OrderRequest {
            order_id: 2,
            side: Side::Ask,
            order_type: OrderType::Limit,
            price_scaled: Some(px(101)),
            qty_scaled: qty(2),
        })
        .unwrap();
    assert_eq!(o2.status, OrderStatus::Open);
    assert_eq!(engine.queue_order_ids(Side::Ask, px(101)), vec![1, 2]);

    let o3 = engine
        .submit(OrderRequest {
            order_id: 3,
            side: Side::Ask,
            order_type: OrderType::Limit,
            price_scaled: Some(px(102)),
            qty_scaled: qty(4),
        })
        .unwrap();
    assert_eq!(o3.status, OrderStatus::Open);

    // FOK buy at 101 for 6 rejects atomically without touching resting queue
    let fok_rej = engine
        .submit(OrderRequest {
            order_id: 4,
            side: Side::Bid,
            order_type: OrderType::Fok,
            price_scaled: Some(px(101)),
            qty_scaled: qty(6),
        })
        .unwrap();
    assert_eq!(fok_rej.status, OrderStatus::Rejected);
    assert!(fok_rej.fills.is_empty());
    assert_eq!(engine.queue_order_ids(Side::Ask, px(101)), vec![1, 2]);

    // Bid limit at 101 for 4 fills all of order 1 (3) then partial order 2 (1) -> FIFO
    let buy_fifo = engine
        .submit(OrderRequest {
            order_id: 5,
            side: Side::Bid,
            order_type: OrderType::Limit,
            price_scaled: Some(px(101)),
            qty_scaled: qty(4),
        })
        .unwrap();
    assert_eq!(buy_fifo.status, OrderStatus::Filled);
    assert_eq!(buy_fifo.fills.len(), 2);
    assert_eq!(buy_fifo.fills[0].maker_order_id, 1);
    assert_eq!(buy_fifo.fills[0].qty_scaled, qty(3));
    assert_eq!(buy_fifo.fills[1].maker_order_id, 2);
    assert_eq!(buy_fifo.fills[1].qty_scaled, qty(1));
    assert_eq!(engine.queue_order_ids(Side::Ask, px(101)), vec![2]);

    // IOC buy at 102 for 10 takes remaining 1 @ 101, 4 @ 102, cancels remainder 5
    let ioc = engine
        .submit(OrderRequest {
            order_id: 6,
            side: Side::Bid,
            order_type: OrderType::Ioc,
            price_scaled: Some(px(102)),
            qty_scaled: qty(10),
        })
        .unwrap();
    assert_eq!(ioc.status, OrderStatus::Cancelled);
    assert_eq!(ioc.filled_qty_scaled, qty(5));
    assert_eq!(ioc.remaining_qty_scaled, qty(5));

    // Empty ask side rejects market buy cleanly
    let mkt_rej = engine
        .submit(OrderRequest {
            order_id: 7,
            side: Side::Bid,
            order_type: OrderType::Market,
            price_scaled: None,
            qty_scaled: qty(1),
        })
        .unwrap();
    assert_eq!(mkt_rej.status, OrderStatus::Rejected);

    // Build bid queue [10, 11, 12] and verify O(1) cancel middle (11), head (10), tail (12)
    for id in [10u64, 11, 12] {
        engine
            .submit(OrderRequest {
                order_id: id,
                side: Side::Bid,
                order_type: OrderType::Limit,
                price_scaled: Some(px(99)),
                qty_scaled: qty(2),
            })
            .unwrap();
    }
    assert_eq!(engine.queue_order_ids(Side::Bid, px(99)), vec![10, 11, 12]);
    assert!(engine.cancel(11).unwrap().is_some());
    assert_eq!(engine.queue_order_ids(Side::Bid, px(99)), vec![10, 12]);
    assert!(engine.cancel(10).unwrap().is_some());
    assert_eq!(engine.queue_order_ids(Side::Bid, px(99)), vec![12]);
    assert!(engine.cancel(12).unwrap().is_some());
    assert!(engine.queue_order_ids(Side::Bid, px(99)).is_empty());
    assert!(engine.cancel(999).unwrap().is_none());

    // Partial limit cross + resting remainder, then market sweep
    let _ = engine
        .submit(OrderRequest {
            order_id: 20,
            side: Side::Ask,
            order_type: OrderType::Limit,
            price_scaled: Some(px(105)),
            qty_scaled: qty(2),
        })
        .unwrap();
    let partial_cross = engine
        .submit(OrderRequest {
            order_id: 21,
            side: Side::Bid,
            order_type: OrderType::Limit,
            price_scaled: Some(px(105)),
            qty_scaled: qty(5),
        })
        .unwrap();
    assert_eq!(partial_cross.status, OrderStatus::PartiallyFilled);
    assert_eq!(partial_cross.filled_qty_scaled, qty(2));
    assert_eq!(partial_cross.remaining_qty_scaled, qty(3));
    assert_eq!(engine.book().best_bid().unwrap().price_scaled, px(105));

    let mkt_partial = engine
        .submit(OrderRequest {
            order_id: 22,
            side: Side::Ask,
            order_type: OrderType::Market,
            price_scaled: None,
            qty_scaled: qty(10),
        })
        .unwrap();
    assert_eq!(mkt_partial.status, OrderStatus::Cancelled);
    assert_eq!(mkt_partial.filled_qty_scaled, qty(3));
    assert_eq!(mkt_partial.remaining_qty_scaled, qty(7));

    engine.verify_invariants().unwrap();
}

#[test]
fn limit_partial_ioc_fok_market_and_fifo_priority() {
    run_order_types_and_fifo_scenario(BTreeBook::new());
    run_order_types_and_fifo_scenario(LazyHeapBook::new());
    run_order_types_and_fifo_scenario(CFfiLadderBook::new());
}

#[test]
fn property_randomized_matching_conserves_qty_respects_fifo_and_cross_backend_parity() {
    let mut btree = MatchingEngine::new(BTreeBook::new());
    let mut heap = MatchingEngine::new(LazyHeapBook::new());
    let mut cffi = MatchingEngine::new(CFfiLadderBook::new());

    let mut rng = StdRng::seed_from_u64(0x5A17_2026_1215);
    let mut live_ids: Vec<u64> = Vec::new();
    let mut next_order_id = 1u64;

    for step in 0..6_000 {
        let roll: u8 = rng.random_range(0..100);
        if roll < 28 && !live_ids.is_empty() {
            let idx = rng.random_range(0..live_ids.len());
            let oid = live_ids.swap_remove(idx);
            let r1 = btree.cancel(oid).unwrap();
            let r2 = heap.cancel(oid).unwrap();
            let r3 = cffi.cancel(oid).unwrap();
            assert_eq!(r1, r2);
            assert_eq!(r1, r3);
        } else {
            let side = if rng.random_range(0..2) == 0 {
                Side::Bid
            } else {
                Side::Ask
            };
            let order_type = match rng.random_range(0..10) {
                0..=5 => OrderType::Limit,
                6..=7 => OrderType::Ioc,
                8 => OrderType::Fok,
                _ => OrderType::Market,
            };
            let price_tick: i64 = rng.random_range(95..=105);
            let price_scaled = (order_type != OrderType::Market).then_some(price_tick * 100);
            let qty_scaled = rng.random_range(1..=12) * 10_000;
            let req = OrderRequest {
                order_id: next_order_id,
                side,
                order_type,
                price_scaled,
                qty_scaled,
            };
            next_order_id += 1;

            let m1 = btree.submit(req).unwrap();
            let m2 = heap.submit(req).unwrap();
            let m3 = cffi.submit(req).unwrap();
            assert_eq!(m1, m2, "BTreeMap vs LazyHeap mismatch at step {step}");
            assert_eq!(m1, m3, "BTreeMap vs C17ArrayLadder mismatch at step {step}");

            if matches!(m1.status, OrderStatus::Open | OrderStatus::PartiallyFilled) {
                live_ids.push(req.order_id);
            }
            live_ids.retain(|id| btree.contains_order(*id));
        }

        if step % 25 == 0 {
            assert_eq!(btree.book().best_bid(), heap.book().best_bid());
            assert_eq!(btree.book().best_bid(), cffi.book().best_bid());
            assert_eq!(btree.book().best_ask(), heap.book().best_ask());
            assert_eq!(btree.book().best_ask(), cffi.book().best_ask());
        }

        btree.verify_invariants().unwrap();
        heap.verify_invariants().unwrap();
        cffi.verify_invariants().unwrap();
    }
}

#[test]
fn property_l2_depth_feed_parity_across_all_three_structures() {
    let mut btree = BTreeBook::new();
    let mut heap = LazyHeapBook::new();
    let mut cffi = CFfiLadderBook::new();

    let mut rng = StdRng::seed_from_u64(0xB1A4_CE17_2026);

    for step in 0..4_000 {
        if step % 500 == 0 {
            let mut bp = Vec::new();
            let mut bq = Vec::new();
            let mut ap = Vec::new();
            let mut aq = Vec::new();
            for lvl in 0..80i64 {
                bp.push((90_000 - lvl * 10) * 10_000);
                bq.push(rng.random_range(1..=200) * 1_000);
                ap.push((90_100 + lvl * 10) * 10_000);
                aq.push(rng.random_range(1..=200) * 1_000);
            }
            btree.apply_snapshot(&bp, &bq, &ap, &aq).unwrap();
            heap.apply_snapshot(&bp, &bq, &ap, &aq).unwrap();
            cffi.apply_snapshot(&bp, &bq, &ap, &aq).unwrap();
        } else {
            let side = if rng.random_range(0..2) == 0 {
                Side::Bid
            } else {
                Side::Ask
            };
            let bucket = rng.random_range(0..160i64);
            let price = if side == Side::Bid {
                (90_050 - bucket * 10) * 10_000
            } else {
                (90_060 + bucket * 10) * 10_000
            };
            let q = if rng.random_range(0..4) == 0 {
                0
            } else {
                rng.random_range(1..=500) * 1_000
            };
            btree.set_level(side, price, q).unwrap();
            heap.set_level(side, price, q).unwrap();
            cffi.set_level(side, price, q).unwrap();
        }

        if step % 20 == 0 {
            assert_eq!(btree.best_bid(), heap.best_bid());
            assert_eq!(btree.best_bid(), cffi.best_bid());
            assert_eq!(btree.best_ask(), heap.best_ask());
            assert_eq!(btree.best_ask(), cffi.best_ask());
            assert_eq!(
                btree.top_levels(Side::Bid, 10),
                heap.top_levels(Side::Bid, 10)
            );
            assert_eq!(
                btree.top_levels(Side::Bid, 10),
                cffi.top_levels(Side::Bid, 10)
            );
            assert_eq!(
                btree.top_levels(Side::Ask, 10),
                heap.top_levels(Side::Ask, 10)
            );
            assert_eq!(
                btree.top_levels(Side::Ask, 10),
                cffi.top_levels(Side::Ask, 10)
            );
        }
    }

    assert_eq!(
        btree.side_as_btreemap(Side::Bid),
        heap.side_as_btreemap(Side::Bid)
    );
    assert_eq!(
        btree.side_as_btreemap(Side::Bid),
        cffi.side_as_btreemap(Side::Bid)
    );
    assert_eq!(
        btree.side_as_btreemap(Side::Ask),
        heap.side_as_btreemap(Side::Ask)
    );
    assert_eq!(
        btree.side_as_btreemap(Side::Ask),
        cffi.side_as_btreemap(Side::Ask)
    );
}

#[test]
fn sliding_window_tracker_evicts_and_tracks_same_timestamp_extrema_in_o1() {
    let mut tracker = SlidingWindowTracker::new(5_000_000);

    // Same-timestamp ticks must preserve monotonic high/low cleanly via sequence IDs
    tracker.record_book_tick(1_000_000, px(100), px(102), 5 * FIXED_POINT_SCALE as i128);
    tracker.record_book_tick(1_000_000, px(104), px(106), 3 * FIXED_POINT_SCALE as i128);
    tracker.record_trade(2_000_000, qty(4), false); // taker buy (+4)
    tracker.record_trade(4_000_000, qty(1), true); // taker sell (-1)
    tracker.record_book_tick(6_000_000, px(99), px(101), -2 * FIXED_POINT_SCALE as i128);

    let snap = tracker.snapshot(6_000_000);
    assert_eq!(snap.trade_count, 2);
    assert_eq!(snap.buy_volume_scaled, i128::from(qty(4)));
    assert_eq!(snap.sell_volume_scaled, i128::from(qty(1)));
    assert_eq!(snap.trade_sign_volume_scaled, i128::from(qty(3)));
    assert_eq!(snap.ofi_scaled, 6 * FIXED_POINT_SCALE as i128);
    assert!(snap.mid_range_bps > 0.0);
    assert!(snap.realized_volatility_bps > 0.0);

    // Advance past 1_000_000 and 2_000_000 cutoff (at 7_500_000 cutoff = 2_500_000)
    let evicted = tracker.snapshot(7_500_000);
    assert_eq!(evicted.trade_count, 1);
    assert_eq!(evicted.buy_volume_scaled, 0);
    assert_eq!(evicted.sell_volume_scaled, i128::from(qty(1)));
    assert_eq!(evicted.trade_sign_volume_scaled, -i128::from(qty(1)));
    assert_eq!(evicted.ofi_scaled, -2 * FIXED_POINT_SCALE as i128);
    assert_eq!(evicted.mid_range_bps, 0.0);
}
