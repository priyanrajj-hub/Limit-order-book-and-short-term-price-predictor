use chrono::{DateTime, Utc};
use lob_db::{ParseFixedError, parse_binance_ts_utc, parse_scaled_1e8};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct RestDepthSnapshot {
    #[serde(rename = "lastUpdateId")]
    pub last_update_id: u64,
    pub bids: Vec<[String; 2]>,
    pub asks: Vec<[String; 2]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDepthSnapshot {
    pub symbol: String,
    pub ts: DateTime<Utc>,
    pub last_update_id: u64,
    pub bid_prices: Vec<i64>,
    pub bid_qtys: Vec<i64>,
    pub ask_prices: Vec<i64>,
    pub ask_qtys: Vec<i64>,
}

impl RestDepthSnapshot {
    pub fn into_parsed(
        self,
        symbol: String,
        ts: DateTime<Utc>,
    ) -> Result<ParsedDepthSnapshot, ParseFixedError> {
        let (bid_prices, bid_qtys) = parse_levels(&self.bids)?;
        let (ask_prices, ask_qtys) = parse_levels(&self.asks)?;
        Ok(ParsedDepthSnapshot {
            symbol,
            ts,
            last_update_id: self.last_update_id,
            bid_prices,
            bid_qtys,
            ask_prices,
            ask_qtys,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CombinedStreamEnvelope {
    pub stream: String,
    pub data: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawDepthUpdateEvent {
    #[serde(rename = "E")]
    pub event_time: i64,
    #[serde(rename = "s")]
    pub symbol: String,
    #[serde(rename = "U")]
    pub first_update_id: u64,
    #[serde(rename = "u")]
    pub final_update_id: u64,
    #[serde(rename = "b")]
    pub bids: Vec<[String; 2]>,
    #[serde(rename = "a")]
    pub asks: Vec<[String; 2]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepthUpdateEvent {
    pub symbol: String,
    pub ts: DateTime<Utc>,
    pub received_at: DateTime<Utc>,
    pub first_update_id: u64,
    pub final_update_id: u64,
    pub bid_prices: Vec<i64>,
    pub bid_qtys: Vec<i64>,
    pub ask_prices: Vec<i64>,
    pub ask_qtys: Vec<i64>,
}

impl RawDepthUpdateEvent {
    pub fn into_parsed(
        self,
        received_at: DateTime<Utc>,
    ) -> Result<DepthUpdateEvent, ParseFixedError> {
        let ts = parse_binance_ts_utc(self.event_time)?;
        let (bid_prices, bid_qtys) = parse_levels(&self.bids)?;
        let (ask_prices, ask_qtys) = parse_levels(&self.asks)?;
        Ok(DepthUpdateEvent {
            symbol: self.symbol,
            ts,
            received_at,
            first_update_id: self.first_update_id,
            final_update_id: self.final_update_id,
            bid_prices,
            bid_qtys,
            ask_prices,
            ask_qtys,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawAggTradeEvent {
    #[serde(rename = "E")]
    pub event_time: i64,
    #[serde(rename = "s")]
    pub symbol: String,
    #[serde(rename = "a")]
    pub agg_trade_id: i64,
    #[serde(rename = "p")]
    pub price: String,
    #[serde(rename = "q")]
    pub quantity: String,
    #[serde(rename = "f")]
    pub first_trade_id: i64,
    #[serde(rename = "l")]
    pub last_trade_id: i64,
    #[serde(rename = "T")]
    pub trade_time: i64,
    #[serde(rename = "m")]
    pub is_buyer_maker: bool,
    #[serde(rename = "M", default = "default_true")]
    pub is_best_match: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggTradeEvent {
    pub symbol: String,
    pub agg_trade_id: i64,
    pub ts: DateTime<Utc>,
    pub price_scaled: i64,
    pub qty_scaled: i64,
    pub first_trade_id: i64,
    pub last_trade_id: i64,
    pub is_buyer_maker: bool,
    pub is_best_match: bool,
}

impl RawAggTradeEvent {
    pub fn into_parsed(self) -> Result<AggTradeEvent, ParseFixedError> {
        Ok(AggTradeEvent {
            symbol: self.symbol,
            agg_trade_id: self.agg_trade_id,
            ts: parse_binance_ts_utc(self.trade_time)?,
            price_scaled: parse_scaled_1e8(&self.price)?,
            qty_scaled: parse_scaled_1e8(&self.quantity)?,
            first_trade_id: self.first_trade_id,
            last_trade_id: self.last_trade_id,
            is_buyer_maker: self.is_buyer_maker,
            is_best_match: self.is_best_match,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServerShutdownEvent {
    #[serde(rename = "E")]
    pub event_time: i64,
    #[serde(rename = "T")]
    pub shutdown_time: i64,
}

#[derive(Debug, Clone)]
pub enum StreamMessage {
    DepthUpdate(DepthUpdateEvent),
    AggTrade(AggTradeEvent),
    ServerShutdown(ServerShutdownEvent),
}

pub fn decode_combined_message(
    raw_text: &str,
    received_at: DateTime<Utc>,
) -> anyhow::Result<Option<StreamMessage>> {
    let env: CombinedStreamEnvelope = serde_json::from_str(raw_text)?;
    let event_type = env
        .data
        .get("e")
        .and_then(|v| v.as_str())
        .unwrap_or_default();

    match event_type {
        "depthUpdate" => {
            let ev: RawDepthUpdateEvent = serde_json::from_value(env.data)?;
            Ok(Some(StreamMessage::DepthUpdate(
                ev.into_parsed(received_at)?,
            )))
        }
        "aggTrade" => {
            let ev: RawAggTradeEvent = serde_json::from_value(env.data)?;
            Ok(Some(StreamMessage::AggTrade(ev.into_parsed()?)))
        }
        "serverShutdown" => {
            let ev: ServerShutdownEvent = serde_json::from_value(env.data)?;
            Ok(Some(StreamMessage::ServerShutdown(ev)))
        }
        _ => Ok(None),
    }
}

fn parse_levels(levels: &[[String; 2]]) -> Result<(Vec<i64>, Vec<i64>), ParseFixedError> {
    let mut prices = Vec::with_capacity(levels.len());
    let mut qtys = Vec::with_capacity(levels.len());
    for [p, q] in levels {
        prices.push(parse_scaled_1e8(p)?);
        qtys.push(parse_scaled_1e8(q)?);
    }
    Ok((prices, qtys))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_live_depth_and_agg_trade_messages() {
        let now = Utc::now();
        let depth_json = r#"{"stream":"btcusdt@depth@100ms","data":{"e":"depthUpdate","E":1797172742614,"s":"BTCUSDT","U":105253439376,"u":105253439396,"b":[["47927.21000000","5.15729000"],["47889.12000000","0.00000000"]],"a":[["47927.95000000","1.25000000"]]}}"#;
        let msg = decode_combined_message(depth_json, now).unwrap().unwrap();
        match msg {
            StreamMessage::DepthUpdate(d) => {
                assert_eq!(d.symbol, "BTCUSDT");
                assert_eq!(d.first_update_id, 105253439376);
                assert_eq!(d.final_update_id, 105253439396);
                assert_eq!(d.bid_prices, vec![4_792_721_000_000, 4_788_912_000_000]);
                assert_eq!(d.bid_qtys, vec![515_729_000, 0]);
            }
            _ => panic!("expected DepthUpdate"),
        }

        let trade_json = r#"{"stream":"ethusdt@aggTrade","data":{"e":"aggTrade","E":1797172742614,"s":"ETHUSDT","a":99123,"p":"2850.15000000","q":"0.50000000","f":1000,"l":1001,"T":1797172742610,"m":true,"M":true}}"#;
        let msg2 = decode_combined_message(trade_json, now).unwrap().unwrap();
        match msg2 {
            StreamMessage::AggTrade(t) => {
                assert_eq!(t.symbol, "ETHUSDT");
                assert_eq!(t.agg_trade_id, 99123);
                assert_eq!(t.price_scaled, 285_015_000_000);
                assert_eq!(t.qty_scaled, 50_000_000);
                assert!(t.is_buyer_maker);
            }
            _ => panic!("expected AggTrade"),
        }
    }
}
