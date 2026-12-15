use std::ffi::c_int;

pub const LOB_SIDE_BID: u8 = 0;
pub const LOB_SIDE_ASK: u8 = 1;

pub const LOB_OK: i32 = 0;
pub const LOB_ERR_INVALID: i32 = -1;
pub const LOB_ERR_NOMEM: i32 = -2;
pub const LOB_ERR_OVERFLOW: i32 = -3;

#[repr(C)]
pub struct LobBook {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CLobLevel {
    pub price_scaled: i64,
    pub qty_scaled: i64,
}

unsafe extern "C" {
    pub fn lob_book_create(initial_cap: usize) -> *mut LobBook;
    pub fn lob_book_destroy(book: *mut LobBook);
    pub fn lob_book_clear(book: *mut LobBook);

    pub fn lob_book_set_level(
        book: *mut LobBook,
        side: u8,
        price_scaled: i64,
        qty_scaled: i64,
    ) -> i32;

    pub fn lob_book_apply_batch(
        book: *mut LobBook,
        bid_prices: *const i64,
        bid_qtys: *const i64,
        bid_len: usize,
        ask_prices: *const i64,
        ask_qtys: *const i64,
        ask_len: usize,
    ) -> i32;

    pub fn lob_book_best_bid(book: *const LobBook, out_price: *mut i64, out_qty: *mut i64) -> i32;

    pub fn lob_book_best_ask(book: *const LobBook, out_price: *mut i64, out_qty: *mut i64) -> i32;

    pub fn lob_book_get_qty(
        book: *const LobBook,
        side: u8,
        price_scaled: i64,
        out_qty: *mut i64,
    ) -> i32;

    pub fn lob_book_level_count(book: *const LobBook, side: u8) -> usize;

    pub fn lob_book_copy_levels_best_first(
        book: *const LobBook,
        side: u8,
        out_levels: *mut CLobLevel,
        max_levels: usize,
    ) -> usize;

    pub fn lob_book_available_contra_qty(
        book: *const LobBook,
        resting_side: u8,
        limit_price: i64,
        has_limit: c_int,
        target_qty: i64,
    ) -> i64;
}
