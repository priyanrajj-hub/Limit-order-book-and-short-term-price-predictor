use std::collections::VecDeque;

use crate::types::FIXED_POINT_SCALE;

#[derive(Debug, Clone, Copy)]
struct TradePoint {
    ts_us: i64,
    signed_qty_scaled: i64,
    buy_qty_scaled: i64,
    sell_qty_scaled: i64,
}

#[derive(Debug, Clone, Copy)]
struct OfiPoint {
    ts_us: i64,
    ofi_delta_scaled: i128,
}

#[derive(Debug, Clone, Copy)]
struct MidPoint {
    ts_us: i64,
    seq: u64,
    mid_scaled: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowFeatures {
    pub window_us: i64,
    pub trade_count: usize,
    pub buy_volume_scaled: i128,
    pub sell_volume_scaled: i128,
    pub trade_sign_volume_scaled: i128,
    pub ofi_scaled: i128,
    pub mid_range_bps: f64,
    pub realized_volatility_bps: f64,
}

/// Maintains sliding-window microstructure features in O(1) amortised time per event:
/// - FIFO `VecDeque` eviction for rolling trade-sign volume and OFI (`i128` exact accumulators)
/// - Monotonic deques for exact O(1) amortised rolling high/low mid-price range
/// - Rolling sum + sum-of-squares of 1e-8 scaled log/bps returns with bounded drift
#[derive(Debug, Clone)]
pub struct SlidingWindowTracker {
    window_us: i64,
    trades: VecDeque<TradePoint>,
    buy_volume_scaled: i128,
    sell_volume_scaled: i128,
    trade_sign_volume_scaled: i128,

    ofis: VecDeque<OfiPoint>,
    ofi_sum_scaled: i128,

    mids: VecDeque<MidPoint>,
    max_mids: VecDeque<MidPoint>,
    min_mids: VecDeque<MidPoint>,
    next_mid_seq: u64,
    last_mid_scaled: Option<i64>,

    ret_events: VecDeque<(i64, f64)>,
    ret_sum_bps: f64,
    ret_sq_sum_bps: f64,
}

impl SlidingWindowTracker {
    #[must_use]
    pub fn new(window_us: i64) -> Self {
        assert!(window_us > 0, "window_us must be positive");
        Self {
            window_us,
            trades: VecDeque::new(),
            buy_volume_scaled: 0,
            sell_volume_scaled: 0,
            trade_sign_volume_scaled: 0,
            ofis: VecDeque::new(),
            ofi_sum_scaled: 0,
            mids: VecDeque::new(),
            max_mids: VecDeque::new(),
            min_mids: VecDeque::new(),
            next_mid_seq: 0,
            last_mid_scaled: None,
            ret_events: VecDeque::new(),
            ret_sum_bps: 0.0,
            ret_sq_sum_bps: 0.0,
        }
    }

    fn evict_before(&mut self, cutoff_us: i64) {
        while let Some(front) = self.trades.front().copied() {
            if front.ts_us >= cutoff_us {
                break;
            }
            self.trades.pop_front();
            self.buy_volume_scaled -= i128::from(front.buy_qty_scaled);
            self.sell_volume_scaled -= i128::from(front.sell_qty_scaled);
            self.trade_sign_volume_scaled -= i128::from(front.signed_qty_scaled);
        }

        while let Some(front) = self.ofis.front().copied() {
            if front.ts_us >= cutoff_us {
                break;
            }
            self.ofis.pop_front();
            self.ofi_sum_scaled -= front.ofi_delta_scaled;
        }

        while let Some(front) = self.mids.front().copied() {
            if front.ts_us >= cutoff_us {
                break;
            }
            self.mids.pop_front();
            if self.max_mids.front().is_some_and(|m| m.seq == front.seq) {
                self.max_mids.pop_front();
            }
            if self.min_mids.front().is_some_and(|m| m.seq == front.seq) {
                self.min_mids.pop_front();
            }
        }

        while let Some(&(ts_us, r)) = self.ret_events.front() {
            if ts_us >= cutoff_us {
                break;
            }
            self.ret_events.pop_front();
            self.ret_sum_bps -= r;
            self.ret_sq_sum_bps -= r * r;
            if self.ret_events.is_empty() {
                self.ret_sum_bps = 0.0;
                self.ret_sq_sum_bps = 0.0;
            }
        }
    }

    pub fn record_trade(&mut self, ts_us: i64, qty_scaled: i64, is_buyer_maker: bool) {
        if qty_scaled <= 0 {
            return;
        }
        let (buy_q, sell_q, signed_q) = if is_buyer_maker {
            (0, qty_scaled, -qty_scaled)
        } else {
            (qty_scaled, 0, qty_scaled)
        };
        self.buy_volume_scaled += i128::from(buy_q);
        self.sell_volume_scaled += i128::from(sell_q);
        self.trade_sign_volume_scaled += i128::from(signed_q);
        self.trades.push_back(TradePoint {
            ts_us,
            signed_qty_scaled: signed_q,
            buy_qty_scaled: buy_q,
            sell_qty_scaled: sell_q,
        });
        self.evict_before(ts_us.saturating_sub(self.window_us));
    }

    pub fn record_book_tick(
        &mut self,
        ts_us: i64,
        best_bid_scaled: i64,
        best_ask_scaled: i64,
        ofi_delta_scaled: i128,
    ) {
        self.ofis.push_back(OfiPoint {
            ts_us,
            ofi_delta_scaled,
        });
        self.ofi_sum_scaled += ofi_delta_scaled;

        if best_bid_scaled > 0 && best_ask_scaled > best_bid_scaled {
            let mid_scaled = best_bid_scaled / 2
                + best_ask_scaled / 2
                + ((best_bid_scaled % 2 + best_ask_scaled % 2) / 2);

            if let Some(prev) = self.last_mid_scaled
                && prev > 0
            {
                let ret_bps = ((mid_scaled - prev) as f64 / prev as f64) * 10_000.0;
                self.ret_events.push_back((ts_us, ret_bps));
                self.ret_sum_bps += ret_bps;
                self.ret_sq_sum_bps += ret_bps * ret_bps;
            }
            self.last_mid_scaled = Some(mid_scaled);

            self.next_mid_seq += 1;
            let point = MidPoint {
                ts_us,
                seq: self.next_mid_seq,
                mid_scaled,
            };

            while let Some(back) = self.max_mids.back() {
                if back.mid_scaled <= mid_scaled {
                    self.max_mids.pop_back();
                } else {
                    break;
                }
            }
            self.max_mids.push_back(point);

            while let Some(back) = self.min_mids.back() {
                if back.mid_scaled >= mid_scaled {
                    self.min_mids.pop_back();
                } else {
                    break;
                }
            }
            self.min_mids.push_back(point);
            self.mids.push_back(point);
        }

        self.evict_before(ts_us.saturating_sub(self.window_us));
    }

    pub fn snapshot(&mut self, now_us: i64) -> WindowFeatures {
        self.evict_before(now_us.saturating_sub(self.window_us));

        let mid_range_bps = match (self.min_mids.front(), self.max_mids.front()) {
            (Some(lo), Some(hi)) if lo.mid_scaled > 0 => {
                let mid = 0.5 * (lo.mid_scaled as f64 + hi.mid_scaled as f64);
                ((hi.mid_scaled - lo.mid_scaled) as f64 / mid) * 10_000.0
            }
            _ => 0.0,
        };

        let n = self.ret_events.len();
        let realized_volatility_bps = if n >= 2 {
            let nf = n as f64;
            let mean = self.ret_sum_bps / nf;
            let var = (self.ret_sq_sum_bps / nf - mean * mean).max(0.0);
            var.sqrt()
        } else {
            0.0
        };

        WindowFeatures {
            window_us: self.window_us,
            trade_count: self.trades.len(),
            buy_volume_scaled: self.buy_volume_scaled,
            sell_volume_scaled: self.sell_volume_scaled,
            trade_sign_volume_scaled: self.trade_sign_volume_scaled,
            ofi_scaled: self.ofi_sum_scaled,
            mid_range_bps,
            realized_volatility_bps,
        }
    }

    #[must_use]
    pub fn trade_sign_volume_units(&self) -> f64 {
        self.trade_sign_volume_scaled as f64 / FIXED_POINT_SCALE as f64
    }
}
