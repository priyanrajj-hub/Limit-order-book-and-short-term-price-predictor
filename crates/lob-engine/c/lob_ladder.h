#ifndef LOB_LADDER_H
#define LOB_LADDER_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define LOB_SIDE_BID ((uint8_t)0)
#define LOB_SIDE_ASK ((uint8_t)1)

#define LOB_OK ((int32_t)0)
#define LOB_ERR_INVALID ((int32_t)-1)
#define LOB_ERR_NOMEM ((int32_t)-2)
#define LOB_ERR_OVERFLOW ((int32_t)-3)

typedef struct LobLevel {
    int64_t price_scaled;
    int64_t qty_scaled;
} LobLevel;

typedef struct LobBook LobBook;

LobBook *lob_book_create(size_t initial_cap);
void lob_book_destroy(LobBook *book);
void lob_book_clear(LobBook *book);

int32_t lob_book_set_level(
    LobBook *book,
    uint8_t side,
    int64_t price_scaled,
    int64_t qty_scaled
);

int32_t lob_book_apply_batch(
    LobBook *book,
    const int64_t *bid_prices,
    const int64_t *bid_qtys,
    size_t bid_len,
    const int64_t *ask_prices,
    const int64_t *ask_qtys,
    size_t ask_len
);

int32_t lob_book_best_bid(
    const LobBook *book,
    int64_t *out_price,
    int64_t *out_qty
);

int32_t lob_book_best_ask(
    const LobBook *book,
    int64_t *out_price,
    int64_t *out_qty
);

int32_t lob_book_get_qty(
    const LobBook *book,
    uint8_t side,
    int64_t price_scaled,
    int64_t *out_qty
);

size_t lob_book_level_count(const LobBook *book, uint8_t side);

size_t lob_book_copy_levels_best_first(
    const LobBook *book,
    uint8_t side,
    LobLevel *out_levels,
    size_t max_levels
);

int64_t lob_book_available_contra_qty(
    const LobBook *book,
    uint8_t resting_side,
    int64_t limit_price,
    int has_limit,
    int64_t target_qty
);

#ifdef __cplusplus
}
#endif

#endif /* LOB_LADDER_H */
