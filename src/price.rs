//! A Paddle price.

use serde::Serialize;
use serde_json::Value;

use crate::cashier::{Cashier, parse_amount};
use crate::money::FormatOptions;

/// A price from the Paddle API, such as the price of a [`PricePreview`](crate::PricePreview).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Price {
    price: Value,
}

impl Price {
    /// Wraps a price object from the Paddle API.
    pub fn new(price: Value) -> Self {
        Self { price }
    }

    /// Returns the formatted unit price, such as `$12.99`.
    pub fn amount(&self) -> String {
        Cashier::format_amount(
            parse_amount(self.raw_amount()),
            self.currency(),
            None,
            &FormatOptions::default(),
        )
    }

    /// Returns the unit price in the currency's smallest unit, as Paddle sends it.
    pub fn raw_amount(&self) -> &str {
        self.price["unit_price"]["amount"].as_str().unwrap_or_default()
    }

    /// Returns the billing interval, such as `month`, or `None` for a one-time price.
    pub fn interval(&self) -> Option<&str> {
        self.price["billing_cycle"]["interval"].as_str()
    }

    /// Returns how many intervals make up a billing cycle, or `None` for a one-time price.
    pub fn frequency(&self) -> Option<i64> {
        self.price["billing_cycle"]["frequency"].as_i64()
    }

    /// Returns the currency code, such as `USD`.
    pub fn currency(&self) -> &str {
        self.price["unit_price"]["currency_code"].as_str().unwrap_or_default()
    }

    /// Returns a field of Paddle's price object, such as `get("id")`.
    pub fn get(&self, key: &str) -> &Value {
        &self.price[key]
    }

    /// Returns Paddle's price object.
    pub fn as_value(&self) -> &Value {
        &self.price
    }
}
