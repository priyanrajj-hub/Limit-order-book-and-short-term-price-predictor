use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Exact 1e-8 fixed-point scale aligned with `lob_db::types::FIXED_POINT_SCALE`.
pub const FIXED_POINT_SCALE: i64 = 100_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Side {
    Bid,
    Ask,
}

impl Side {
    #[must_use]
    pub const fn contra(self) -> Self {
        match self {
            Self::Bid => Self::Ask,
            Self::Ask => Self::Bid,
        }
    }

    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Bid => 0,
            Self::Ask => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrderType {
    Limit,
    Market,
    Ioc,
    Fok,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrderStatus {
    Open,
    PartiallyFilled,
    Filled,
    Cancelled,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceLevel {
    pub price_scaled: i64,
    pub qty_scaled: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderRequest {
    pub order_id: u64,
    pub side: Side,
    pub order_type: OrderType,
    pub price_scaled: Option<i64>,
    pub qty_scaled: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FillEvent {
    pub maker_order_id: u64,
    pub taker_order_id: u64,
    pub taker_side: Side,
    pub price_scaled: i64,
    pub qty_scaled: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchOutcome {
    pub order_id: u64,
    pub status: OrderStatus,
    pub filled_qty_scaled: i64,
    pub remaining_qty_scaled: i64,
    pub fills: Vec<FillEvent>,
    pub reject_reason: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum EngineError {
    #[error("invalid book or level argument")]
    InvalidArgument,
    #[error("out of memory in native C kernel")]
    OutOfMemory,
    #[error("integer overflow in native C kernel")]
    Overflow,
    #[error("unknown native kernel error code: {0}")]
    UnknownFfi(i32),
}
