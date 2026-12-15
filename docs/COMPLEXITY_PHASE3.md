# Phase 3 DAA Complexity & Correctness Report (`crates/lob-engine`)

This document states the exact asymptotic time and space complexity of the Phase 3 limit order book and matching engine data structures implemented in `crates/lob-engine` (`BTreeBook`, `LazyHeapBook`, `CFfiLadderBook` over C17 FFI, `MatchingEngine`, and `SlidingWindowTracker`).

> Measured `p50`/`p99` latency and throughput benchmarks across recorded Binance dataset sizes belong to **Phase 4** and are intentionally not populated here.

---

## 1. Price-Level Book Comparison (`$L$` = active price levels on a side)

| Structure | Source | `best_bid` / `best_ask` | `set_level` (insert/update/remove) | `qty_at(price)` | `top_levels(k)` | Space Complexity | Notes |
|---|---|---|---|---|---|---|---|
| `BTreeBook` (`BTreeMap<i64, i64>`) | [book.rs](../crates/lob-engine/src/book.rs) | $O(\log L)$ | $O(\log L)$ | $O(\log L)$ | $O(\log L + k)$ | $O(L)$ | Balanced B-tree (`B=6`), ordered iteration without sorting, moderate pointer indirection per node. |
| `LazyHeapBook` (`BinaryHeap` + `HashMap`) | [book.rs](../crates/lob-engine/src/book.rs) | $O(1)$ | $O(1)$ update / $O(\log H)$ amortised insert ($H \le 4L$) | $O(1)$ expected | $O(L \log L)$ | $O(L)$ bounded via compaction | Maintains clean heap top after deletions and compacts tombstones when $H > 4\max(L, 64)$, bounding stale heap growth. |
| `CFfiLadderBook` (C17 `LobBook` via FFI) | [lob_ladder.c](../crates/lob-engine/c/lob_ladder.c) | $O(1)$ | $O(\log L)$ search + $O(\text{tail})$ `memmove` ($O(1)$ at touch, $O(L)$ worst case) | $O(\log L)$ | $O(k)$ | $O(L)$ contiguous (`16 * cap` B per side) | Bids stored ascending and asks descending so the best level sits at `items[len - 1]`. 5,000 levels require ~80 KB per side (L2 cache-resident). |

---

## 2. FIFO Price-Time Matching Engine (`MatchingEngine<B>`)

Implemented in [engine.rs](../crates/lob-engine/src/engine.rs) using an arena slab (`Vec<OrderNode>` with `free_slots`) + `HashMap<u64, usize>` order ID index + per-level doubly-linked `LevelQueue` (`head`, `tail`, `total_qty_scaled`, `order_count`):

- **Submit resting `Limit` ($N$ = live orders):** $O(1)$ arena allocation + FIFO tail link + price-level update cost ($O(\log L)$ for `BTreeBook`, $O(\log H)$ for `LazyHeapBook`, $O(\log L + \text{tail})$ for `CFfiLadderBook`).
- **Match execution (`Limit` crossing, `Market`, `IOC`, `FOK`):**
  - Each maker fill touches `queue.head` in $O(1)$; an exhausted maker order unlinks in $O(1)$.
  - `FOK` feasibility pre-check (`available_contra_qty`) prevents partial book mutation on rejection: $O(k + \log L)$ on `BTreeBook` and $O(k)$ tail-walk on `CFfiLadderBook` (where $k$ is levels inspected to reach `target_qty`), $O(1)$ fast path on `LazyHeapBook` when best level satisfies or bounds the order and $O(L \log L)$ fallback when deeper levels must be sorted.
- **Cancel by `order_id`:** **$O(1)$ expected** (`id_index.remove` + doubly-linked `prev`/`next` unlink) plus updating/removing the price level in the underlying `PriceLevelBook`.
- **Verified Safety Invariants (`engine_properties.rs`):**
  - Book never crossed (`best_bid < best_ask`).
  - Quantity strictly conserved: `accepted_qty == maker_filled_qty + taker_filled_qty + cancelled_or_expired_qty + resting_bid_qty + resting_ask_qty`.
  - Strict FIFO ordering (`seq` monotonically ascending inside every level queue) and cross-backend bit-exact fill/book parity across `BTreeBook`, `LazyHeapBook`, and `CFfiLadderBook`.

---

## 3. $O(1)$ Amortised Sliding-Window Tracker (`SlidingWindowTracker`)

Implemented in [window.rs](../crates/lob-engine/src/window.rs):

- **Rolling Trade-Sign Volume & OFI:** `VecDeque` timestamp-ordered queues + exact `i128` running sums. Each trade/book tick is pushed once and evicted at most once -> **$O(1)$ amortised time**, $O(W)$ space where $W$ is events in window.
- **Rolling High / Low Mid-Price Range:** Dual monotonic `VecDeque`s keyed by monotonic tick sequence ID (`seq`), ensuring deterministic behavior even when multiple events share the same microsecond timestamp -> **$O(1)$ amortised time**, $O(W)$ space.
- **Realized Return Volatility:** Constant-time update of sliding return count, sum, and sum-of-squares over 1e-8 scaled mid prices -> **$O(1)$ amortised time**.

---

## 4. C17 Memory & Undefined Behavior Verification

The native kernel in [lob_ladder.c](../crates/lob-engine/c/lob_ladder.c) and [test_lob_ladder.c](../crates/lob-engine/c/test_lob_ladder.c) compiles cleanly with strict `-std=c17 -Wall -Wextra -Werror -pedantic` and passes **AddressSanitizer (including LeakSanitizer)** and **UndefinedBehaviorSanitizer** (`-fsanitize=address,undefined -fno-omit-frame-pointer`), checking:
- `NULL` pointer and invalid side/price/quantity guards
- Integer overflow checks on capacity doubling (`SIZE_MAX` guards) and `available_contra_qty` accumulation
- Contiguous `realloc` / `memmove` lifetime safety and `0`-length batch slice guards across Rust FFI.
