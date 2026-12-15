use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::ptr::{self, NonNull};

use crate::ffi;
use crate::types::{EngineError, PriceLevel, Side};

/// Common abstraction across all three DAA price-level structures:
/// 1. `BTreeBook` (`std::collections::BTreeMap`)
/// 2. `LazyHeapBook` (`BinaryHeap` + lazy deletion + active quantity map)
/// 3. `CFfiLadderBook` (C17 contiguous sorted array ladder via FFI)
pub trait PriceLevelBook {
    fn name(&self) -> &'static str;
    fn clear(&mut self);
    fn set_level(
        &mut self,
        side: Side,
        price_scaled: i64,
        qty_scaled: i64,
    ) -> Result<(), EngineError>;

    fn apply_batch(
        &mut self,
        bid_prices: &[i64],
        bid_qtys: &[i64],
        ask_prices: &[i64],
        ask_qtys: &[i64],
    ) -> Result<(), EngineError> {
        if bid_prices.len() != bid_qtys.len() || ask_prices.len() != ask_qtys.len() {
            return Err(EngineError::InvalidArgument);
        }
        for (&p, &q) in bid_prices.iter().zip(bid_qtys) {
            self.set_level(Side::Bid, p, q)?;
        }
        for (&p, &q) in ask_prices.iter().zip(ask_qtys) {
            self.set_level(Side::Ask, p, q)?;
        }
        Ok(())
    }

    fn apply_snapshot(
        &mut self,
        bid_prices: &[i64],
        bid_qtys: &[i64],
        ask_prices: &[i64],
        ask_qtys: &[i64],
    ) -> Result<(), EngineError> {
        if bid_prices.len() != bid_qtys.len() || ask_prices.len() != ask_qtys.len() {
            return Err(EngineError::InvalidArgument);
        }
        self.clear();
        self.apply_batch(bid_prices, bid_qtys, ask_prices, ask_qtys)
    }

    fn best_bid(&self) -> Option<PriceLevel>;
    fn best_ask(&self) -> Option<PriceLevel>;
    fn qty_at(&self, side: Side, price_scaled: i64) -> i64;
    fn level_count(&self, side: Side) -> usize;

    /// Returns up to `limit` levels ordered from best price outward.
    fn top_levels(&self, side: Side, limit: usize) -> Vec<PriceLevel>;

    /// Computes available liquidity on `resting_side` up to `limit_price` (inclusive),
    /// saturated cleanly at `target_qty` to prevent signed overflow.
    fn available_contra_qty(
        &self,
        resting_side: Side,
        limit_price: Option<i64>,
        target_qty: i64,
    ) -> i64;

    /// Exports an ordered `BTreeMap<price_scaled, qty_scaled>` view for snapshot parity checks.
    fn side_as_btreemap(&self, side: Side) -> BTreeMap<i64, i64>;

    fn is_crossed(&self) -> bool {
        match (self.best_bid(), self.best_ask()) {
            (Some(b), Some(a)) => b.price_scaled >= a.price_scaled,
            _ => false,
        }
    }
}

fn validate_level_args(price_scaled: i64, qty_scaled: i64) -> Result<(), EngineError> {
    if price_scaled <= 0 || qty_scaled < 0 {
        return Err(EngineError::InvalidArgument);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 1. BTreeMap Book
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct BTreeBook {
    bids: BTreeMap<i64, i64>,
    asks: BTreeMap<i64, i64>,
}

impl BTreeBook {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl PriceLevelBook for BTreeBook {
    fn name(&self) -> &'static str {
        "BTreeMap"
    }

    fn clear(&mut self) {
        self.bids.clear();
        self.asks.clear();
    }

    fn set_level(
        &mut self,
        side: Side,
        price_scaled: i64,
        qty_scaled: i64,
    ) -> Result<(), EngineError> {
        validate_level_args(price_scaled, qty_scaled)?;
        let map = match side {
            Side::Bid => &mut self.bids,
            Side::Ask => &mut self.asks,
        };
        if qty_scaled == 0 {
            map.remove(&price_scaled);
        } else {
            map.insert(price_scaled, qty_scaled);
        }
        Ok(())
    }

    fn best_bid(&self) -> Option<PriceLevel> {
        self.bids
            .iter()
            .next_back()
            .map(|(&price_scaled, &qty_scaled)| PriceLevel {
                price_scaled,
                qty_scaled,
            })
    }

    fn best_ask(&self) -> Option<PriceLevel> {
        self.asks
            .iter()
            .next()
            .map(|(&price_scaled, &qty_scaled)| PriceLevel {
                price_scaled,
                qty_scaled,
            })
    }

    fn qty_at(&self, side: Side, price_scaled: i64) -> i64 {
        if price_scaled <= 0 {
            return 0;
        }
        let map = match side {
            Side::Bid => &self.bids,
            Side::Ask => &self.asks,
        };
        map.get(&price_scaled).copied().unwrap_or(0)
    }

    fn level_count(&self, side: Side) -> usize {
        match side {
            Side::Bid => self.bids.len(),
            Side::Ask => self.asks.len(),
        }
    }

    fn top_levels(&self, side: Side, limit: usize) -> Vec<PriceLevel> {
        if limit == 0 {
            return Vec::new();
        }
        match side {
            Side::Bid => self
                .bids
                .iter()
                .rev()
                .take(limit)
                .map(|(&price_scaled, &qty_scaled)| PriceLevel {
                    price_scaled,
                    qty_scaled,
                })
                .collect(),
            Side::Ask => self
                .asks
                .iter()
                .take(limit)
                .map(|(&price_scaled, &qty_scaled)| PriceLevel {
                    price_scaled,
                    qty_scaled,
                })
                .collect(),
        }
    }

    fn available_contra_qty(
        &self,
        resting_side: Side,
        limit_price: Option<i64>,
        target_qty: i64,
    ) -> i64 {
        if target_qty <= 0 {
            return 0;
        }
        let mut remaining = target_qty;
        let mut collected = 0i64;
        match resting_side {
            Side::Ask => {
                for (&p, &q) in &self.asks {
                    if let Some(lim) = limit_price
                        && p > lim
                    {
                        break;
                    }
                    if q >= remaining {
                        return target_qty;
                    }
                    collected += q;
                    remaining -= q;
                }
            }
            Side::Bid => {
                for (&p, &q) in self.bids.iter().rev() {
                    if let Some(lim) = limit_price
                        && p < lim
                    {
                        break;
                    }
                    if q >= remaining {
                        return target_qty;
                    }
                    collected += q;
                    remaining -= q;
                }
            }
        }
        collected
    }

    fn side_as_btreemap(&self, side: Side) -> BTreeMap<i64, i64> {
        match side {
            Side::Bid => self.bids.clone(),
            Side::Ask => self.asks.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// 2. BinaryHeap with Lazy Deletion Book
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct LazyHeapBook {
    bid_qty: HashMap<i64, i64>,
    bid_heap: BinaryHeap<i64>,
    bid_in_heap: HashSet<i64>,
    ask_qty: HashMap<i64, i64>,
    ask_heap: BinaryHeap<Reverse<i64>>,
    ask_in_heap: HashSet<i64>,
}

impl LazyHeapBook {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn clean_bid_top(&mut self) {
        while let Some(&top) = self.bid_heap.peek() {
            if self.bid_qty.contains_key(&top) {
                break;
            }
            self.bid_heap.pop();
            self.bid_in_heap.remove(&top);
        }
        if self.bid_heap.len() > 4 * self.bid_qty.len().max(64) {
            self.bid_heap.clear();
            self.bid_in_heap.clear();
            for &price in self.bid_qty.keys() {
                self.bid_heap.push(price);
                self.bid_in_heap.insert(price);
            }
        }
    }

    fn clean_ask_top(&mut self) {
        while let Some(&Reverse(top)) = self.ask_heap.peek() {
            if self.ask_qty.contains_key(&top) {
                break;
            }
            self.ask_heap.pop();
            self.ask_in_heap.remove(&top);
        }
        if self.ask_heap.len() > 4 * self.ask_qty.len().max(64) {
            self.ask_heap.clear();
            self.ask_in_heap.clear();
            for &price in self.ask_qty.keys() {
                self.ask_heap.push(Reverse(price));
                self.ask_in_heap.insert(price);
            }
        }
    }
}

impl PriceLevelBook for LazyHeapBook {
    fn name(&self) -> &'static str {
        "LazyHeap"
    }

    fn clear(&mut self) {
        self.bid_qty.clear();
        self.bid_heap.clear();
        self.bid_in_heap.clear();
        self.ask_qty.clear();
        self.ask_heap.clear();
        self.ask_in_heap.clear();
    }

    fn set_level(
        &mut self,
        side: Side,
        price_scaled: i64,
        qty_scaled: i64,
    ) -> Result<(), EngineError> {
        validate_level_args(price_scaled, qty_scaled)?;
        match side {
            Side::Bid => {
                if qty_scaled == 0 {
                    self.bid_qty.remove(&price_scaled);
                    self.clean_bid_top();
                } else {
                    self.bid_qty.insert(price_scaled, qty_scaled);
                    if self.bid_in_heap.insert(price_scaled) {
                        self.bid_heap.push(price_scaled);
                    }
                }
            }
            Side::Ask => {
                if qty_scaled == 0 {
                    self.ask_qty.remove(&price_scaled);
                    self.clean_ask_top();
                } else {
                    self.ask_qty.insert(price_scaled, qty_scaled);
                    if self.ask_in_heap.insert(price_scaled) {
                        self.ask_heap.push(Reverse(price_scaled));
                    }
                }
            }
        }
        Ok(())
    }

    fn best_bid(&self) -> Option<PriceLevel> {
        let &price_scaled = self.bid_heap.peek()?;
        let &qty_scaled = self.bid_qty.get(&price_scaled)?;
        Some(PriceLevel {
            price_scaled,
            qty_scaled,
        })
    }

    fn best_ask(&self) -> Option<PriceLevel> {
        let &Reverse(price_scaled) = self.ask_heap.peek()?;
        let &qty_scaled = self.ask_qty.get(&price_scaled)?;
        Some(PriceLevel {
            price_scaled,
            qty_scaled,
        })
    }

    fn qty_at(&self, side: Side, price_scaled: i64) -> i64 {
        if price_scaled <= 0 {
            return 0;
        }
        match side {
            Side::Bid => self.bid_qty.get(&price_scaled).copied().unwrap_or(0),
            Side::Ask => self.ask_qty.get(&price_scaled).copied().unwrap_or(0),
        }
    }

    fn level_count(&self, side: Side) -> usize {
        match side {
            Side::Bid => self.bid_qty.len(),
            Side::Ask => self.ask_qty.len(),
        }
    }

    fn top_levels(&self, side: Side, limit: usize) -> Vec<PriceLevel> {
        if limit == 0 {
            return Vec::new();
        }
        match side {
            Side::Bid => {
                let mut out: Vec<PriceLevel> = self
                    .bid_qty
                    .iter()
                    .map(|(&price_scaled, &qty_scaled)| PriceLevel {
                        price_scaled,
                        qty_scaled,
                    })
                    .collect();
                out.sort_unstable_by_key(|a| Reverse(a.price_scaled));
                out.truncate(limit);
                out
            }
            Side::Ask => {
                let mut out: Vec<PriceLevel> = self
                    .ask_qty
                    .iter()
                    .map(|(&price_scaled, &qty_scaled)| PriceLevel {
                        price_scaled,
                        qty_scaled,
                    })
                    .collect();
                out.sort_unstable_by_key(|a| a.price_scaled);
                out.truncate(limit);
                out
            }
        }
    }

    fn available_contra_qty(
        &self,
        resting_side: Side,
        limit_price: Option<i64>,
        target_qty: i64,
    ) -> i64 {
        if target_qty <= 0 {
            return 0;
        }
        // O(1) fast path when the best level alone satisfies or bounds the FOK order
        match resting_side {
            Side::Ask => {
                let Some(top) = self.best_ask() else {
                    return 0;
                };
                if let Some(lim) = limit_price
                    && top.price_scaled > lim
                {
                    return 0;
                }
                if top.qty_scaled >= target_qty {
                    return target_qty;
                }
                let mut levels: Vec<(&i64, &i64)> = self
                    .ask_qty
                    .iter()
                    .filter(|(p, _)| limit_price.is_none_or(|lim| **p <= lim))
                    .collect();
                levels.sort_unstable_by_key(|(pa, _)| **pa);
                let mut remaining = target_qty;
                let mut collected = 0i64;
                for (_, &q) in levels {
                    if q >= remaining {
                        return target_qty;
                    }
                    collected += q;
                    remaining -= q;
                }
                collected
            }
            Side::Bid => {
                let Some(top) = self.best_bid() else {
                    return 0;
                };
                if let Some(lim) = limit_price
                    && top.price_scaled < lim
                {
                    return 0;
                }
                if top.qty_scaled >= target_qty {
                    return target_qty;
                }
                let mut levels: Vec<(&i64, &i64)> = self
                    .bid_qty
                    .iter()
                    .filter(|(p, _)| limit_price.is_none_or(|lim| **p >= lim))
                    .collect();
                levels.sort_unstable_by_key(|(pa, _)| Reverse(**pa));
                let mut remaining = target_qty;
                let mut collected = 0i64;
                for (_, &q) in levels {
                    if q >= remaining {
                        return target_qty;
                    }
                    collected += q;
                    remaining -= q;
                }
                collected
            }
        }
    }

    fn side_as_btreemap(&self, side: Side) -> BTreeMap<i64, i64> {
        match side {
            Side::Bid => self.bid_qty.iter().map(|(&p, &q)| (p, q)).collect(),
            Side::Ask => self.ask_qty.iter().map(|(&p, &q)| (p, q)).collect(),
        }
    }
}

// ---------------------------------------------------------------------------
// 3. C17 Contiguous Array Ladder via Safe Rust FFI
// ---------------------------------------------------------------------------

pub struct CFfiLadderBook {
    ptr: NonNull<ffi::LobBook>,
}

// SAFETY: Every `CFfiLadderBook` owns a disjoint heap `LobBook` allocation with zero
// global mutable state inside `lob_ladder.c`, so moving ownership across threads is sound.
unsafe impl Send for CFfiLadderBook {}

impl CFfiLadderBook {
    pub fn try_new(initial_cap: usize) -> Result<Self, EngineError> {
        // SAFETY: `lob_book_create` allocates and initializes an independent `LobBook` or returns NULL.
        let raw = unsafe { ffi::lob_book_create(initial_cap) };
        let ptr = NonNull::new(raw).ok_or(EngineError::OutOfMemory)?;
        Ok(Self { ptr })
    }

    #[must_use]
    pub fn new() -> Self {
        Self::try_new(64).expect("failed allocating C17 LobBook")
    }
}

impl Default for CFfiLadderBook {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for CFfiLadderBook {
    fn clone(&self) -> Self {
        let bids = self.top_levels(Side::Bid, self.level_count(Side::Bid));
        let asks = self.top_levels(Side::Ask, self.level_count(Side::Ask));
        let cap = bids.len().max(asks.len()).max(16);
        let mut copy = Self::try_new(cap).expect("failed cloning C17 LobBook");
        let bp: Vec<i64> = bids.iter().map(|l| l.price_scaled).collect();
        let bq: Vec<i64> = bids.iter().map(|l| l.qty_scaled).collect();
        let ap: Vec<i64> = asks.iter().map(|l| l.price_scaled).collect();
        let aq: Vec<i64> = asks.iter().map(|l| l.qty_scaled).collect();
        copy.apply_batch(&bp, &bq, &ap, &aq)
            .expect("failed populating cloned C17 LobBook");
        copy
    }
}

impl Drop for CFfiLadderBook {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` was allocated by `lob_book_create` and is destroyed exactly once here.
        unsafe {
            ffi::lob_book_destroy(self.ptr.as_ptr());
        }
    }
}

fn map_c_status(code: i32) -> Result<(), EngineError> {
    match code {
        ffi::LOB_OK => Ok(()),
        ffi::LOB_ERR_INVALID => Err(EngineError::InvalidArgument),
        ffi::LOB_ERR_NOMEM => Err(EngineError::OutOfMemory),
        ffi::LOB_ERR_OVERFLOW => Err(EngineError::Overflow),
        other => Err(EngineError::UnknownFfi(other)),
    }
}

impl PriceLevelBook for CFfiLadderBook {
    fn name(&self) -> &'static str {
        "C17ArrayLadder"
    }

    fn clear(&mut self) {
        // SAFETY: `self.ptr` is a valid non-null mutable `LobBook` owned by `&mut self`.
        unsafe {
            ffi::lob_book_clear(self.ptr.as_ptr());
        }
    }

    fn set_level(
        &mut self,
        side: Side,
        price_scaled: i64,
        qty_scaled: i64,
    ) -> Result<(), EngineError> {
        validate_level_args(price_scaled, qty_scaled)?;
        // SAFETY: `self.ptr` is valid and `side.as_u8()` maps strictly to 0 or 1.
        let rc = unsafe {
            ffi::lob_book_set_level(self.ptr.as_ptr(), side.as_u8(), price_scaled, qty_scaled)
        };
        map_c_status(rc)
    }

    fn apply_batch(
        &mut self,
        bid_prices: &[i64],
        bid_qtys: &[i64],
        ask_prices: &[i64],
        ask_qtys: &[i64],
    ) -> Result<(), EngineError> {
        if bid_prices.len() != bid_qtys.len() || ask_prices.len() != ask_qtys.len() {
            return Err(EngineError::InvalidArgument);
        }
        let bp_ptr = if bid_prices.is_empty() {
            ptr::null()
        } else {
            bid_prices.as_ptr()
        };
        let bq_ptr = if bid_qtys.is_empty() {
            ptr::null()
        } else {
            bid_qtys.as_ptr()
        };
        let ap_ptr = if ask_prices.is_empty() {
            ptr::null()
        } else {
            ask_prices.as_ptr()
        };
        let aq_ptr = if ask_qtys.is_empty() {
            ptr::null()
        } else {
            ask_qtys.as_ptr()
        };

        // SAFETY: Pointer lengths are checked immediately above; empty slices pass NULL with length 0.
        let rc = unsafe {
            ffi::lob_book_apply_batch(
                self.ptr.as_ptr(),
                bp_ptr,
                bq_ptr,
                bid_prices.len(),
                ap_ptr,
                aq_ptr,
                ask_prices.len(),
            )
        };
        map_c_status(rc)
    }

    fn best_bid(&self) -> Option<PriceLevel> {
        let mut price_scaled = 0i64;
        let mut qty_scaled = 0i64;
        // SAFETY: `self.ptr` and stack out-pointers are valid and aligned.
        let rc = unsafe {
            ffi::lob_book_best_bid(self.ptr.as_ptr(), &mut price_scaled, &mut qty_scaled)
        };
        if rc == 1 {
            Some(PriceLevel {
                price_scaled,
                qty_scaled,
            })
        } else {
            None
        }
    }

    fn best_ask(&self) -> Option<PriceLevel> {
        let mut price_scaled = 0i64;
        let mut qty_scaled = 0i64;
        // SAFETY: `self.ptr` and stack out-pointers are valid and aligned.
        let rc = unsafe {
            ffi::lob_book_best_ask(self.ptr.as_ptr(), &mut price_scaled, &mut qty_scaled)
        };
        if rc == 1 {
            Some(PriceLevel {
                price_scaled,
                qty_scaled,
            })
        } else {
            None
        }
    }

    fn qty_at(&self, side: Side, price_scaled: i64) -> i64 {
        if price_scaled <= 0 {
            return 0;
        }
        let mut out_qty = 0i64;
        // SAFETY: `self.ptr` and `out_qty` are valid.
        let rc = unsafe {
            ffi::lob_book_get_qty(self.ptr.as_ptr(), side.as_u8(), price_scaled, &mut out_qty)
        };
        if rc == 1 { out_qty } else { 0 }
    }

    fn level_count(&self, side: Side) -> usize {
        // SAFETY: `self.ptr` is valid and `side.as_u8()` is in {0, 1}.
        unsafe { ffi::lob_book_level_count(self.ptr.as_ptr(), side.as_u8()) }
    }

    fn top_levels(&self, side: Side, limit: usize) -> Vec<PriceLevel> {
        if limit == 0 {
            return Vec::new();
        }
        let count = self.level_count(side).min(limit);
        if count == 0 {
            return Vec::new();
        }
        let mut buf = vec![ffi::CLobLevel::default(); count];
        // SAFETY: `buf` is sized for at least `count` contiguous `CLobLevel` structs.
        let copied = unsafe {
            ffi::lob_book_copy_levels_best_first(
                self.ptr.as_ptr(),
                side.as_u8(),
                buf.as_mut_ptr(),
                count,
            )
        };
        buf.truncate(copied);
        buf.into_iter()
            .map(|l| PriceLevel {
                price_scaled: l.price_scaled,
                qty_scaled: l.qty_scaled,
            })
            .collect()
    }

    fn available_contra_qty(
        &self,
        resting_side: Side,
        limit_price: Option<i64>,
        target_qty: i64,
    ) -> i64 {
        if target_qty <= 0 {
            return 0;
        }
        let (has_limit, limit) = match limit_price {
            Some(p) => (1, p),
            None => (0, 0),
        };
        // SAFETY: `self.ptr` is valid and C helper saturates cleanly against overflow.
        unsafe {
            ffi::lob_book_available_contra_qty(
                self.ptr.as_ptr(),
                resting_side.as_u8(),
                limit,
                has_limit,
                target_qty,
            )
        }
    }

    fn side_as_btreemap(&self, side: Side) -> BTreeMap<i64, i64> {
        let count = self.level_count(side);
        self.top_levels(side, count)
            .into_iter()
            .map(|l| (l.price_scaled, l.qty_scaled))
            .collect()
    }
}
