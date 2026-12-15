#include "lob_ladder.h"

#include <stdlib.h>
#include <string.h>

typedef struct LobSide {
    LobLevel *items;
    size_t len;
    size_t cap;
} LobSide;

struct LobBook {
    /* Bids sorted ascending: best bid sits at bids.items[bids.len - 1] in O(1). */
    LobSide bids;
    /* Asks sorted descending: best ask sits at asks.items[asks.len - 1] in O(1). */
    LobSide asks;
};

static int32_t init_side(LobSide *side, size_t cap) {
    side->len = 0;
    side->cap = 0;
    side->items = NULL;
    if (cap == 0) {
        return LOB_OK;
    }
    if (cap > SIZE_MAX / sizeof(LobLevel)) {
        return LOB_ERR_OVERFLOW;
    }
    side->items = (LobLevel *)malloc(cap * sizeof(LobLevel));
    if (side->items == NULL) {
        return LOB_ERR_NOMEM;
    }
    side->cap = cap;
    return LOB_OK;
}

static int32_t ensure_capacity(LobSide *side, size_t min_cap) {
    if (min_cap <= side->cap) {
        return LOB_OK;
    }
    size_t next_cap = side->cap == 0 ? 16 : side->cap;
    while (next_cap < min_cap) {
        if (next_cap > SIZE_MAX / 2) {
            next_cap = min_cap;
            break;
        }
        next_cap *= 2;
    }
    if (next_cap > SIZE_MAX / sizeof(LobLevel)) {
        return LOB_ERR_OVERFLOW;
    }
    LobLevel *grown = (LobLevel *)realloc(side->items, next_cap * sizeof(LobLevel));
    if (grown == NULL) {
        return LOB_ERR_NOMEM;
    }
    side->items = grown;
    side->cap = next_cap;
    return LOB_OK;
}

static size_t find_slot(
    const LobSide *side,
    uint8_t side_kind,
    int64_t price_scaled,
    int *out_found
) {
    size_t lo = 0;
    size_t hi = side->len;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        int64_t mid_price = side->items[mid].price_scaled;
        if (side_kind == LOB_SIDE_BID) {
            if (mid_price < price_scaled) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        } else {
            if (mid_price > price_scaled) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
    }
    if (lo < side->len && side->items[lo].price_scaled == price_scaled) {
        *out_found = 1;
    } else {
        *out_found = 0;
    }
    return lo;
}

LobBook *lob_book_create(size_t initial_cap) {
    LobBook *book = (LobBook *)malloc(sizeof(LobBook));
    if (book == NULL) {
        return NULL;
    }
    if (init_side(&book->bids, initial_cap) != LOB_OK) {
        free(book);
        return NULL;
    }
    if (init_side(&book->asks, initial_cap) != LOB_OK) {
        free(book->bids.items);
        free(book);
        return NULL;
    }
    return book;
}

void lob_book_destroy(LobBook *book) {
    if (book == NULL) {
        return;
    }
    free(book->bids.items);
    free(book->asks.items);
    book->bids.items = NULL;
    book->asks.items = NULL;
    book->bids.len = 0;
    book->asks.len = 0;
    book->bids.cap = 0;
    book->asks.cap = 0;
    free(book);
}

void lob_book_clear(LobBook *book) {
    if (book == NULL) {
        return;
    }
    book->bids.len = 0;
    book->asks.len = 0;
}

int32_t lob_book_set_level(
    LobBook *book,
    uint8_t side_kind,
    int64_t price_scaled,
    int64_t qty_scaled
) {
    if (book == NULL || price_scaled <= 0 || qty_scaled < 0) {
        return LOB_ERR_INVALID;
    }
    if (side_kind != LOB_SIDE_BID && side_kind != LOB_SIDE_ASK) {
        return LOB_ERR_INVALID;
    }

    LobSide *side = side_kind == LOB_SIDE_BID ? &book->bids : &book->asks;
    int found = 0;
    size_t idx = find_slot(side, side_kind, price_scaled, &found);

    if (qty_scaled == 0) {
        if (!found) {
            return LOB_OK;
        }
        size_t tail = side->len - idx - 1;
        if (tail > 0) {
            memmove(&side->items[idx], &side->items[idx + 1], tail * sizeof(LobLevel));
        }
        side->len -= 1;
        return LOB_OK;
    }

    if (found) {
        side->items[idx].qty_scaled = qty_scaled;
        return LOB_OK;
    }

    if (side->len == SIZE_MAX) {
        return LOB_ERR_OVERFLOW;
    }
    int32_t cap_rc = ensure_capacity(side, side->len + 1);
    if (cap_rc != LOB_OK) {
        return cap_rc;
    }

    size_t tail = side->len - idx;
    if (tail > 0) {
        memmove(&side->items[idx + 1], &side->items[idx], tail * sizeof(LobLevel));
    }
    side->items[idx].price_scaled = price_scaled;
    side->items[idx].qty_scaled = qty_scaled;
    side->len += 1;
    return LOB_OK;
}

int32_t lob_book_apply_batch(
    LobBook *book,
    const int64_t *bid_prices,
    const int64_t *bid_qtys,
    size_t bid_len,
    const int64_t *ask_prices,
    const int64_t *ask_qtys,
    size_t ask_len
) {
    if (book == NULL) {
        return LOB_ERR_INVALID;
    }
    if (bid_len > 0 && (bid_prices == NULL || bid_qtys == NULL)) {
        return LOB_ERR_INVALID;
    }
    if (ask_len > 0 && (ask_prices == NULL || ask_qtys == NULL)) {
        return LOB_ERR_INVALID;
    }

    for (size_t i = 0; i < bid_len; i += 1) {
        int32_t rc = lob_book_set_level(book, LOB_SIDE_BID, bid_prices[i], bid_qtys[i]);
        if (rc != LOB_OK) {
            return rc;
        }
    }
    for (size_t i = 0; i < ask_len; i += 1) {
        int32_t rc = lob_book_set_level(book, LOB_SIDE_ASK, ask_prices[i], ask_qtys[i]);
        if (rc != LOB_OK) {
            return rc;
        }
    }
    return LOB_OK;
}

int32_t lob_book_best_bid(
    const LobBook *book,
    int64_t *out_price,
    int64_t *out_qty
) {
    if (book == NULL || out_price == NULL || out_qty == NULL) {
        return LOB_ERR_INVALID;
    }
    if (book->bids.len == 0) {
        return 0;
    }
    LobLevel best = book->bids.items[book->bids.len - 1];
    *out_price = best.price_scaled;
    *out_qty = best.qty_scaled;
    return 1;
}

int32_t lob_book_best_ask(
    const LobBook *book,
    int64_t *out_price,
    int64_t *out_qty
) {
    if (book == NULL || out_price == NULL || out_qty == NULL) {
        return LOB_ERR_INVALID;
    }
    if (book->asks.len == 0) {
        return 0;
    }
    LobLevel best = book->asks.items[book->asks.len - 1];
    *out_price = best.price_scaled;
    *out_qty = best.qty_scaled;
    return 1;
}

int32_t lob_book_get_qty(
    const LobBook *book,
    uint8_t side_kind,
    int64_t price_scaled,
    int64_t *out_qty
) {
    if (book == NULL || out_qty == NULL || price_scaled <= 0) {
        return LOB_ERR_INVALID;
    }
    if (side_kind != LOB_SIDE_BID && side_kind != LOB_SIDE_ASK) {
        return LOB_ERR_INVALID;
    }
    const LobSide *side = side_kind == LOB_SIDE_BID ? &book->bids : &book->asks;
    int found = 0;
    size_t idx = find_slot(side, side_kind, price_scaled, &found);
    if (!found) {
        *out_qty = 0;
        return 0;
    }
    *out_qty = side->items[idx].qty_scaled;
    return 1;
}

size_t lob_book_level_count(const LobBook *book, uint8_t side_kind) {
    if (book == NULL) {
        return 0;
    }
    if (side_kind == LOB_SIDE_BID) {
        return book->bids.len;
    }
    if (side_kind == LOB_SIDE_ASK) {
        return book->asks.len;
    }
    return 0;
}

size_t lob_book_copy_levels_best_first(
    const LobBook *book,
    uint8_t side_kind,
    LobLevel *out_levels,
    size_t max_levels
) {
    if (book == NULL || out_levels == NULL || max_levels == 0) {
        return 0;
    }
    if (side_kind != LOB_SIDE_BID && side_kind != LOB_SIDE_ASK) {
        return 0;
    }
    const LobSide *side = side_kind == LOB_SIDE_BID ? &book->bids : &book->asks;
    size_t n = side->len < max_levels ? side->len : max_levels;
    for (size_t i = 0; i < n; i += 1) {
        out_levels[i] = side->items[side->len - 1 - i];
    }
    return n;
}

int64_t lob_book_available_contra_qty(
    const LobBook *book,
    uint8_t resting_side,
    int64_t limit_price,
    int has_limit,
    int64_t target_qty
) {
    if (book == NULL || target_qty <= 0) {
        return 0;
    }
    if (resting_side != LOB_SIDE_BID && resting_side != LOB_SIDE_ASK) {
        return 0;
    }
    const LobSide *side = resting_side == LOB_SIDE_BID ? &book->bids : &book->asks;
    int64_t remaining = target_qty;
    int64_t collected = 0;

    for (size_t i = side->len; i > 0; i -= 1) {
        LobLevel lvl = side->items[i - 1];
        if (has_limit) {
            if (resting_side == LOB_SIDE_ASK && lvl.price_scaled > limit_price) {
                break;
            }
            if (resting_side == LOB_SIDE_BID && lvl.price_scaled < limit_price) {
                break;
            }
        }
        if (lvl.qty_scaled >= remaining) {
            return target_qty;
        }
        collected += lvl.qty_scaled;
        remaining -= lvl.qty_scaled;
    }
    return collected;
}
