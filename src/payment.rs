//! A payment of a subscription.

use serde::ser::{Serialize, SerializeStruct, Serializer};

use laravel::time::Timestamp;

use crate::cashier::{Cashier, parse_amount};
use crate::money::FormatOptions;

/// A past or upcoming payment of a subscription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payment {
    /// The amount in the currency's smallest unit, as Paddle sends it.
    pub amount: String,
    /// The currency code, such as `USD`.
    pub currency: String,
    /// When the payment was or will be made.
    pub date: Timestamp,
}

impl Payment {
    /// Creates a payment.
    pub fn new(amount: impl Into<String>, currency: impl Into<String>, date: Timestamp) -> Self {
        Self {
            amount: amount.into(),
            currency: currency.into(),
            date,
        }
    }

    /// Returns the formatted amount, such as `$12.99`.
    pub fn amount(&self) -> String {
        Cashier::format_amount(
            parse_amount(&self.amount),
            &self.currency,
            None,
            &FormatOptions::default(),
        )
    }

    /// Returns the amount in the currency's smallest unit.
    pub fn raw_amount(&self) -> &str {
        &self.amount
    }

    /// Returns the currency code.
    pub fn currency(&self) -> &str {
        &self.currency
    }

    /// Returns when the payment was or will be made.
    pub fn date(&self) -> Timestamp {
        self.date
    }
}

/// Serializes as Cashier Paddle's `toArray`: the formatted amount, the currency, and the date.
impl Serialize for Payment {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut payment = serializer.serialize_struct("Payment", 3)?;
        payment.serialize_field("amount", &self.amount())?;
        payment.serialize_field("currency", &self.currency)?;
        payment.serialize_field("date", &self.date)?;
        payment.end()
    }
}
