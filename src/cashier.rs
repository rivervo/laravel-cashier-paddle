//! The `Cashier` entry point: Paddle API calls and helpers shared by the rest of the package.

use std::sync::{Arc, RwLock};

use laravel::http::Method;
use laravel::http::client;
use serde_json::{Map, Value};

use crate::billable::Billable;
use crate::config::{self, CashierConfig};
use crate::error::{CashierError, PaddleError};
use crate::items::IntoItems;
use crate::models::Customer;
use crate::money::{self, FormatOptions};
use crate::price_preview::PricePreview;

/// A custom currency formatter, as `Cashier::formatCurrencyUsing` takes: it receives the amount in
/// the currency's smallest unit, the currency code, the locale, and the formatting options.
pub type CurrencyFormatter = dyn Fn(i64, &str, Option<&str>, &FormatOptions) -> String + Send + Sync;

static FORMAT_CURRENCY_USING: RwLock<Option<Arc<CurrencyFormatter>>> = RwLock::new(None);

/// Cashier's helpers: the Paddle API client, price previews, and money formatting.
pub struct Cashier;

impl Cashier {
    /// The version of the package, sent in the `User-Agent` of each API call.
    pub const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    /// Previews the prices of `items`, with `options` merged into the request, such as
    /// `{"address": {"country_code": "BE"}}` or `{"customer_ip_address": ".."}`.
    pub async fn preview_prices(items: impl IntoItems, options: Value) -> laravel::Result<Vec<PricePreview>> {
        let mut payload = Map::new();
        payload.insert("items".into(), Value::Array(items.normalize("price_id")));
        merge(&mut payload, options);

        let response = Self::api(Method::POST, "pricing-preview", Some(Value::Object(payload))).await?;

        Ok(response["data"]["details"]["line_items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| PricePreview::new(item.clone()))
            .collect())
    }

    /// Finds the billable model of type `B` whose customer has the Paddle customer ID
    /// `customer_id`.
    pub async fn find_billable<B: Billable>(customer_id: &str) -> laravel::Result<Option<B>> {
        match Customer::first_where(Customer::paddle_id.eq(customer_id)).await? {
            Some(customer) => customer.billable::<B>().await,
            None => Ok(None),
        }
    }

    /// Returns the URL Paddle should send webhooks to: `CASHIER_WEBHOOK` when it's set, or the URL
    /// of Cashier's webhook route.
    pub fn webhook_url() -> laravel::Result<String> {
        match config::current().webhook {
            Some(url) => Ok(url),
            None => laravel::url::route(crate::webhook::handle_webhook, ()),
        }
    }

    /// Performs a Paddle API call and returns the decoded JSON response.
    ///
    /// A `GET` request sends `payload` as its query string; other methods send it as a JSON body.
    /// A response holding an `error` object fails with a [`PaddleError`].
    pub async fn api(method: Method, uri: &str, payload: Option<Value>) -> laravel::Result<Value> {
        let config = config::current();

        let Some(api_key) = config.api_key.as_deref().filter(|key| !key.is_empty()) else {
            return Err(CashierError::other("Paddle API key not set."));
        };

        let url = format!("{}/{uri}", Self::api_url_for(&config));

        let mut request = match method {
            Method::GET => client::get(&url),
            Method::POST => client::post(&url),
            Method::PUT => client::put(&url),
            Method::PATCH => client::patch(&url),
            Method::DELETE => client::delete(&url),
            other => return Err(CashierError::other(format!("Unsupported HTTP method {other}."))),
        };

        request = request
            .token(api_key)
            .header("user-agent", format!("Laravel\\Paddle/{}", Self::VERSION))
            .header("paddle-version", "1");

        if let Some(payload) = payload {
            request = if method == Method::GET {
                request.query(payload)
            } else {
                request.json(payload)
            };
        }

        let response = request.await?;
        let body: Value = response.json()?;

        if let Some(error) = body.get("error").filter(|error| !error.is_null()) {
            return Err(PaddleError::new(error.clone()).into());
        }

        Ok(body)
    }

    /// Returns the base URL of the Paddle API: the sandbox's when `PADDLE_SANDBOX` is on.
    pub fn api_url() -> String {
        Self::api_url_for(&config::current())
    }

    fn api_url_for(config: &CashierConfig) -> String {
        format!("https://{}api.paddle.com", if config.sandbox { "sandbox-" } else { "" })
    }

    /// Normalizes `items` into the list Paddle accepts, naming each price `price_key`, such as
    /// `price_id` for the API or `priceId` for Paddle.js.
    pub fn normalize_items(items: impl IntoItems, price_key: &str) -> Vec<Value> {
        items.normalize(price_key)
    }

    /// Sets a custom currency formatter that [`format_amount`](Self::format_amount) uses instead
    /// of the built-in one.
    pub fn format_currency_using(
        formatter: impl Fn(i64, &str, Option<&str>, &FormatOptions) -> String + Send + Sync + 'static,
    ) {
        *FORMAT_CURRENCY_USING.write().unwrap_or_else(|error| error.into_inner()) = Some(Arc::new(formatter));
    }

    /// Removes the custom currency formatter set with
    /// [`format_currency_using`](Self::format_currency_using).
    pub fn forget_currency_formatter() {
        *FORMAT_CURRENCY_USING.write().unwrap_or_else(|error| error.into_inner()) = None;
    }

    /// Formats `amount`, in the currency's smallest unit, as a displayable currency value, such as
    /// `$12.99`.
    ///
    /// Without a locale, the `CASHIER_CURRENCY_LOCALE` setting applies.
    pub fn format_amount(amount: i64, currency: &str, locale: Option<&str>, options: &FormatOptions) -> String {
        let formatter = FORMAT_CURRENCY_USING
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone();

        if let Some(formatter) = formatter {
            return formatter(amount, currency, locale, options);
        }

        let locale = match locale {
            Some(locale) => locale.to_owned(),
            None => config::current().currency_locale,
        };

        money::format(amount, &currency.to_uppercase(), &locale, options)
    }

    /// Determines whether `currency` has cents: every currency except `JPY` and `KRW`.
    pub fn currency_uses_cents(currency: &str) -> bool {
        !matches!(currency, "JPY" | "KRW")
    }
}

/// Merges the keys of `options`, when it's an object, into `payload`, as PHP's `array_merge` does.
pub(crate) fn merge(payload: &mut Map<String, Value>, options: Value) {
    if let Value::Object(options) = options {
        payload.extend(options);
    }
}

/// Parses a Paddle amount, which the API sends as a string of the smallest currency unit.
pub(crate) fn parse_amount(amount: &str) -> i64 {
    amount.trim().parse().unwrap_or_default()
}

/// Replaces the parts of `base` that `replacements` holds, recursively, as PHP's
/// `array_replace_recursive` does.
pub(crate) fn replace_recursive(base: Value, replacements: Value) -> Value {
    match (base, replacements) {
        (Value::Object(mut base), Value::Object(replacements)) => {
            for (key, replacement) in replacements {
                let value = match base.remove(&key) {
                    Some(value) => replace_recursive(value, replacement),
                    None => replacement,
                };
                base.insert(key, value);
            }
            Value::Object(base)
        }
        (Value::Array(mut base), Value::Array(replacements)) => {
            for (index, replacement) in replacements.into_iter().enumerate() {
                if index < base.len() {
                    let value = std::mem::take(&mut base[index]);
                    base[index] = replace_recursive(value, replacement);
                } else {
                    base.push(replacement);
                }
            }
            Value::Array(base)
        }
        (_, replacement) => replacement,
    }
}
