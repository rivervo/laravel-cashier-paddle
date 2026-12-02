//! The `Billable` trait for the application's own models.

use std::future::Future;

use laravel::db::{Builder, Value as DbValue};
use laravel::http::Method;
use laravel::model::Model;
use laravel::time::Timestamp;
use serde_json::{Map, Value, json};

use crate::cashier::{Cashier, replace_recursive};
use crate::checkout::Checkout;
use crate::config;
use crate::error::CashierError;
use crate::items::IntoItems;
use crate::models::{Customer, Subscription, Transaction};
use crate::price_preview::PricePreview;
use crate::subscription_builder::SubscriptionBuilder;

/// A model that can be billed through Paddle, such as the application's `User`: the `Billable`
/// trait of Cashier Paddle.
///
/// Implement it for a model with an integer key:
///
/// ```ignore
/// use laravel_cashier_paddle::Billable;
///
/// impl Billable for User {}
/// ```
///
/// Cashier stores the model's morph name (such as `user`) and key in the `billable_type` and
/// `billable_id` columns of its tables. Register each billable model with the service provider so
/// webhooks can find it: `CashierServiceProvider::new().billable::<User>()`.
pub trait Billable: Model<Key = i64> {
    /// The name to give the model's Paddle customer. Defaults to the model's `name` column.
    fn paddle_name(&self) -> Option<String> {
        text_column(self, "name")
    }

    /// The email address to give the model's Paddle customer. Defaults to the model's `email`
    /// column.
    fn paddle_email(&self) -> Option<String> {
        text_column(self, "email")
    }

    /// Returns the model's Paddle customer, if it has one.
    fn customer(&self) -> impl Future<Output = laravel::Result<Option<Customer>>> + Send {
        async move {
            Customer::query()
                .filter(Customer::billable_type.eq(billable_type::<Self>()) & Customer::billable_id.eq(key(self)))
                .first()
                .await
        }
    }

    /// Creates a Paddle customer for the model, or returns the one it already has.
    fn create_as_customer(&self) -> impl Future<Output = laravel::Result<Customer>> + Send {
        self.create_as_customer_with(json!({}))
    }

    /// Creates a Paddle customer for the model with `options`, such as `{"name": ".."}`, or returns
    /// the one it already has.
    ///
    /// A `trial_ends_at` option starts a "generic" trial: Cashier stores it on the customer rather
    /// than sending it to Paddle.
    fn create_as_customer_with(&self, options: Value) -> impl Future<Output = laravel::Result<Customer>> + Send {
        async move {
            if let Some(customer) = self.customer().await? {
                return Ok(customer);
            }

            let mut options = match options {
                Value::Object(options) => options,
                Value::Null => Map::new(),
                _ => {
                    return Err(CashierError::invalid_argument(
                        "The customer options must be an object.",
                    ));
                }
            };

            if !options.contains_key("name")
                && let Some(name) = self.paddle_name().filter(|name| !name.is_empty())
            {
                options.insert("name".into(), Value::String(name));
            }

            if !options.contains_key("email")
                && let Some(email) = self.paddle_email().filter(|email| !email.is_empty())
            {
                options.insert("email".into(), Value::String(email));
            }

            if options.get("email").is_none_or(Value::is_null) {
                return Err(CashierError::logic(
                    "Unable to create Paddle customer without an email.",
                ));
            }

            let trial_ends_at = parse_timestamp(options.remove("trial_ends_at"))?;

            // Attempt to find the customer by email address first...
            let found = Cashier::api(
                Method::GET,
                "customers",
                Some(json!({ "status": "active,archived", "email": options["email"] })),
            )
            .await?["data"][0]
                .clone();

            // If we can't find the customer by email, we'll create them on Paddle...
            let response = if found.is_null() {
                Cashier::api(Method::POST, "customers", Some(Value::Object(options))).await?["data"].clone()
            } else {
                found
            };

            let paddle_id = response["id"].as_str().unwrap_or_default().to_owned();

            if Customer::query()
                .filter(Customer::paddle_id.eq(&paddle_id))
                .exists()
                .await?
            {
                return Err(CashierError::logic(format!(
                    "The Paddle customer [{paddle_id}] already exists in the database."
                )));
            }

            Customer::create()
                .billable_type(billable_type::<Self>())
                .billable_id(key(self))
                .paddle_id(paddle_id)
                .name(response["name"].as_str().unwrap_or_default())
                .email(response["email"].as_str().unwrap_or_default())
                .trial_ends_at(trial_ends_at)
                .await
        }
    }

    /// Previews the prices of `items` for the model's customer, with `options` merged into the
    /// request.
    fn preview_prices(
        &self,
        items: impl IntoItems + Send,
        options: Value,
    ) -> impl Future<Output = laravel::Result<Vec<PricePreview>>> + Send {
        async move {
            let mut options = match options {
                Value::Object(options) => options,
                _ => Map::new(),
            };

            if let Some(customer) = self.customer().await? {
                options.insert("customer_id".into(), Value::String(customer.paddle_id));
            }

            Cashier::preview_prices(items, Value::Object(options)).await
        }
    }

    /// Starts a query of the model's subscriptions, newest first, with their items.
    fn subscriptions(&self) -> Builder<Subscription> {
        Subscription::query()
            .filter(Subscription::billable_type.eq(billable_type::<Self>()) & Subscription::billable_id.eq(key(self)))
            .with(Subscription::items)
            .order_by(Subscription::created_at.desc())
    }

    /// Returns the model's newest subscription of `type_`, such as `default`, with its items.
    fn subscription(&self, type_: &str) -> impl Future<Output = laravel::Result<Option<Subscription>>> + Send {
        let query = self.subscriptions().filter(Subscription::r#type.eq(type_));

        async move { query.first().await }
    }

    /// Determines whether the model is on a trial: a "generic" trial, or a trial of its `default`
    /// subscription. Cashier Paddle's `onTrial()` without arguments.
    fn on_trial(&self) -> impl Future<Output = laravel::Result<bool>> + Send {
        async move {
            if self.on_generic_trial().await? {
                return Ok(true);
            }

            self.on_trial_for(Subscription::DEFAULT_TYPE, None).await
        }
    }

    /// Determines whether the model's subscription of `type_` is on trial, and when `price` is
    /// given, whether the subscription has that price.
    fn on_trial_for(&self, type_: &str, price: Option<&str>) -> impl Future<Output = laravel::Result<bool>> + Send {
        let subscription = self.subscription(type_);
        let price = price.map(str::to_owned);

        async move {
            Ok(match subscription.await? {
                Some(subscription) if subscription.on_trial() => {
                    price.is_none_or(|price| subscription.has_price(&price))
                }
                _ => false,
            })
        }
    }

    /// Determines whether the model's trial has ended: its "generic" trial, or the trial of its
    /// `default` subscription. Cashier Paddle's `hasExpiredTrial()` without arguments.
    fn has_expired_trial(&self) -> impl Future<Output = laravel::Result<bool>> + Send {
        async move {
            if self.has_expired_generic_trial().await? {
                return Ok(true);
            }

            self.has_expired_trial_for(Subscription::DEFAULT_TYPE, None).await
        }
    }

    /// Determines whether the trial of the model's subscription of `type_` has ended, and when
    /// `price` is given, whether the subscription has that price.
    fn has_expired_trial_for(
        &self,
        type_: &str,
        price: Option<&str>,
    ) -> impl Future<Output = laravel::Result<bool>> + Send {
        let subscription = self.subscription(type_);
        let price = price.map(str::to_owned);

        async move {
            Ok(match subscription.await? {
                Some(subscription) if subscription.has_expired_trial() => {
                    price.is_none_or(|price| subscription.has_price(&price))
                }
                _ => false,
            })
        }
    }

    /// Determines whether the model is on a "generic" trial, which its customer holds.
    fn on_generic_trial(&self) -> impl Future<Output = laravel::Result<bool>> + Send {
        async move {
            Ok(self
                .customer()
                .await?
                .is_some_and(|customer| customer.on_generic_trial()))
        }
    }

    /// Determines whether the model's "generic" trial has expired.
    fn has_expired_generic_trial(&self) -> impl Future<Output = laravel::Result<bool>> + Send {
        async move {
            Ok(self
                .customer()
                .await?
                .is_some_and(|customer| customer.has_expired_generic_trial()))
        }
    }

    /// Returns when the model's trial ends: its "generic" trial when it's on one, or else the
    /// trial of its `default` subscription. Cashier Paddle's `trialEndsAt()` without arguments.
    fn trial_ends_at(&self) -> impl Future<Output = laravel::Result<Option<Timestamp>>> + Send {
        async move {
            let Some(customer) = self.customer().await? else {
                return Ok(None);
            };

            if customer.on_generic_trial() {
                return Ok(customer.trial_ends_at);
            }

            trial_ends_at_of(self, &customer, Subscription::DEFAULT_TYPE).await
        }
    }

    /// Returns when the trial of the model's subscription of `type_` ends, or else when its
    /// "generic" trial ends.
    fn trial_ends_at_for(&self, type_: &str) -> impl Future<Output = laravel::Result<Option<Timestamp>>> + Send {
        let type_ = type_.to_owned();

        async move {
            let Some(customer) = self.customer().await? else {
                return Ok(None);
            };

            trial_ends_at_of(self, &customer, &type_).await
        }
    }

    /// Determines whether the model's subscription of `type_` is valid: active, on trial, or
    /// within its grace period.
    fn subscribed(&self, type_: &str) -> impl Future<Output = laravel::Result<bool>> + Send {
        self.subscribed_with_price(type_, None)
    }

    /// Determines whether the model's subscription of `type_` is valid and, when `price` is given,
    /// has that price. Cashier Paddle's `subscribed($type, $price)`.
    fn subscribed_with_price(
        &self,
        type_: &str,
        price: Option<&str>,
    ) -> impl Future<Output = laravel::Result<bool>> + Send {
        let subscription = self.subscription(type_);
        let price = price.map(str::to_owned);

        async move {
            Ok(match subscription.await? {
                Some(subscription) if subscription.valid() => price.is_none_or(|price| subscription.has_price(&price)),
                _ => false,
            })
        }
    }

    /// Determines whether the model's subscription of `type_` is valid and has one of `products`.
    fn subscribed_to_product<P: AsRef<str>>(
        &self,
        products: impl IntoIterator<Item = P>,
        type_: &str,
    ) -> impl Future<Output = laravel::Result<bool>> + Send {
        let subscription = self.subscription(type_);
        let products: Vec<String> = products
            .into_iter()
            .map(|product| product.as_ref().to_owned())
            .collect();

        async move {
            Ok(match subscription.await? {
                Some(subscription) if subscription.valid() => {
                    products.iter().any(|product| subscription.has_product(product))
                }
                _ => false,
            })
        }
    }

    /// Determines whether the model's subscription of `type_` is valid and has one of `prices`.
    fn subscribed_to_price<P: AsRef<str>>(
        &self,
        prices: impl IntoIterator<Item = P>,
        type_: &str,
    ) -> impl Future<Output = laravel::Result<bool>> + Send {
        let subscription = self.subscription(type_);
        let prices: Vec<String> = prices.into_iter().map(|price| price.as_ref().to_owned()).collect();

        async move {
            Ok(match subscription.await? {
                Some(subscription) if subscription.valid() => prices.iter().any(|price| subscription.has_price(price)),
                _ => false,
            })
        }
    }

    /// Determines whether any of the model's valid subscriptions has `product`.
    fn on_product(&self, product: &str) -> impl Future<Output = laravel::Result<bool>> + Send {
        let subscriptions = self.subscriptions();
        let product = product.to_owned();

        async move {
            Ok(subscriptions
                .get()
                .await?
                .iter()
                .any(|subscription| subscription.valid() && subscription.has_product(&product)))
        }
    }

    /// Determines whether any of the model's valid subscriptions has `price`.
    fn on_price(&self, price: &str) -> impl Future<Output = laravel::Result<bool>> + Send {
        let subscriptions = self.subscriptions();
        let price = price.to_owned();

        async move {
            Ok(subscriptions
                .get()
                .await?
                .iter()
                .any(|subscription| subscription.valid() && subscription.has_price(&price)))
        }
    }

    /// Starts a query of the model's transactions, most recently billed first.
    fn transactions(&self) -> Builder<Transaction> {
        Transaction::query()
            .filter(Transaction::billable_type.eq(billable_type::<Self>()) & Transaction::billable_id.eq(key(self)))
            .order_by(Transaction::billed_at.desc())
    }

    /// Returns a checkout for `prices`, creating the model's Paddle customer first when it has
    /// none. A price ID alone has a quantity of 1; pass `(price_id, quantity)` for another.
    fn checkout(&self, prices: impl IntoItems + Send) -> impl Future<Output = laravel::Result<Checkout>> + Send {
        async move {
            let customer = self.create_as_customer().await?;

            Ok(Checkout::customer(customer, prices))
        }
    }

    /// Returns a checkout that subscribes the model to `prices`, as a subscription of `type_`.
    fn subscribe(
        &self,
        prices: impl IntoItems + Send,
        type_: &str,
    ) -> impl Future<Output = laravel::Result<Checkout>> + Send {
        let type_ = type_.to_owned();

        async move {
            self.checkout(prices)
                .await?
                .custom_data(json!({ "subscription_type": type_ }))
        }
    }

    /// Starts a subscription to a new, non-catalog product of `amount` (in the currency's smallest
    /// unit), named `name`, as a subscription of `type_`.
    fn new_subscription(&self, amount: i64, name: &str, type_: &str) -> SubscriptionBuilder<'_, Self> {
        SubscriptionBuilder::new(self, amount, name, type_)
    }

    /// Creates a transaction for a one-off charge of `amount` (in the currency's smallest unit),
    /// named `name`, and returns its checkout. `options` replaces parts of the item Cashier sends,
    /// recursively.
    fn charge(
        &self,
        amount: i64,
        name: &str,
        options: Value,
    ) -> impl Future<Output = laravel::Result<Checkout>> + Send {
        let item = json!({
            "price": {
                "description": format!("{name} Custom Price"),
                "unit_price": {
                    "amount": amount.to_string(),
                    "currency_code": config::current().currency,
                },
                "product": {
                    "name": name,
                    "tax_category": "standard",
                },
            },
            "quantity": 1,
        });

        let item = if options.is_null() {
            item
        } else {
            replace_recursive(item, options)
        };

        self.charge_many(vec![item])
    }

    /// Creates a transaction for one-off charges of `items` and returns its checkout.
    fn charge_many(&self, items: Vec<Value>) -> impl Future<Output = laravel::Result<Checkout>> + Send {
        async move {
            let customer = self.create_as_customer().await?;

            let transaction =
                Cashier::api(Method::POST, "transactions", Some(json!({ "items": items }))).await?["data"].clone();

            Ok(Checkout::transaction(transaction, Some(customer)))
        }
    }
}

/// Returns the morph name Cashier stores in `billable_type` for `B`, such as `user`.
pub fn billable_type<B: Model>() -> &'static str {
    B::META.morph
}

/// Returns the key of `billable`.
pub(crate) fn key<B: Model<Key = i64>>(billable: &B) -> i64 {
    *B::META.key.get(billable)
}

/// Finds the billable model of type `B` whose key is `id`.
pub(crate) async fn find_billable<B: Billable>(id: i64) -> laravel::Result<Option<B>> {
    laravel::model::__query::<B>().find(id).await
}

/// Returns when the trial of `billable`'s subscription of `type_` ends, or else `customer`'s.
async fn trial_ends_at_of<B: Billable>(
    billable: &B,
    customer: &Customer,
    type_: &str,
) -> laravel::Result<Option<Timestamp>> {
    Ok(match billable.subscription(type_).await? {
        Some(subscription) => subscription.trial_ends_at,
        None => customer.trial_ends_at,
    })
}

/// Reads the text column `name` of `model`, if the model has such a column.
fn text_column<M: Model>(model: &M, name: &str) -> Option<String> {
    let field = M::META.columns.iter().find(|field| field.name == name)?;

    match (field.value)(model) {
        DbValue::Text(text) => text.map(|text| text.into_owned()),
        _ => None,
    }
}

/// Parses an optional timestamp option, such as `trial_ends_at`.
pub(crate) fn parse_timestamp(value: Option<Value>) -> laravel::Result<Option<Timestamp>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(crate::time::parse(&text)?)),
        Some(other) => Err(CashierError::invalid_argument(format!(
            "The timestamp {other} must be an RFC 3339 string."
        ))),
    }
}
