//! Paddle's webhooks: the route's handler and the middleware that verifies their signatures.

use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;

use hmac::{Hmac, KeyInit, Mac};
use laravel::config::Section;
use laravel::container::Inject;
use laravel::db::{self, Values, col};
use laravel::http::{IntoResponse, Next, Request, Response, middleware};
use serde_json::Value;
use sha2::Sha256;

use crate::billable::{Billable, billable_type, key};
use crate::config::CashierConfig;
use crate::events::{
    CustomerUpdated, SubscriptionCanceled, SubscriptionCreated, SubscriptionPaused, SubscriptionUpdated,
    TransactionCompleted, TransactionUpdated, WebhookHandled, WebhookReceived,
};
use crate::models::{Customer, Subscription, SubscriptionItem, Transaction, sync_items};
use crate::paddle_js::php_int;
use crate::time;

/// The header that carries Paddle's webhook signature.
pub const SIGNATURE_HEADER: &str = "Paddle-Signature";

/// The signature scheme Paddle signs webhooks with: an HMAC-SHA256 of `{ts}:{body}`.
pub const HASH_ALGORITHM_1: &str = "h1";

/// How many seconds old a signed webhook may be.
const MAXIMUM_VARIANCE: i64 = 5;

/// `POST /paddle/webhook`: handles a webhook from Paddle.
///
/// Dispatches [`WebhookReceived`], updates Cashier's tables for the events Cashier handles, and
/// then dispatches the event's own event and [`WebhookHandled`]. Webhooks of other types get an
/// empty `200` response, so listen to [`WebhookReceived`] to handle them.
pub async fn handle_webhook(
    billables: Inject<Billables>,
    handlers: Inject<WebhookHandlers>,
    request: Request,
) -> laravel::Result<Response> {
    let content = request.content().cloned().unwrap_or_default();
    let payload: Value = serde_json::from_slice(&content)
        .map_err(|error| laravel::Error::msg(format!("The Paddle webhook isn't valid JSON: {error}")))?;

    let Some(event_type) = payload["event_type"].as_str().map(str::to_owned) else {
        return Err(laravel::Error::msg("The Paddle webhook has no `event_type`."));
    };

    WebhookReceived {
        payload: payload.clone(),
    }
    .dispatch()
    .await?;

    // As Cashier Paddle, `transaction.completed` and `transaction_completed` both name the
    // `TransactionCompleted` handler...
    let method = studly(&event_type.replace('.', " "));

    // A handler the application registered takes the place of Cashier's own, as a method of a
    // `WebhookController` subclass does in Cashier Paddle...
    if let Some(handler) = handlers.find(&method) {
        handler(payload.clone()).await?;

        WebhookHandled { payload }.dispatch().await?;

        return Ok("Webhook Handled".into_response());
    }

    match method.as_str() {
        "CustomerUpdated" => handle_customer_updated(&billables, &payload).await?,
        "TransactionCompleted" => handle_transaction_completed(&billables, &payload).await?,
        "TransactionUpdated" => handle_transaction_updated(&billables, &payload).await?,
        "SubscriptionCreated" => handle_subscription_created(&billables, &payload).await?,
        "SubscriptionUpdated" => handle_subscription_updated(&payload).await?,
        "SubscriptionPaused" => handle_subscription_paused(&payload).await?,
        "SubscriptionCanceled" => handle_subscription_canceled(&payload).await?,
        _ => return Ok(().into_response()),
    }

    WebhookHandled { payload }.dispatch().await?;

    Ok("Webhook Handled".into_response())
}

/// Converts `text` to studly case, as Laravel's `Str::studly` does: `transaction completed` becomes
/// `TransactionCompleted`.
fn studly(text: &str) -> String {
    text.replace(['-', '_'], " ")
        .split(' ')
        .map(|word| {
            let mut characters = word.chars();
            match characters.next() {
                Some(first) => first.to_uppercase().chain(characters).collect(),
                None => String::new(),
            }
        })
        .collect()
}

/// Verifies the `Paddle-Signature` header of a webhook against `PADDLE_WEBHOOK_SECRET`, and
/// rejects the request with a `403` when it doesn't match, is more than 5 seconds old or newer
/// than 5 seconds ahead, or when no secret is configured.
///
/// Cashier adds this middleware to its webhook route unless `CASHIER_WEBHOOK_VERIFY=false` and
/// no secret is set.
#[middleware]
pub async fn verify_webhook_signature(
    config: Section<CashierConfig>,
    mut request: Request,
    next: Next,
) -> laravel::Result<Response> {
    request.load_input().await?;

    let signature = request.header(SIGNATURE_HEADER).map(str::to_owned);
    let content = request.content().cloned().unwrap_or_default();
    let secret = config.webhook_secret.clone().unwrap_or_default();

    if secret.is_empty() {
        tracing::error!(target: "laravel_cashier_paddle", "Paddle webhook rejected: PADDLE_WEBHOOK_SECRET is not set.");

        return Err(laravel::abort_with(403, "Webhook secret is not configured."));
    }

    if is_invalid_signature(&content, signature.as_deref(), &secret) {
        return Err(laravel::abort_with(403, "Invalid webhook signature."));
    }

    Ok(next.run(request).await)
}

/// Determines whether `signature` fails to sign `content` with `secret`.
fn is_invalid_signature(content: &[u8], signature: Option<&str>, secret: &str) -> bool {
    let Some(signature) = signature.filter(|signature| !signature.is_empty()) else {
        return true;
    };

    let (timestamp, hashes) = parse_signature(signature);

    let now = laravel::now().timestamp().as_second();

    if MAXIMUM_VARIANCE > 0 && (now > timestamp + MAXIMUM_VARIANCE || timestamp > now + MAXIMUM_VARIANCE) {
        return true;
    }

    let mut signed = timestamp.to_string().into_bytes();
    signed.push(b':');
    signed.extend_from_slice(content);

    let hash = sign(&signed, secret);

    !hashes
        .iter()
        .any(|possible| constant_time_eq(hash.as_bytes(), possible.as_bytes()))
}

/// Parses a `Paddle-Signature` header, such as `ts=1671552777;h1=eb4d…`, into its timestamp and
/// its `h1` hashes. Other schemes are ignored.
pub fn parse_signature(header: &str) -> (i64, Vec<String>) {
    let mut timestamp = 0;
    let mut hashes = Vec::new();

    for part in header.split(';') {
        if let Some((key, value)) = part.split_once('=') {
            match key {
                "ts" => timestamp = php_int(value),
                HASH_ALGORITHM_1 => hashes.push(value.to_owned()),
                _ => {}
            }
        }
    }

    (timestamp, hashes)
}

/// Returns the `Paddle-Signature` header Paddle would send for `content`, signed with `secret` at
/// `timestamp`. Useful for testing webhooks.
pub fn signature_header(content: &str, secret: &str, timestamp: i64) -> String {
    let hash = sign(format!("{timestamp}:{content}").as_bytes(), secret);

    format!("ts={timestamp};{HASH_ALGORITHM_1}={hash}")
}

fn sign(data: &[u8], secret: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(data);

    hex::encode(mac.finalize().into_bytes())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }

    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (left, right)| difference | (left ^ right))
        == 0
}

type Handler = dyn Fn(Value) -> Pin<Box<dyn Future<Output = laravel::Result<()>> + Send>> + Send + Sync;

/// The webhook handlers the application registered with
/// [`CashierServiceProvider::webhook`](crate::CashierServiceProvider::webhook), by the studly name
/// of their event type, such as `TransactionBilled`.
#[derive(Clone, Default)]
pub struct WebhookHandlers {
    handlers: Vec<(String, Arc<Handler>)>,
}

impl WebhookHandlers {
    pub(crate) fn add<F, Fut>(&mut self, event_type: &str, handler: F)
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        let method = studly(&event_type.replace('.', " "));
        self.handlers.retain(|(registered, _)| *registered != method);
        self.handlers
            .push((method, Arc::new(move |payload| Box::pin(handler(payload)))));
    }

    fn find(&self, method: &str) -> Option<Arc<Handler>> {
        self.handlers
            .iter()
            .find(|(registered, _)| registered == method)
            .map(|(_, handler)| Arc::clone(handler))
    }
}

/// The billable model types the application registered with
/// [`CashierServiceProvider::billable`](crate::CashierServiceProvider::billable), by morph name.
#[derive(Clone, Default)]
pub struct Billables {
    types: Vec<Arc<dyn AnyBillable>>,
}

impl Billables {
    pub(crate) fn add<B: Billable>(&mut self) {
        let morph = billable_type::<B>();
        self.types.retain(|registered| registered.morph() != morph);
        self.types.push(Arc::new(Registered::<B>(PhantomData)));
    }

    /// Returns the morph names of the registered billable models.
    pub fn morphs(&self) -> Vec<&'static str> {
        self.types.iter().map(|registered| registered.morph()).collect()
    }

    fn of(&self, morph: &str) -> laravel::Result<&dyn AnyBillable> {
        self.types
            .iter()
            .find(|registered| registered.morph() == morph)
            .map(|registered| &**registered)
            .ok_or_else(|| {
                laravel::Error::msg(format!(
                    "No billable model is registered for the morph name `{morph}`; register it with \
                     `CashierServiceProvider::new().billable::<Model>()`"
                ))
            })
    }
}

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = laravel::Result<T>> + Send + 'a>>;

/// The webhook handling that depends on a billable model's type.
trait AnyBillable: Send + Sync {
    fn morph(&self) -> &'static str;

    fn customer_updated<'a>(&'a self, customer: Customer, payload: &'a Value) -> BoxFuture<'a, ()>;

    fn transaction_completed<'a>(&'a self, customer: Customer, payload: &'a Value) -> BoxFuture<'a, ()>;

    fn transaction_updated<'a>(&'a self, transaction: Transaction, payload: &'a Value) -> BoxFuture<'a, ()>;

    fn subscription_created<'a>(&'a self, customer: Customer, payload: &'a Value) -> BoxFuture<'a, ()>;
}

struct Registered<B>(PhantomData<fn() -> B>);

impl<B: Billable> AnyBillable for Registered<B> {
    fn morph(&self) -> &'static str {
        billable_type::<B>()
    }

    fn customer_updated<'a>(&'a self, customer: Customer, payload: &'a Value) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let billable = require_billable::<B>(customer.billable::<B>().await?)?;

            CustomerUpdated {
                billable,
                customer,
                payload: payload.clone(),
            }
            .dispatch()
            .await
        })
    }

    fn transaction_completed<'a>(&'a self, customer: Customer, payload: &'a Value) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            // Without the billable model, Cashier Paddle ignores the transaction...
            let Some(billable) = customer.billable::<B>().await? else {
                return Ok(());
            };

            let data = &payload["data"];

            let transaction = Transaction::create()
                .billable_type(billable_type::<B>())
                .billable_id(key(&billable))
                .paddle_id(required_text(data, "id")?)
                .paddle_subscription_id(data["subscription_id"].as_str().map(str::to_owned))
                .invoice_number(data["invoice_number"].as_str().map(str::to_owned))
                .status(required_text(data, "status")?)
                .total(text(&data["details"]["totals"]["total"]))
                .tax(text(&data["details"]["totals"]["tax"]))
                .currency(text(&data["currency_code"]))
                .billed_at(time::parse_or_now(&data["billed_at"])?)
                .await?;

            TransactionCompleted {
                billable,
                transaction,
                payload: payload.clone(),
            }
            .dispatch()
            .await
        })
    }

    fn transaction_updated<'a>(&'a self, transaction: Transaction, payload: &'a Value) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let billable = require_billable::<B>(transaction.billable::<B>().await?)?;

            TransactionUpdated {
                billable,
                transaction,
                payload: payload.clone(),
            }
            .dispatch()
            .await
        })
    }

    fn subscription_created<'a>(&'a self, customer: Customer, payload: &'a Value) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            // Without the billable model, Cashier Paddle ignores the subscription...
            let Some(billable) = customer.billable::<B>().await? else {
                return Ok(());
            };

            let data = &payload["data"];

            let subscription_type = data["custom_data"]["subscription_type"]
                .as_str()
                .unwrap_or(Subscription::DEFAULT_TYPE)
                .to_owned();

            let subscription = Subscription::create()
                .billable_type(billable_type::<B>())
                .billable_id(key(&billable))
                .r#type(subscription_type)
                .paddle_id(required_text(data, "id")?)
                .status(required_text(data, "status")?)
                .trial_ends_at(trial_ends_at(data)?)
                .last_event_at(time::parse_optional(&payload["occurred_at"])?)
                .await?;

            for item in data["items"].as_array().into_iter().flatten() {
                SubscriptionItem::create()
                    .subscription_id(subscription.id)
                    .product_id(text(&item["price"]["product_id"]))
                    .price_id(text(&item["price"]["id"]))
                    .status(text(&item["status"]))
                    .quantity(item["quantity"].as_i64().unwrap_or(1))
                    .await?;
            }

            let mut customer = customer;
            customer
                .update()
                .trial_ends_at(None::<laravel::time::Timestamp>)
                .await?;

            let subscription = Subscription::query()
                .with(Subscription::items)
                .find_or_fail(subscription.id)
                .await?;

            SubscriptionCreated {
                billable,
                subscription,
                payload: payload.clone(),
            }
            .dispatch()
            .await
        })
    }
}

fn require_billable<B: Billable>(billable: Option<B>) -> laravel::Result<B> {
    billable.ok_or_else(|| laravel::Error::msg("The billable model of the Paddle webhook no longer exists."))
}

async fn handle_customer_updated(billables: &Billables, payload: &Value) -> laravel::Result<()> {
    let data = &payload["data"];

    let Some(mut customer) = Customer::first_where(Customer::paddle_id.eq(required_text(data, "id")?)).await? else {
        return Ok(());
    };

    customer
        .update()
        .name(text(&data["name"]))
        .email(required_text(data, "email")?)
        .await?;

    billables
        .of(&customer.billable_type)?
        .customer_updated(customer, payload)
        .await
}

async fn handle_transaction_completed(billables: &Billables, payload: &Value) -> laravel::Result<()> {
    let data = &payload["data"];

    if Transaction::query()
        .filter(Transaction::paddle_id.eq(required_text(data, "id")?))
        .exists()
        .await?
    {
        return Ok(());
    }

    let Some(customer) = find_customer(data).await? else {
        return Ok(());
    };

    billables
        .of(&customer.billable_type)?
        .transaction_completed(customer, payload)
        .await
}

async fn handle_transaction_updated(billables: &Billables, payload: &Value) -> laravel::Result<()> {
    let data = &payload["data"];

    let Some(mut transaction) = Transaction::first_where(Transaction::paddle_id.eq(required_text(data, "id")?)).await?
    else {
        return Ok(());
    };

    let status = required_text(data, "status")?;

    if transaction.status == Transaction::STATUS_COMPLETED && status != Transaction::STATUS_COMPLETED {
        return Ok(());
    }

    transaction
        .update()
        .invoice_number(data["invoice_number"].as_str().map(str::to_owned))
        .status(status)
        .total(text(&data["details"]["totals"]["total"]))
        .tax(text(&data["details"]["totals"]["tax"]))
        .billed_at(time::parse_or_now(&data["billed_at"])?)
        .await?;

    billables
        .of(&transaction.billable_type)?
        .transaction_updated(transaction, payload)
        .await
}

async fn handle_subscription_created(billables: &Billables, payload: &Value) -> laravel::Result<()> {
    let data = &payload["data"];

    if Subscription::query()
        .filter(Subscription::paddle_id.eq(required_text(data, "id")?))
        .exists()
        .await?
    {
        return Ok(());
    }

    let Some(customer) = find_customer(data).await? else {
        return Ok(());
    };

    billables
        .of(&customer.billable_type)?
        .subscription_created(customer, payload)
        .await
}

async fn handle_subscription_updated(payload: &Value) -> laravel::Result<()> {
    let data = &payload["data"];

    let Some(mut subscription) = find_subscription(data).await? else {
        return Ok(());
    };

    let paused_at = if is_set(&data["paused_at"]) {
        time::parse_optional(&data["paused_at"])?
    } else if scheduled_action(data) == Some("pause") {
        time::parse_optional(&data["scheduled_change"]["effective_at"])?
    } else {
        None
    };

    let ends_at = if is_set(&data["canceled_at"]) {
        time::parse_optional(&data["canceled_at"])?
    } else if scheduled_action(data) == Some("cancel") {
        time::parse_optional(&data["scheduled_change"]["effective_at"])?
    } else {
        None
    };

    let status = required_text(data, "status")?;
    let trial_ends_at = trial_ends_at(data)?;

    let applied = db::transaction(async |_| {
        if !claim_event(&mut subscription, payload).await? {
            return Ok(false);
        }

        subscription
            .update()
            .status(status)
            .trial_ends_at(trial_ends_at)
            .paused_at(paused_at)
            .ends_at(ends_at)
            .await?;

        sync_items(subscription.id, &data["items"]).await?;

        Ok(true)
    })
    .await?;

    if !applied {
        return Ok(());
    }

    subscription.load(Subscription::items).await?;

    SubscriptionUpdated {
        subscription,
        payload: payload.clone(),
    }
    .dispatch()
    .await
}

async fn handle_subscription_paused(payload: &Value) -> laravel::Result<()> {
    let data = &payload["data"];

    let Some(mut subscription) = find_subscription(data).await? else {
        return Ok(());
    };

    let status = required_text(data, "status")?;
    let paused_at = time::parse_or_now(&data["paused_at"])?;

    let applied = db::transaction(async |_| {
        if !claim_event(&mut subscription, payload).await? {
            return Ok(false);
        }

        subscription
            .update()
            .status(status)
            .paused_at(paused_at)
            .ends_at(None::<laravel::time::Timestamp>)
            .await?;

        Ok(true)
    })
    .await?;

    if !applied {
        return Ok(());
    }

    SubscriptionPaused {
        subscription,
        payload: payload.clone(),
    }
    .dispatch()
    .await
}

async fn handle_subscription_canceled(payload: &Value) -> laravel::Result<()> {
    let data = &payload["data"];

    let Some(mut subscription) = find_subscription(data).await? else {
        return Ok(());
    };

    let status = required_text(data, "status")?;
    let ends_at = time::parse_or_now(&data["canceled_at"])?;

    let applied = db::transaction(async |_| {
        if !claim_event(&mut subscription, payload).await? {
            return Ok(false);
        }

        subscription
            .update()
            .status(status)
            .ends_at(ends_at)
            .paused_at(None::<laravel::time::Timestamp>)
            .await?;

        Ok(true)
    })
    .await?;

    if !applied {
        return Ok(());
    }

    SubscriptionCanceled {
        subscription,
        payload: payload.clone(),
    }
    .dispatch()
    .await
}

/// Records the webhook's `occurred_at` as the subscription's `last_event_at`, unless a newer
/// `subscription.*` webhook was already applied: then the webhook is older state that arrived
/// late, such as a retry, and is skipped (`false`). Paddle doesn't promise to deliver webhooks in
/// order; Cashier Paddle applies whichever arrives last.
///
/// Runs in the caller's transaction: the conditional update holds the row until it commits, so
/// two webhooks for one subscription are applied one after the other.
async fn claim_event(subscription: &mut Subscription, payload: &Value) -> laravel::Result<bool> {
    let Some(occurred_at) = time::parse_optional(&payload["occurred_at"])? else {
        return Ok(true);
    };

    let claimed = db::table("subscriptions")
        .filter(col("id").eq(subscription.id))
        .filter(col("last_event_at").is_null() | col("last_event_at").le(occurred_at))
        .update(Values::new().set("last_event_at", occurred_at))
        .await?;

    if claimed == 0 {
        tracing::info!(
            target: "laravel_cashier_paddle",
            subscription = %subscription.paddle_id,
            event_type = payload["event_type"].as_str().unwrap_or_default(),
            occurred_at = %occurred_at,
            "Paddle webhook skipped: a newer event was already applied to the subscription."
        );

        return Ok(false);
    }

    subscription.last_event_at = Some(occurred_at);

    Ok(true)
}

async fn find_customer(data: &Value) -> laravel::Result<Option<Customer>> {
    Customer::first_where(Customer::paddle_id.eq(text(&data["customer_id"]))).await
}

async fn find_subscription(data: &Value) -> laravel::Result<Option<Subscription>> {
    Subscription::query()
        .filter(Subscription::paddle_id.eq(required_text(data, "id")?))
        .with(Subscription::items)
        .first()
        .await
}

/// Determines when the trial of the subscription in `data` ends.
fn trial_ends_at(data: &Value) -> laravel::Result<Option<laravel::time::Timestamp>> {
    if data["status"].as_str() != Some(Subscription::STATUS_TRIALING) {
        return Ok(None);
    }

    if is_set(&data["next_billed_at"]) {
        return time::parse_optional(&data["next_billed_at"]);
    }

    let latest = data["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["trial_dates"]["ends_at"].as_str())
        .filter(|ends_at| !ends_at.is_empty())
        .max();

    latest.map(time::parse).transpose()
}

fn scheduled_action(data: &Value) -> Option<&str> {
    data["scheduled_change"]["action"].as_str()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn is_set(value: &Value) -> bool {
    !value.is_null()
}

/// Returns the text field `key` of `data`, failing when the field is missing, as the PHP
/// controller does when it reads an undefined key.
fn required_text(data: &Value, key: &str) -> laravel::Result<String> {
    match &data[key] {
        Value::String(text) => Ok(text.clone()),
        _ => Err(laravel::Error::msg(format!(
            "The Paddle webhook's data has no `{key}`."
        ))),
    }
}
