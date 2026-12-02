use laravel::http::{Method, Redirect};
use laravel::model::model;
use laravel::time::Timestamp;
use serde_json::{Map, Value, json};

use crate::billable::{Billable, billable_type, find_billable};
use crate::cashier::{Cashier, parse_amount};
use crate::error::CashierError;
use crate::models::Subscription;
use crate::money::FormatOptions;

/// A completed Paddle transaction of one of the application's billable models.
#[model]
pub struct Transaction {
    pub id: i64,
    /// The morph name of the billable model, such as `user`.
    pub billable_type: String,
    pub billable_id: i64,
    pub paddle_id: String,
    pub paddle_subscription_id: Option<String>,
    pub invoice_number: Option<String>,
    pub status: String,
    /// The total in the currency's smallest unit, as Paddle sends it.
    pub total: String,
    /// The tax in the currency's smallest unit, as Paddle sends it.
    pub tax: String,
    pub currency: String,
    pub billed_at: Timestamp,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl Transaction {
    pub const STATUS_DRAFT: &'static str = "draft";
    pub const STATUS_READY: &'static str = "ready";
    pub const STATUS_BILLED: &'static str = "billed";
    pub const STATUS_PAID: &'static str = "paid";
    pub const STATUS_COMPLETED: &'static str = "completed";
    pub const STATUS_CANCELED: &'static str = "canceled";
    pub const STATUS_PAST_DUE: &'static str = "past_due";

    /// Loads the billable model this transaction belongs to.
    pub async fn billable<B: Billable>(&self) -> laravel::Result<Option<B>> {
        if self.billable_type != billable_type::<B>() {
            return Ok(None);
        }

        find_billable::<B>(self.billable_id).await
    }

    /// Loads the subscription this transaction belongs to, if any.
    pub async fn subscription(&self) -> laravel::Result<Option<Subscription>> {
        let Some(paddle_subscription_id) = &self.paddle_subscription_id else {
            return Ok(None);
        };

        Subscription::query()
            .filter(Subscription::paddle_id.eq(paddle_subscription_id))
            .with(Subscription::items)
            .first()
            .await
    }

    /// Returns the formatted total, such as `$12.99`: Cashier Paddle's `total()`.
    pub fn formatted_total(&self) -> String {
        Cashier::format_amount(
            parse_amount(&self.total),
            &self.currency,
            None,
            &FormatOptions::default(),
        )
    }

    /// Returns the formatted tax: Cashier Paddle's `tax()`.
    pub fn formatted_tax(&self) -> String {
        Cashier::format_amount(parse_amount(&self.tax), &self.currency, None, &FormatOptions::default())
    }

    /// Returns the URL to download the invoice PDF, or `None` when the transaction has no invoice.
    pub async fn invoice_pdf(&self) -> laravel::Result<Option<String>> {
        if self.invoice_number.as_deref().is_none_or(str::is_empty) {
            return Ok(None);
        }

        let response = Cashier::api(Method::GET, &format!("transactions/{}/invoice", self.paddle_id), None).await?;

        Ok(response["data"]["url"].as_str().map(str::to_owned))
    }

    /// Redirects to the invoice PDF.
    pub async fn redirect_to_invoice_pdf(&self) -> laravel::Result<Redirect> {
        match self.invoice_pdf().await? {
            Some(url) => Ok(Redirect::to(&url)),
            None => Err(CashierError::logic("The transaction does not have an invoice PDF.")),
        }
    }

    /// Refunds the transaction: every line item, or only the line items of `prices`, partially
    /// when a price has an amount. Returns Paddle's adjustment.
    pub async fn refund(&self, reason: &str, prices: impl IntoAdjustments) -> laravel::Result<Value> {
        self.adjust("refund", reason, prices).await
    }

    /// Credits the transaction, as [`refund`](Self::refund) does. Returns Paddle's adjustment.
    pub async fn credit(&self, reason: &str, prices: impl IntoAdjustments) -> laravel::Result<Value> {
        self.adjust("credit", reason, prices).await
    }

    /// Creates an adjustment of `action` (`refund` or `credit`) for the transaction. Returns
    /// Paddle's adjustment.
    pub async fn adjust(&self, action: &str, reason: &str, prices: impl IntoAdjustments) -> laravel::Result<Value> {
        if self.status != Self::STATUS_BILLED && self.status != Self::STATUS_COMPLETED {
            return Err(CashierError::logic(
                "Only \"billed\" or \"completed\" transactions can be adjusted.",
            ));
        }

        let prices = prices.into_adjustments();
        let transaction = self.as_paddle_transaction().await?;

        let items: Vec<Value> = transaction["details"]["line_items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|line_item| {
                let price_id = line_item["price_id"].as_str().unwrap_or_default();

                // If no specific prices were given, we'll refund the entire transaction...
                let amount = if prices.is_empty() {
                    None
                } else {
                    prices
                        .iter()
                        .find(|adjustment| adjustment.price_id == price_id)?
                        .amount
                        .clone()
                };

                let mut item = Map::new();
                item.insert("item_id".into(), line_item["id"].clone());

                // If a specific amount was given to refund for this price, we'll use that...
                match amount {
                    Some(amount) => {
                        item.insert("type".into(), json!("partial"));
                        item.insert("amount".into(), Value::String(amount));
                    }
                    None => {
                        item.insert("type".into(), json!("full"));
                    }
                }

                Some(Value::Object(item))
            })
            .collect();

        if items.is_empty() {
            let prices = prices
                .iter()
                .map(|adjustment| adjustment.price_id.as_str())
                .collect::<Vec<_>>()
                .join(", ");

            return Err(CashierError::other(format!(
                "Cannot find line items with price ID's `{prices}` for transaction `{}`.",
                self.paddle_id
            )));
        }

        Ok(Cashier::api(
            Method::POST,
            "adjustments",
            Some(json!({
                "action": action,
                "transaction_id": self.paddle_id,
                "reason": reason,
                "items": items,
            })),
        )
        .await?["data"]
            .clone())
    }

    /// Returns Paddle's transaction.
    pub async fn as_paddle_transaction(&self) -> laravel::Result<Value> {
        Ok(Cashier::api(Method::GET, &format!("transactions/{}", self.paddle_id), None).await?["data"].clone())
    }
}

/// A price to refund or credit: in full, or `amount` of it (in the currency's smallest unit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adjustment {
    /// The price whose line item to adjust.
    pub price_id: String,
    /// The amount to adjust, or `None` for the full line item.
    pub amount: Option<String>,
}

impl Adjustment {
    /// Adjusts the full line item of `price_id`.
    pub fn full(price_id: impl Into<String>) -> Self {
        Self {
            price_id: price_id.into(),
            amount: None,
        }
    }

    /// Adjusts `amount` of the line item of `price_id`.
    pub fn partial(price_id: impl Into<String>, amount: impl ToString) -> Self {
        Self {
            price_id: price_id.into(),
            amount: Some(amount.to_string()),
        }
    }
}

/// The prices that `Transaction::refund` and `Transaction::credit` adjust.
///
/// - `()` adjusts every line item in full.
/// - A price ID, or a list of them, adjusts those line items in full.
/// - A `(price_id, amount)` pair, or a list of them, adjusts that amount of each line item.
/// - A list of [`Adjustment`]s mixes both.
pub trait IntoAdjustments {
    /// Converts the value into its adjustments.
    fn into_adjustments(self) -> Vec<Adjustment>;
}

/// One entry of an [`IntoAdjustments`] list.
pub trait IntoAdjustment {
    /// Converts the value into its adjustment.
    fn into_adjustment(self) -> Adjustment;
}

impl IntoAdjustment for Adjustment {
    fn into_adjustment(self) -> Adjustment {
        self
    }
}

impl IntoAdjustment for &str {
    fn into_adjustment(self) -> Adjustment {
        Adjustment::full(self)
    }
}

impl IntoAdjustment for String {
    fn into_adjustment(self) -> Adjustment {
        Adjustment::full(self)
    }
}

impl<P: Into<String>, A: ToString> IntoAdjustment for (P, A) {
    fn into_adjustment(self) -> Adjustment {
        Adjustment::partial(self.0, self.1)
    }
}

impl IntoAdjustments for () {
    fn into_adjustments(self) -> Vec<Adjustment> {
        Vec::new()
    }
}

impl IntoAdjustments for &str {
    fn into_adjustments(self) -> Vec<Adjustment> {
        vec![self.into_adjustment()]
    }
}

impl IntoAdjustments for String {
    fn into_adjustments(self) -> Vec<Adjustment> {
        vec![self.into_adjustment()]
    }
}

impl IntoAdjustments for Adjustment {
    fn into_adjustments(self) -> Vec<Adjustment> {
        vec![self]
    }
}

impl<T: IntoAdjustment> IntoAdjustments for Vec<T> {
    fn into_adjustments(self) -> Vec<Adjustment> {
        self.into_iter().map(IntoAdjustment::into_adjustment).collect()
    }
}

impl<T: IntoAdjustment, const N: usize> IntoAdjustments for [T; N] {
    fn into_adjustments(self) -> Vec<Adjustment> {
        self.into_iter().map(IntoAdjustment::into_adjustment).collect()
    }
}
