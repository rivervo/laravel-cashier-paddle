//! Subscriptions to non-catalog products.

use serde_json::{Value, json};

use crate::billable::Billable;
use crate::cashier::replace_recursive;
use crate::checkout::Checkout;
use crate::models::Subscription;

/// Builds a checkout that subscribes a billable model to a new, non-catalog product, as
/// `Billable::new_subscription` returns.
pub struct SubscriptionBuilder<'a, B: Billable> {
    billable: &'a B,
    amount: i64,
    name: String,
    type_: String,
    quantity: i64,
    interval: &'static str,
}

impl<'a, B: Billable> SubscriptionBuilder<'a, B> {
    /// Starts a subscription of `amount` (in the currency's smallest unit) to a product named
    /// `name`, as a subscription of `type_`.
    pub fn new(billable: &'a B, amount: i64, name: &str, type_: &str) -> Self {
        Self {
            billable,
            amount,
            name: name.to_owned(),
            type_: type_.to_owned(),
            quantity: 1,
            interval: Subscription::INTERVAL_MONTH,
        }
    }

    /// Sets the subscription's quantity.
    pub fn quantity(mut self, quantity: i64) -> Self {
        self.quantity = quantity;
        self
    }

    /// Bills the subscription every day.
    pub fn daily(mut self) -> Self {
        self.interval = Subscription::INTERVAL_DAY;
        self
    }

    /// Bills the subscription every week.
    pub fn weekly(mut self) -> Self {
        self.interval = Subscription::INTERVAL_WEEK;
        self
    }

    /// Bills the subscription every month. The default.
    pub fn monthly(mut self) -> Self {
        self.interval = Subscription::INTERVAL_MONTH;
        self
    }

    /// Bills the subscription every year.
    pub fn yearly(mut self) -> Self {
        self.interval = Subscription::INTERVAL_YEAR;
        self
    }

    /// Creates the subscription's transaction on Paddle and returns its checkout. `options`
    /// replaces parts of the item Cashier sends, recursively, and its `frequency` sets how many
    /// intervals make up a billing cycle.
    pub async fn checkout(self, options: Value) -> laravel::Result<Checkout> {
        let description = if self.interval == Subscription::INTERVAL_DAY {
            format!("{} Daily", self.name)
        } else {
            format!("{} {}ly", self.name, upper_first(self.interval))
        };

        let frequency = match &options["frequency"] {
            Value::Null => json!(1),
            frequency => frequency.clone(),
        };

        let item = json!({
            "price": {
                "description": description,
                "billing_cycle": {
                    "interval": self.interval,
                    "frequency": frequency,
                },
            },
            "quantity": self.quantity,
        });

        let item = if options.is_null() {
            item
        } else {
            replace_recursive(item, options)
        };

        self.billable
            .charge(self.amount, &self.name, item)
            .await?
            .custom_data(json!({ "subscription_type": self.type_ }))
    }
}

fn upper_first(text: &str) -> String {
    let mut characters = text.chars();

    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}
