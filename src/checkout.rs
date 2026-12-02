//! Checkouts that Paddle.js opens.

use serde::{Serialize, Serializer};
use serde_json::{Map, Value, json};

use crate::error::CashierError;
use crate::items::IntoItems;
use crate::models::Customer;

/// A Paddle checkout: the items, customer, and custom data that `Paddle.Checkout.open` takes.
///
/// [`options`](Self::options) returns the object to pass to `Paddle.Checkout.open`, and a
/// `Checkout` serializes as that object, so you may hand it straight to an Inertia page or a view.
/// [`paddle_js::button`](crate::paddle_js::button) and
/// [`paddle_js::InlineCheckout`](crate::paddle_js::InlineCheckout) render the HTML of Cashier
/// Paddle's `<x-paddle-button>` and `<x-paddle-checkout>` components.
#[derive(Debug, Clone)]
pub struct Checkout {
    customer: Option<Customer>,
    items: Vec<Value>,
    transaction: Value,
    custom: Value,
    return_to: Option<String>,
}

impl Checkout {
    fn new(customer: Option<Customer>, items: impl IntoItems, transaction: Value) -> Self {
        Self {
            customer,
            items: items.normalize("priceId"),
            transaction,
            custom: json!([]),
            return_to: None,
        }
    }

    /// Creates a checkout of `items` for a guest.
    pub fn guest(items: impl IntoItems) -> Self {
        Self::new(None, items, json!([]))
    }

    /// Creates a checkout of `items` for an existing customer.
    pub fn customer(customer: Customer, items: impl IntoItems) -> Self {
        Self::new(Some(customer), items, json!([]))
    }

    /// Creates a checkout for a transaction already created on Paddle.
    pub fn transaction(transaction: Value, customer: Option<Customer>) -> Self {
        Self::new(customer, Vec::<Value>::new(), transaction)
    }

    /// Replaces the checkout's custom data.
    ///
    /// Fails when both the checkout and `custom` set `subscription_type`, which can't be
    /// overwritten.
    pub fn custom_data(mut self, custom: Value) -> laravel::Result<Self> {
        // Make sure subscription_type doesn't get unset...
        if is_set(&self.custom["subscription_type"]) && is_set(&custom["subscription_type"]) {
            return Err(CashierError::logic("The subscription_type can not be overwritten."));
        }

        self.custom = custom;

        Ok(self)
    }

    /// Sets the URL the customer returns to after a successful checkout.
    pub fn return_to(mut self, return_to: impl Into<String>) -> Self {
        self.return_to = Some(return_to.into());
        self
    }

    /// Returns the options for `Paddle.Checkout.open`.
    pub fn options(&self) -> Value {
        let mut settings = Map::new();
        settings.insert("displayMode".into(), json!("inline"));
        settings.insert(
            "frameStyle".into(),
            json!("width: 100%; background-color: transparent; border: none;"),
        );
        if let Some(return_to) = &self.return_to {
            settings.insert("successUrl".into(), json!(return_to));
        }
        settings.insert("allowLogout".into(), json!(false));

        let mut options = Map::new();
        options.insert("settings".into(), Value::Object(settings));
        options.insert("items".into(), Value::Array(self.items.clone()));

        if let Some(customer) = &self.customer {
            options.insert("customer".into(), json!({ "id": customer.paddle_id }));
        }

        if is_filled(&self.custom) {
            options.insert("customData".into(), self.custom.clone());
        }

        Value::Object(options)
    }

    /// Returns the checkout's customer.
    pub fn get_customer(&self) -> Option<&Customer> {
        self.customer.as_ref()
    }

    /// Returns the checkout's items, as Paddle.js takes them.
    pub fn get_items(&self) -> &[Value] {
        &self.items
    }

    /// Returns Paddle's transaction, or an empty array for a checkout of items.
    pub fn get_transaction(&self) -> &Value {
        &self.transaction
    }

    /// Returns the checkout's custom data.
    pub fn get_custom_data(&self) -> &Value {
        &self.custom
    }

    /// Returns the URL the customer returns to after a successful checkout.
    pub fn get_return_url(&self) -> Option<&str> {
        self.return_to.as_deref()
    }
}

/// Serializes as [`options`](Checkout::options).
impl Serialize for Checkout {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.options().serialize(serializer)
    }
}

/// Whether PHP's `isset` holds for `value`.
fn is_set(value: &Value) -> bool {
    !value.is_null()
}

/// Whether PHP considers `value` truthy, as an `if ($value)` on an array does.
pub(crate) fn is_filled(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Array(values) => !values.is_empty(),
        Value::Object(values) => !values.is_empty(),
        Value::String(text) => !text.is_empty() && text != "0",
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
    }
}
