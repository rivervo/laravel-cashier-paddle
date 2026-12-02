//! A line item of a price preview.

use serde::Serialize;
use serde_json::Value;

use crate::cashier::parse_amount;
use crate::price::Price;

/// A line item from Paddle's pricing preview, as `Cashier::preview_prices` returns.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(transparent)]
pub struct PricePreview {
    item: Value,
}

impl PricePreview {
    /// Wraps a line item from Paddle's pricing preview.
    pub fn new(item: Value) -> Self {
        Self { item }
    }

    /// Returns the price the line item is for.
    pub fn price(&self) -> Price {
        Price::new(self.item["price"].clone())
    }

    /// Returns the formatted total, such as `$12.99`, as Paddle formats it.
    pub fn total(&self) -> &str {
        self.item["formatted_totals"]["total"].as_str().unwrap_or_default()
    }

    /// Returns the total in the currency's smallest unit.
    pub fn raw_total(&self) -> &str {
        self.item["totals"]["total"].as_str().unwrap_or_default()
    }

    /// Returns the formatted subtotal.
    pub fn subtotal(&self) -> &str {
        self.item["formatted_totals"]["subtotal"].as_str().unwrap_or_default()
    }

    /// Returns the subtotal in the currency's smallest unit.
    pub fn raw_subtotal(&self) -> &str {
        self.item["totals"]["subtotal"].as_str().unwrap_or_default()
    }

    /// Returns the formatted tax.
    pub fn tax(&self) -> &str {
        self.item["formatted_totals"]["tax"].as_str().unwrap_or_default()
    }

    /// Determines whether the line item has tax.
    pub fn has_tax(&self) -> bool {
        parse_amount(self.raw_tax()) > 0
    }

    /// Returns the tax in the currency's smallest unit.
    pub fn raw_tax(&self) -> &str {
        self.item["totals"]["tax"].as_str().unwrap_or_default()
    }

    /// Returns the currency code of the price.
    pub fn currency(&self) -> String {
        self.price().currency().to_owned()
    }

    /// Returns a field of Paddle's line item, such as `get("quantity")`.
    pub fn get(&self, key: &str) -> &Value {
        &self.item[key]
    }

    /// Returns Paddle's line item.
    pub fn as_value(&self) -> &Value {
        &self.item
    }
}
