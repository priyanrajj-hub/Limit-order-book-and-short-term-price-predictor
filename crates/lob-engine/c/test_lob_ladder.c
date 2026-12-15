#include "lob_ladder.h"

#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

static uint64_t xorshift64(uint64_t *state) {
    uint64_t x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    return x;
}

static void assert_sorted_invariants(const LobBook *book) {
    size_t bn = lob_book_level_count(book, LOB_SIDE_BID);
    if (bn > 0) {
        LobLevel *lvls = (LobLevel *)malloc(bn * sizeof(LobLevel));
        assert(lvls != NULL);
        size_t copied = lob_book_copy_levels_best_first(book, LOB_SIDE_BID, lvls, bn);
        assert(copied == bn);
        for (size_t i = 0; i < copied; i += 1) {
            assert(lvls[i].qty_scaled > 0);
            if (i > 0) {
                assert(lvls[i - 1].price_scaled > lvls[i].price_scaled);
            }
        }
        free(lvls);
    }

    size_t an = lob_book_level_count(book, LOB_SIDE_ASK);
    if (an > 0) {
        LobLevel *lvls = (LobLevel *)malloc(an * sizeof(LobLevel));
        assert(lvls != NULL);
        size_t copied = lob_book_copy_levels_best_first(book, LOB_SIDE_ASK, lvls, an);
        assert(copied == an);
        for (size_t i = 0; i < copied; i += 1) {
            assert(lvls[i].qty_scaled > 0);
            if (i > 0) {
                assert(lvls[i - 1].price_scaled < lvls[i].price_scaled);
            }
        }
        free(lvls);
    }
}

static void test_basic_and_edge_cases(void) {
    LobBook *book = lob_book_create(2);
    assert(book != NULL);

    int64_t p = 0;
    int64_t q = 0;
    assert(lob_book_best_bid(book, &p, &q) == 0);
    assert(lob_book_best_ask(book, &p, &q) == 0);

    /* Reject invalid parameters safely without UB */
    assert(lob_book_set_level(NULL, LOB_SIDE_BID, 100, 1) == LOB_ERR_INVALID);
    assert(lob_book_set_level(book, 9, 100, 1) == LOB_ERR_INVALID);
    assert(lob_book_set_level(book, LOB_SIDE_BID, 0, 1) == LOB_ERR_INVALID);
    assert(lob_book_set_level(book, LOB_SIDE_BID, -5, 1) == LOB_ERR_INVALID);
    assert(lob_book_set_level(book, LOB_SIDE_BID, 100, -1) == LOB_ERR_INVALID);
    assert(lob_book_apply_batch(book, NULL, NULL, 0, NULL, NULL, 0) == LOB_OK);
    assert(lob_book_apply_batch(book, NULL, &q, 1, NULL, NULL, 0) == LOB_ERR_INVALID);

    /* Insert multiple bids/asks triggering realloc growth and tail/middle/head shifts */
    assert(lob_book_set_level(book, LOB_SIDE_BID, 10000, 150) == LOB_OK);
    assert(lob_book_set_level(book, LOB_SIDE_BID, 9900, 200) == LOB_OK);
    assert(lob_book_set_level(book, LOB_SIDE_BID, 10200, 300) == LOB_OK);
    assert(lob_book_set_level(book, LOB_SIDE_BID, 10100, 400) == LOB_OK);
    assert(lob_book_best_bid(book, &p, &q) == 1);
    assert(p == 10200 && q == 300);

    assert(lob_book_set_level(book, LOB_SIDE_ASK, 10500, 50) == LOB_OK);
    assert(lob_book_set_level(book, LOB_SIDE_ASK, 10300, 75) == LOB_OK);
    assert(lob_book_set_level(book, LOB_SIDE_ASK, 10400, 90) == LOB_OK);
    assert(lob_book_best_ask(book, &p, &q) == 1);
    assert(p == 10300 && q == 75);

    /* Available contra quantity with overflow-safe saturation */
    assert(lob_book_available_contra_qty(book, LOB_SIDE_ASK, 10400, 1, 500) == 165);
    assert(lob_book_available_contra_qty(book, LOB_SIDE_ASK, 10400, 1, 100) == 100);
    assert(lob_book_available_contra_qty(book, LOB_SIDE_ASK, 0, 0, INT64_MAX) == 215);

    /* Update existing and delete top/middle/idempotent-absent */
    assert(lob_book_set_level(book, LOB_SIDE_BID, 10200, 0) == LOB_OK);
    assert(lob_book_best_bid(book, &p, &q) == 1);
    assert(p == 10100 && q == 400);
    assert(lob_book_set_level(book, LOB_SIDE_BID, 12345, 0) == LOB_OK);
    assert(lob_book_get_qty(book, LOB_SIDE_BID, 10000, &q) == 1 && q == 150);
    assert(lob_book_get_qty(book, LOB_SIDE_BID, 10200, &q) == 0 && q == 0);

    assert_sorted_invariants(book);
    lob_book_clear(book);
    assert(lob_book_level_count(book, LOB_SIDE_BID) == 0);
    assert(lob_book_level_count(book, LOB_SIDE_ASK) == 0);
    lob_book_destroy(book);
    lob_book_destroy(NULL);
}

static void test_randomized_against_reference(void) {
    enum { N_PRICES = 128 };
    int64_t ref_bids[N_PRICES] = {0};
    int64_t ref_asks[N_PRICES] = {0};
    LobBook *book = lob_book_create(0);
    assert(book != NULL);

    uint64_t rng = 0x9e3779b97f4a7c15ULL;
    for (int step = 0; step < 5000; step += 1) {
        uint8_t side = (uint8_t)(xorshift64(&rng) & 1ULL);
        size_t bucket = (size_t)(xorshift64(&rng) % N_PRICES);
        int64_t price = (int64_t)(100000 + bucket * 10);
        int64_t qty = (xorshift64(&rng) % 4 == 0) ? 0 : (int64_t)(1 + (xorshift64(&rng) % 50000));

        assert(lob_book_set_level(book, side, price, qty) == LOB_OK);
        if (side == LOB_SIDE_BID) {
            ref_bids[bucket] = qty;
        } else {
            ref_asks[bucket] = qty;
        }

        if (step % 50 == 0) {
            assert_sorted_invariants(book);
            int64_t expected_bid = 0;
            int64_t expected_bid_q = 0;
            for (size_t i = N_PRICES; i > 0; i -= 1) {
                if (ref_bids[i - 1] > 0) {
                    expected_bid = (int64_t)(100000 + (i - 1) * 10);
                    expected_bid_q = ref_bids[i - 1];
                    break;
                }
            }
            int64_t got_p = 0;
            int64_t got_q = 0;
            int has_b = lob_book_best_bid(book, &got_p, &got_q);
            assert(has_b == (expected_bid > 0 ? 1 : 0));
            if (has_b) {
                assert(got_p == expected_bid && got_q == expected_bid_q);
            }

            int64_t expected_ask = 0;
            int64_t expected_ask_q = 0;
            for (size_t i = 0; i < N_PRICES; i += 1) {
                if (ref_asks[i] > 0) {
                    expected_ask = (int64_t)(100000 + i * 10);
                    expected_ask_q = ref_asks[i];
                    break;
                }
            }
            int has_a = lob_book_best_ask(book, &got_p, &got_q);
            assert(has_a == (expected_ask > 0 ? 1 : 0));
            if (has_a) {
                assert(got_p == expected_ask && got_q == expected_ask_q);
            }
        }
    }

    lob_book_destroy(book);
}

int main(void) {
    test_basic_and_edge_cases();
    test_randomized_against_reference();
    printf("PASS: C17 lob_ladder ASan + UBSan suite passed (5000 randomized + edge cases)\n");
    return 0;
}
