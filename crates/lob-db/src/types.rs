use chrono::{DateTime, Utc};
use thiserror::Error;

/// Exact fixed-point scale factor ($10^8$) used across all price and quantity columns.
pub const FIXED_POINT_SCALE: i64 = 100_000_000;

/// Boundary separating epoch milliseconds (< 1e15) from epoch microseconds (>= 1e15).
/// Binance Spot historical archives switched to microseconds starting 2025-01-01T00:00:00Z
/// (`1_735_689_600_000_000` us). Epoch 1e15 ms is year 33658, so this threshold is unambiguous
/// for all modern market timestamps from 2001 onward.
const MICROSECOND_THRESHOLD: i64 = 1_000_000_000_000_000;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ParseFixedError {
    #[error("empty numeric string")]
    Empty,
    #[error("invalid character in decimal string: {0:?}")]
    InvalidFormat(String),
    #[error("more than 8 fractional digits in {0:?}")]
    TooManyFractionalDigits(String),
    #[error("integer overflow scaling {0:?} by 1e8")]
    Overflow(String),
    #[error("timestamp out of valid UTC range: {0}")]
    InvalidTimestamp(i64),
}

/// Parses a decimal ASCII string strictly into an exact `i64` scaled by `10^8` without
/// touching IEEE-754 floating-point arithmetic.
pub fn parse_scaled_1e8(raw: &str) -> Result<i64, ParseFixedError> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(ParseFixedError::Empty);
    }

    let (neg, unsigned) = if let Some(rest) = s.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = s.strip_prefix('+') {
        (false, rest)
    } else {
        (false, s)
    };

    if unsigned.is_empty() {
        return Err(ParseFixedError::InvalidFormat(raw.to_string()));
    }

    let (int_part, frac_part) = match unsigned.split_once('.') {
        Some((i, f)) => {
            if f.contains('.') || (i.is_empty() && f.is_empty()) {
                return Err(ParseFixedError::InvalidFormat(raw.to_string()));
            }
            (i, f)
        }
        None => (unsigned, ""),
    };

    if !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(ParseFixedError::InvalidFormat(raw.to_string()));
    }

    // Trim trailing zeros beyond 8 decimals? No — reject >8 non-zero digits; allow trailing '0's if <= 8.
    let frac_trimmed = frac_part.trim_end_matches('0');
    if frac_trimmed.len() > 8 {
        return Err(ParseFixedError::TooManyFractionalDigits(raw.to_string()));
    }
    let frac_effective = if frac_part.len() > 8 {
        &frac_part[..8]
    } else {
        frac_part
    };

    let int_val: i64 = if int_part.is_empty() {
        0
    } else {
        int_part
            .parse::<i64>()
            .map_err(|_| ParseFixedError::Overflow(raw.to_string()))?
    };

    let mut frac_val: i64 = 0;
    for b in frac_effective.bytes() {
        frac_val = frac_val * 10 + i64::from(b - b'0');
    }
    for _ in frac_effective.len()..8 {
        frac_val *= 10;
    }

    let mag = int_val
        .checked_mul(FIXED_POINT_SCALE)
        .and_then(|v| v.checked_add(frac_val))
        .ok_or_else(|| ParseFixedError::Overflow(raw.to_string()))?;

    if neg {
        mag.checked_neg()
            .ok_or_else(|| ParseFixedError::Overflow(raw.to_string()))
    } else {
        Ok(mag)
    }
}

/// Formats an exact `10^8` scaled integer back into a canonical decimal string.
pub fn format_scaled_1e8(scaled: i64) -> String {
    let sign = if scaled < 0 { "-" } else { "" };
    let abs = scaled.unsigned_abs();
    let scale = FIXED_POINT_SCALE as u64;
    let whole = abs / scale;
    let frac = abs % scale;
    format!("{sign}{whole}.{frac:08}")
}

/// Converts a Binance timestamp (either 13-digit epoch ms or 16-digit epoch us from
/// 2025-01-01 onward) into UTC `DateTime<Utc>`.
pub fn parse_binance_ts_utc(raw: i64) -> Result<DateTime<Utc>, ParseFixedError> {
    if raw < 0 {
        return Err(ParseFixedError::InvalidTimestamp(raw));
    }
    if raw >= MICROSECOND_THRESHOLD {
        DateTime::from_timestamp_micros(raw).ok_or(ParseFixedError::InvalidTimestamp(raw))
    } else {
        DateTime::from_timestamp_millis(raw).ok_or(ParseFixedError::InvalidTimestamp(raw))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Datelike;

    #[test]
    fn parses_exact_decimals_without_float_drift() {
        assert_eq!(
            parse_scaled_1e8("47957.20000000").unwrap(),
            4_795_720_000_000
        );
        assert_eq!(parse_scaled_1e8("0.00000000").unwrap(), 0);
        assert_eq!(parse_scaled_1e8("0.00001000").unwrap(), 1_000);
        assert_eq!(parse_scaled_1e8("100").unwrap(), 10_000_000_000);
        assert_eq!(parse_scaled_1e8(".5").unwrap(), 50_000_000);
        assert_eq!(parse_scaled_1e8("-0.01").unwrap(), -1_000_000);
        assert_eq!(parse_scaled_1e8("1.2300000000").unwrap(), 123_000_000);
    }

    #[test]
    fn rejects_invalid_or_over_precise_inputs() {
        assert_eq!(parse_scaled_1e8(""), Err(ParseFixedError::Empty));
        assert!(matches!(
            parse_scaled_1e8("1.000000001"),
            Err(ParseFixedError::TooManyFractionalDigits(_))
        ));
        assert!(matches!(
            parse_scaled_1e8("12.34.56"),
            Err(ParseFixedError::InvalidFormat(_))
        ));
        assert!(matches!(
            parse_scaled_1e8("1e5"),
            Err(ParseFixedError::InvalidFormat(_))
        ));
    }

    #[test]
    fn formats_roundtrip_exactly() {
        assert_eq!(format_scaled_1e8(4_795_720_000_000), "47957.20000000");
        assert_eq!(format_scaled_1e8(1_000), "0.00001000");
        assert_eq!(format_scaled_1e8(-1_000_000), "-0.01000000");
    }

    #[test]
    fn converts_ms_and_post_2025_microseconds_to_utc() {
        // Pre-2025 ms: 2024-12-31T23:59:59.123Z
        let ms_dt = parse_binance_ts_utc(1_735_689_599_123).unwrap();
        assert_eq!(ms_dt.year(), 2024);
        assert_eq!(ms_dt.timestamp_subsec_millis(), 123);

        // Post-2025 us (from Binance docs README example): 2025-01-01T00:00:00.010866Z
        let us_dt = parse_binance_ts_utc(1_735_689_600_010_866).unwrap();
        assert_eq!(us_dt.year(), 2025);
        assert_eq!(us_dt.month(), 1);
        assert_eq!(us_dt.day(), 1);
        assert_eq!(us_dt.timestamp_subsec_micros(), 10_866);

        // Real 2026-12-10 sample timestamp observed from BTCUSDT-aggTrades-2026-12-10.csv
        let sample = parse_binance_ts_utc(1_796_860_800_250_145).unwrap();
        assert_eq!(sample.year(), 2026);
        assert_eq!(sample.month(), 12);
        assert_eq!(sample.day(), 10);
    }
}
