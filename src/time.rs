//! Reading and writing the timestamps Paddle sends and accepts.

use laravel::time::{Timestamp, civil};
use serde_json::Value;

use crate::error::CashierError;

/// Parses a timestamp Paddle sent, such as `2024-04-12T10:18:47.635628Z`.
///
/// A date and time without an offset, such as `2024-04-12 10:18:47`, is read as UTC, as
/// `Carbon::parse($time, 'UTC')` does in Cashier Paddle.
pub(crate) fn parse(text: &str) -> laravel::Result<Timestamp> {
    if let Ok(timestamp) = text.parse::<Timestamp>() {
        return Ok(timestamp);
    }

    text.parse::<civil::DateTime>()
        .and_then(|time| time.in_tz("UTC"))
        .map(|time| time.timestamp())
        .map_err(|error| CashierError::invalid_argument(format!("The timestamp `{text}` can't be parsed: {error}")))
}

/// Parses the timestamp `value` holds, or returns `None` when it's missing or `null`.
pub(crate) fn parse_optional(value: &Value) -> laravel::Result<Option<Timestamp>> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) => parse(text).map(Some),
        other => Err(CashierError::invalid_argument(format!(
            "The timestamp {other} can't be parsed."
        ))),
    }
}

/// Parses the timestamp `value` holds, or returns the current time when it's missing or `null`,
/// as `Carbon::parse(null)` does in Cashier Paddle.
pub(crate) fn parse_or_now(value: &Value) -> laravel::Result<Timestamp> {
    Ok(parse_optional(value)?.unwrap_or_else(|| laravel::now().timestamp()))
}

/// Formats `time` as Paddle's API expects, as PHP's `DateTimeInterface::RFC3339` format does,
/// such as `2026-12-02T10:00:00+00:00`.
pub(crate) fn format(time: Timestamp) -> String {
    time.strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}
