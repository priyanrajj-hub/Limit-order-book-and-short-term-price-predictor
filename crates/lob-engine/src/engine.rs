use std::collections::{BTreeMap, HashMap};

use crate::book::PriceLevelBook;
use crate::types::{
    EngineError, FillEvent, MatchOutcome, OrderRequest, OrderStatus, OrderType, Side,
};

#[derive(Debug, Clone)]
struct OrderNode {
    order_id: u64,
    side: Side,
    price_scaled: i64,
    remaining_qty_scaled: i64,
    seq: u64,
    prev: Option<usize>,
    next: Option<usize>,
    alive: bool,
}

#[derive(Debug, Clone, Default)]
struct LevelQueue {
    head: Option<usize>,
    tail: Option<usize>,
    total_qty_scaled: i64,
    order_count: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EngineAccounting {
    pub accepted_qty_scaled: i128,
    pub maker_filled_qty_scaled: i128,
    pub taker_filled_qty_scaled: i128,
    pub cancelled_or_expired_qty_scaled: i128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CancelledOrder {
    pub order_id: u64,
    pub side: Side,
    pub price_scaled: i64,
    pub cancelled_qty_scaled: i64,
}

/// Price-time FIFO matching engine with an arena doubly-linked queue per price level
/// and an `order_id -> slot` hash index for strict O(1) expected cancellation.
pub struct MatchingEngine<B: PriceLevelBook> {
    book: B,
    arena: Vec<OrderNode>,
    free_slots: Vec<usize>,
    id_index: HashMap<u64, usize>,
    bid_queues: HashMap<i64, LevelQueue>,
    ask_queues: HashMap<i64, LevelQueue>,
    next_seq: u64,
    accounting: EngineAccounting,
}

impl<B: PriceLevelBook> MatchingEngine<B> {
    #[must_use]
    pub fn new(book: B) -> Self {
        Self {
            book,
            arena: Vec::new(),
            free_slots: Vec::new(),
            id_index: HashMap::new(),
            bid_queues: HashMap::new(),
            ask_queues: HashMap::new(),
            next_seq: 0,
            accounting: EngineAccounting::default(),
        }
    }

    #[must_use]
    pub fn book(&self) -> &B {
        &self.book
    }

    #[must_use]
    pub fn accounting(&self) -> EngineAccounting {
        self.accounting
    }

    #[must_use]
    pub fn active_order_count(&self) -> usize {
        self.id_index.len()
    }

    #[must_use]
    pub fn contains_order(&self, order_id: u64) -> bool {
        self.id_index.contains_key(&order_id)
    }

    #[must_use]
    pub fn resting_total_qty(&self, side: Side) -> i128 {
        let queues = match side {
            Side::Bid => &self.bid_queues,
            Side::Ask => &self.ask_queues,
        };
        queues
            .values()
            .map(|q| i128::from(q.total_qty_scaled))
            .sum()
    }

    /// Returns active resting order IDs at `(side, price_scaled)` in strict FIFO order.
    #[must_use]
    pub fn queue_order_ids(&self, side: Side, price_scaled: i64) -> Vec<u64> {
        let queues = match side {
            Side::Bid => &self.bid_queues,
            Side::Ask => &self.ask_queues,
        };
        let Some(q) = queues.get(&price_scaled) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(q.order_count);
        let mut cur = q.head;
        while let Some(slot) = cur {
            let node = &self.arena[slot];
            out.push(node.order_id);
            cur = node.next;
        }
        out
    }

    fn alloc_slot(&mut self, node: OrderNode) -> usize {
        if let Some(slot) = self.free_slots.pop() {
            self.arena[slot] = node;
            slot
        } else {
            let slot = self.arena.len();
            self.arena.push(node);
            slot
        }
    }

    fn free_slot(&mut self, slot: usize) {
        self.arena[slot].alive = false;
        self.arena[slot].prev = None;
        self.arena[slot].next = None;
        self.free_slots.push(slot);
    }

    fn enqueue_resting(
        &mut self,
        order_id: u64,
        side: Side,
        price_scaled: i64,
        qty_scaled: i64,
    ) -> Result<(), EngineError> {
        self.next_seq += 1;
        let seq = self.next_seq;
        let slot = self.alloc_slot(OrderNode {
            order_id,
            side,
            price_scaled,
            remaining_qty_scaled: qty_scaled,
            seq,
            prev: None,
            next: None,
            alive: true,
        });

        let queues = match side {
            Side::Bid => &mut self.bid_queues,
            Side::Ask => &mut self.ask_queues,
        };
        let queue = queues.entry(price_scaled).or_default();
        let old_tail = queue.tail;
        self.arena[slot].prev = old_tail;
        if let Some(tail_idx) = old_tail {
            self.arena[tail_idx].next = Some(slot);
        } else {
            queue.head = Some(slot);
        }
        queue.tail = Some(slot);
        queue.total_qty_scaled = queue
            .total_qty_scaled
            .checked_add(qty_scaled)
            .ok_or(EngineError::Overflow)?;
        queue.order_count += 1;
        let level_qty = queue.total_qty_scaled;

        self.id_index.insert(order_id, slot);
        self.book.set_level(side, price_scaled, level_qty)?;
        Ok(())
    }

    fn unlink_slot(&mut self, slot: usize) -> (Side, i64, i64) {
        let side = self.arena[slot].side;
        let price_scaled = self.arena[slot].price_scaled;
        let prev = self.arena[slot].prev;
        let next = self.arena[slot].next;

        if let Some(p) = prev {
            self.arena[p].next = next;
        }
        if let Some(n) = next {
            self.arena[n].prev = prev;
        }

        let queues = match side {
            Side::Bid => &mut self.bid_queues,
            Side::Ask => &mut self.ask_queues,
        };
        let mut next_level_qty = 0i64;
        if let Some(q) = queues.get_mut(&price_scaled) {
            if q.head == Some(slot) {
                q.head = next;
            }
            if q.tail == Some(slot) {
                q.tail = prev;
            }
            q.order_count -= 1;
            next_level_qty = q.total_qty_scaled;
            if q.order_count == 0 {
                queues.remove(&price_scaled);
                next_level_qty = 0;
            }
        }
        (side, price_scaled, next_level_qty)
    }

    /// Cancels an active resting order in strict O(1) expected time via `id_index` + doubly-linked unlink.
    pub fn cancel(&mut self, order_id: u64) -> Result<Option<CancelledOrder>, EngineError> {
        let Some(slot) = self.id_index.remove(&order_id) else {
            return Ok(None);
        };
        let cancelled_qty_scaled = self.arena[slot].remaining_qty_scaled;
        let side = self.arena[slot].side;
        let price_scaled = self.arena[slot].price_scaled;

        let queues = match side {
            Side::Bid => &mut self.bid_queues,
            Side::Ask => &mut self.ask_queues,
        };
        if let Some(q) = queues.get_mut(&price_scaled) {
            q.total_qty_scaled -= cancelled_qty_scaled;
        }

        let (_, _, next_level_qty) = self.unlink_slot(slot);
        self.free_slot(slot);
        self.book.set_level(side, price_scaled, next_level_qty)?;
        self.accounting.cancelled_or_expired_qty_scaled += i128::from(cancelled_qty_scaled);

        Ok(Some(CancelledOrder {
            order_id,
            side,
            price_scaled,
            cancelled_qty_scaled,
        }))
    }

    pub fn submit(&mut self, req: OrderRequest) -> Result<MatchOutcome, EngineError> {
        if req.qty_scaled <= 0 {
            return Ok(MatchOutcome {
                order_id: req.order_id,
                status: OrderStatus::Rejected,
                filled_qty_scaled: 0,
                remaining_qty_scaled: req.qty_scaled,
                fills: Vec::new(),
                reject_reason: Some("quantity must be positive"),
            });
        }
        if req.order_type != OrderType::Market && req.price_scaled.is_none_or(|p| p <= 0) {
            return Ok(MatchOutcome {
                order_id: req.order_id,
                status: OrderStatus::Rejected,
                filled_qty_scaled: 0,
                remaining_qty_scaled: req.qty_scaled,
                fills: Vec::new(),
                reject_reason: Some("limit price must be positive"),
            });
        }
        if self.id_index.contains_key(&req.order_id) {
            return Ok(MatchOutcome {
                order_id: req.order_id,
                status: OrderStatus::Rejected,
                filled_qty_scaled: 0,
                remaining_qty_scaled: req.qty_scaled,
                fills: Vec::new(),
                reject_reason: Some("duplicate order_id"),
            });
        }

        let contra_side = req.side.contra();

        if req.order_type == OrderType::Fok {
            let avail =
                self.book
                    .available_contra_qty(contra_side, req.price_scaled, req.qty_scaled);
            if avail < req.qty_scaled {
                return Ok(MatchOutcome {
                    order_id: req.order_id,
                    status: OrderStatus::Rejected,
                    filled_qty_scaled: 0,
                    remaining_qty_scaled: req.qty_scaled,
                    fills: Vec::new(),
                    reject_reason: Some("insufficient liquidity for FOK order"),
                });
            }
        }

        if req.order_type == OrderType::Market {
            let has_contra = match contra_side {
                Side::Bid => self.book.best_bid().is_some(),
                Side::Ask => self.book.best_ask().is_some(),
            };
            if !has_contra {
                return Ok(MatchOutcome {
                    order_id: req.order_id,
                    status: OrderStatus::Rejected,
                    filled_qty_scaled: 0,
                    remaining_qty_scaled: req.qty_scaled,
                    fills: Vec::new(),
                    reject_reason: Some("empty contra book for market order"),
                });
            }
        }

        self.accounting.accepted_qty_scaled += i128::from(req.qty_scaled);
        let mut remaining = req.qty_scaled;
        let mut fills = Vec::new();

        while remaining > 0 {
            let best_contra = match contra_side {
                Side::Bid => self.book.best_bid(),
                Side::Ask => self.book.best_ask(),
            };
            let Some(best) = best_contra else {
                break;
            };
            if req.order_type != OrderType::Market
                && let Some(limit_px) = req.price_scaled
            {
                let crosses = match req.side {
                    Side::Bid => best.price_scaled <= limit_px,
                    Side::Ask => best.price_scaled >= limit_px,
                };
                if !crosses {
                    break;
                }
            }

            let level_price = best.price_scaled;
            while remaining > 0 {
                let head_slot = {
                    let queues = match contra_side {
                        Side::Bid => &self.bid_queues,
                        Side::Ask => &self.ask_queues,
                    };
                    queues.get(&level_price).and_then(|q| q.head)
                };
                let Some(slot) = head_slot else {
                    break;
                };

                let maker_id = self.arena[slot].order_id;
                let maker_rem = self.arena[slot].remaining_qty_scaled;
                let take = remaining.min(maker_rem);

                fills.push(FillEvent {
                    maker_order_id: maker_id,
                    taker_order_id: req.order_id,
                    taker_side: req.side,
                    price_scaled: level_price,
                    qty_scaled: take,
                });

                self.accounting.maker_filled_qty_scaled += i128::from(take);
                self.accounting.taker_filled_qty_scaled += i128::from(take);
                remaining -= take;

                let new_maker_rem = maker_rem - take;
                self.arena[slot].remaining_qty_scaled = new_maker_rem;
                let next_level_qty = {
                    let queues = match contra_side {
                        Side::Bid => &mut self.bid_queues,
                        Side::Ask => &mut self.ask_queues,
                    };
                    let q = queues
                        .get_mut(&level_price)
                        .expect("head slot implies active level queue");
                    q.total_qty_scaled -= take;
                    q.total_qty_scaled
                };

                if new_maker_rem == 0 {
                    self.id_index.remove(&maker_id);
                    let (_, _, updated_qty) = self.unlink_slot(slot);
                    self.free_slot(slot);
                    self.book.set_level(contra_side, level_price, updated_qty)?;
                } else {
                    self.book
                        .set_level(contra_side, level_price, next_level_qty)?;
                }
            }
        }

        let filled_qty_scaled = req.qty_scaled - remaining;
        let status = if remaining == 0 {
            OrderStatus::Filled
        } else if req.order_type == OrderType::Ioc || req.order_type == OrderType::Market {
            self.accounting.cancelled_or_expired_qty_scaled += i128::from(remaining);
            OrderStatus::Cancelled
        } else {
            let limit_px = req.price_scaled.expect("validated limit price");
            self.enqueue_resting(req.order_id, req.side, limit_px, remaining)?;
            if filled_qty_scaled > 0 {
                OrderStatus::PartiallyFilled
            } else {
                OrderStatus::Open
            }
        };

        Ok(MatchOutcome {
            order_id: req.order_id,
            status,
            filled_qty_scaled,
            remaining_qty_scaled: remaining,
            fills,
            reject_reason: None,
        })
    }

    /// Verifies structural, FIFO, non-crossing, and quantity-conservation invariants across the engine.
    pub fn verify_invariants(&self) -> Result<(), String> {
        if self.book.is_crossed() {
            return Err(format!(
                "book crossed: best_bid={:?}, best_ask={:?}",
                self.book.best_bid(),
                self.book.best_ask()
            ));
        }

        let mut total_alive = 0usize;
        for (side, queues) in [(Side::Bid, &self.bid_queues), (Side::Ask, &self.ask_queues)] {
            let mut expected_book: BTreeMap<i64, i64> = BTreeMap::new();
            for (&price, q) in queues {
                if q.order_count == 0 || q.total_qty_scaled <= 0 {
                    return Err(format!(
                        "empty or non-positive queue stored at {side:?} {price}"
                    ));
                }
                let mut cur = q.head;
                let mut prev = None;
                let mut prev_seq = 0u64;
                let mut sum_q = 0i64;
                let mut count = 0usize;
                while let Some(slot) = cur {
                    let node = &self.arena[slot];
                    if !node.alive || node.side != side || node.price_scaled != price {
                        return Err(format!("corrupt node in queue at {side:?} {price}"));
                    }
                    if node.prev != prev {
                        return Err(format!("broken prev pointer at slot {slot}"));
                    }
                    if node.seq <= prev_seq {
                        return Err(format!("FIFO sequence violation at {side:?} {price}"));
                    }
                    if node.remaining_qty_scaled <= 0 {
                        return Err(format!("non-positive resting qty at slot {slot}"));
                    }
                    if self.id_index.get(&node.order_id) != Some(&slot) {
                        return Err(format!("id_index mismatch for order {}", node.order_id));
                    }
                    prev_seq = node.seq;
                    prev = Some(slot);
                    sum_q += node.remaining_qty_scaled;
                    count += 1;
                    total_alive += 1;
                    cur = node.next;
                }
                if prev != q.tail || count != q.order_count || sum_q != q.total_qty_scaled {
                    return Err(format!("queue metadata mismatch at {side:?} {price}"));
                }
                expected_book.insert(price, sum_q);
            }
            let actual_book = self.book.side_as_btreemap(side);
            if actual_book != expected_book {
                return Err(format!(
                    "book backend {:?} out of sync on {side:?}: actual={} levels vs expected={} levels",
                    self.book.name(),
                    actual_book.len(),
                    expected_book.len()
                ));
            }
        }

        if total_alive != self.id_index.len() {
            return Err(format!(
                "id_index leak: index_len={} vs live_nodes={}",
                self.id_index.len(),
                total_alive
            ));
        }

        let resting = self.resting_total_qty(Side::Bid) + self.resting_total_qty(Side::Ask);
        let lhs = self.accounting.accepted_qty_scaled;
        let rhs = self.accounting.maker_filled_qty_scaled
            + self.accounting.taker_filled_qty_scaled
            + self.accounting.cancelled_or_expired_qty_scaled
            + resting;
        if lhs != rhs {
            return Err(format!(
                "quantity conservation violated: accepted={lhs} vs accounted={rhs}"
            ));
        }
        Ok(())
    }
}
