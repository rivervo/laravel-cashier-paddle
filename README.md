# Laravel Cashier Paddle for Laravel Rust

`laravel-cashier-paddle` is a port of [Laravel Cashier Paddle](https://github.com/laravel/cashier-paddle) to [Laravel Rust](https://crates.io/crates/laravel-rust). It provides an expressive, fluent interface to [Paddle Billing](https://www.paddle.com): checkouts, subscriptions (swapping, quantities, pausing, trials, cancellation grace periods), one-off charges, refunds and credits, price previews, and the webhooks that keep your database in sync.

> [!NOTE]
> This is a community port maintained by [Rivervo](https://github.com/rivervo). It is not an official Laravel package. It follows Cashier Paddle 2.x: the same tables, the same webhook handling, and the same events, with Rust naming.

- [Installation](#installation)
- [Configuration](#configuration)
- [Quickstart](#quickstart)
- [Checkouts](#checkouts)
- [Price previews](#price-previews)
- [Customers](#customers)
- [Subscriptions](#subscriptions)
- [Subscription trials](#subscription-trials)
- [Handling Paddle webhooks](#handling-paddle-webhooks)
- [Single charges](#single-charges)
- [Transactions](#transactions)
- [Testing](#testing)
- [Differences from Cashier Paddle](#differences-from-cashier-paddle)
- [License](#license)

## Installation

Add the crate to your application:

```shell
cargo add laravel-cashier-paddle
```

Register the service provider in `src/app.rs`, naming each model you bill (usually your `User`):

```rust
use laravel::Application;
use laravel_cashier_paddle::CashierServiceProvider;

use crate::models::User;

Application::configure()
    .with_providers(|providers| {
        providers.add(CashierServiceProvider::new().billable::<User>());
    })
```

The provider registers Cashier's four migrations (`customers`, `subscriptions`, `subscription_items`, and `transactions`, with the same columns as Cashier Paddle), so run them with the rest of your migrations:

```shell
laravel migrate
```

To customize the migrations, copy them into your application's `database/migrations` (Cashier Paddle's `vendor:publish --tag=cashier-migrations`) and stop the provider from registering its own:

```shell
laravel cashier:publish --migrations
```

```rust
providers.add(CashierServiceProvider::new().billable::<User>().ignore_migrations());
```

The provider also registers the webhook route at `POST /paddle/webhook`. Point a [Paddle notification destination](https://developer.paddle.com/webhooks/notification-destinations) at it.

## Configuration

### Billable model

Implement `Billable` for each model you bill. The model needs an integer key:

```rust
use laravel_cashier_paddle::Billable;

impl Billable for User {}
```

By default, Cashier names the Paddle customer after the model's `name` column and gives it the model's `email` column. Override `paddle_name` and `paddle_email` when your model stores them elsewhere:

```rust
impl Billable for Team {
    fn paddle_email(&self) -> Option<String> {
        self.billing_email.clone()
    }
}
```

Cashier stores the model's morph name (such as `user`) in the `billable_type` columns. Register every billable model with `CashierServiceProvider::new().billable::<User>().billable::<Team>()` so webhooks can find it.

### API keys

Cashier reads its settings from the environment:

```ini
PADDLE_CLIENT_SIDE_TOKEN=your-paddle-client-side-token
PADDLE_API_KEY=your-paddle-api-key
PADDLE_RETAIN_KEY=your-paddle-retain-key
PADDLE_WEBHOOK_SECRET="your-paddle-webhook-secret"
PADDLE_SANDBOX=true
```

| Variable | Default | Meaning |
| --- | --- | --- |
| `PADDLE_CLIENT_SIDE_TOKEN` | none | The token Paddle.js initializes with |
| `PADDLE_SELLER_ID` | none | Paddle.js's seller ID, used when no client-side token is set |
| `PADDLE_API_KEY` | none | The API key. `PADDLE_AUTH_CODE` takes precedence when set |
| `PADDLE_RETAIN_KEY` | none | Your Paddle Retain key, if you use Retain |
| `PADDLE_WEBHOOK_SECRET` | none | The webhook secret. Without it, the webhook route answers every request with a `403` |
| `CASHIER_WEBHOOK_VERIFY` | `true` | Set to `false` to accept unsigned webhooks when no secret is set, for local testing only |
| `PADDLE_SANDBOX` | `false` | Call Paddle's sandbox instead of the live environment |
| `CASHIER_PATH` | `paddle` | The prefix of Cashier's routes |
| `CASHIER_WEBHOOK` | none | A webhook URL to report instead of the built-in route |
| `CASHIER_CURRENCY` | `USD` | The currency of one-off charges |
| `CASHIER_CURRENCY_LOCALE` | `en` | The locale money values are formatted in |

They live in the `CashierConfig` section, which you may change in `with_config`:

```rust
use laravel_cashier_paddle::CashierConfig;

Application::configure()
    .with_config(|config, _| {
        let cashier = config.section_mut::<CashierConfig>();

        // Keep past due subscriptions valid (`Cashier::keepPastDueSubscriptionsActive()`)...
        cashier.deactivate_past_due = false;

        // Don't register the webhook route (`Cashier::ignoreRoutes()`)...
        cashier.registers_routes = false;
    })
```

### Paddle JS

Paddle's checkout runs in the browser with Paddle.js. In a template, `paddle_js()` renders the scripts that Cashier Paddle's `@paddleJS` directive renders; place it in your layout's `<head>`:

```html
<head>
    {{ paddle_js() }}
    {# With Paddle Retain and a CSP nonce: #}
    {{ paddle_js(customer_id=customer_id, nonce=nonce) }}
</head>
```

From Rust, `paddle_js::paddle_js(customer.as_ref(), None)` renders the same HTML. Pass the signed-in user's customer, if any, so Paddle Retain knows them.

The template functions come with the crate's default `minijinja` feature. The HTML comes from Cashier's views `cashier::js`, `cashier::components.button`, and `cashier::components.checkout`; override any of them by placing your own copy in `resources/views/vendor/cashier/`, or copy them all there with `laravel cashier:publish --views`. Pages that load Paddle.js themselves, such as Inertia pages, can use the data instead: `paddle_js::seller(customer)` is the object for `Paddle.Initialize`, and `paddle_js::sandbox()` tells whether to call `Paddle.Environment.set('sandbox')`.

### Currency formatting

Cashier formats amounts with the Unicode CLDR data that PHP's `intl` uses (through [ICU4X](https://github.com/unicode-org/icu4x)), in the `CASHIER_CURRENCY_LOCALE` locale: `$1,234.56` for `en`, `1.234,56 €` for `de`, `1 234,56 ₽` for `ru`, `1.234,56 ₼` for `az`. To format them yourself, set a formatter:

```rust
use laravel_cashier_paddle::Cashier;

Cashier::format_currency_using(|amount, currency, locale, options| {
    format!("{currency} {:.2}", amount as f64 / 100.0)
});
```

## Quickstart

### Selling products

Create the product and its price in your Paddle dashboard, then send the customer to a checkout of that price:

```rust
use laravel::prelude::*;
use laravel_cashier_paddle::Billable;

pub async fn buy(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<serde_json::Value>> {
    let checkout = user
        .checkout(("pri_deluxe_album", 1))
        .await?
        .return_to(route!(dashboard::show)?);

    Ok(Json(checkout.options()))
}
```

`checkout.options()` is the object `Paddle.Checkout.open` takes. A `Checkout` also serializes as that object, so you may pass it straight to an Inertia page or a view. To render Cashier Paddle's `<x-paddle-button>`, call `paddle_button` in the view:

```html
{{ paddle_button(checkout, "Buy Product", class="px-8 py-4") }}
```

Or render it in Rust with `paddle_js::button(&checkout, &[("class", "px-8 py-4")], "Buy Product")?`.

Custom data travels with the checkout to the webhooks:

```rust
let checkout = user
    .checkout("pri_tshirt")
    .await?
    .custom_data(json!({ "order_id": order.id }))?;
```

### Selling subscriptions

```rust
let checkout = user
    .subscribe("price_basic_monthly", "default")
    .await?
    .return_to(route!(dashboard::show)?);
```

When the customer completes the checkout, Paddle sends a `subscription.created` webhook and Cashier stores the subscription. Then check it:

```rust
if user.subscribed("default").await? {
    // ...
}
```

## Checkouts

### Overlay checkout

`paddle_button(checkout, content, ..attributes)` renders a link that opens Paddle's overlay checkout, as Cashier Paddle's `<x-paddle-button>` component does. Keyword arguments become attributes of the link (`data_test` becomes `data-test`), and `class` is appended to `paddle_button`. For a checkout of a transaction, such as a [single charge](#single-charges), pass its ID: `paddle_button(checkout, "Pay", transaction_id=transaction_id)`.

### Inline checkout

`paddle_checkout(checkout, id=.., height=.., settings=..)` renders Cashier Paddle's `<x-paddle-checkout>`: a container and the script that opens the checkout inside it.

```html
{{ paddle_checkout(checkout, height=500, settings={"theme": "dark"}) }}
```

From Rust, use `paddle_js::InlineCheckout`:

```rust
use laravel_cashier_paddle::paddle_js::InlineCheckout;

let html = InlineCheckout::new(&checkout)
    .id("checkout-frame")
    .height(500)
    .settings(json!({ "theme": "dark" }))
    .render()?;
```

`InlineCheckout::options()` returns the options alone, for pages that call `Paddle.Checkout.open` themselves.

### Guest checkouts

```rust
use laravel_cashier_paddle::Checkout;

let checkout = Checkout::guest("pri_34567").return_to("https://example.com/thanks");
```

## Price previews

```rust
use laravel_cashier_paddle::Cashier;

let prices = Cashier::preview_prices(["pri_123", "pri_456"], json!({})).await?;

for price in &prices {
    println!("{} - {}", price.price().get("description"), price.total());
}
```

Pass an address to localize prices, `json!({ "address": { "country_code": "BE", "postal_code": "1234" } })`, or preview them for a customer with `user.preview_prices(..)`. Each `PricePreview` exposes `total`, `subtotal`, `tax`, their `raw_*` amounts, `has_tax`, and `price()`.

## Customers

```rust
let customer = user.customer().await?;              // Option<Customer>
let customer = user.create_as_customer().await?;    // finds the Paddle customer by email, or creates it
let customer = user.create_as_customer_with(json!({ "name": "Taylor" })).await?;
```

`Cashier::find_billable::<User>("ctm_123")` finds the model of a Paddle customer ID, and `customer.billable::<User>()` loads the model a customer belongs to.

## Subscriptions

### Checking subscription status

```rust
user.subscribed("default").await?;
user.subscribed_to_product(["pro_premium"], "default").await?;
user.subscribed_to_price(["price_monthly", "price_yearly"], "default").await?;
user.on_product("pro_premium").await?;
user.on_price("price_monthly").await?;

let subscription = user.subscription("default").await?.unwrap();

subscription.valid();
subscription.active();
subscription.recurring();
subscription.on_trial();
subscription.past_due();
subscription.paused();
subscription.on_paused_grace_period();
subscription.canceled();
subscription.on_grace_period();
```

The same states are available as query conditions, such as `Subscription::query().filter(Subscription::where_valid())`, `where_active`, `where_recurring`, `where_on_trial`, `where_past_due`, `where_paused`, `where_canceled`, `where_on_grace_period`, and their `where_not_*` counterparts.

### Subscription single charges

```rust
subscription.charge(["pri_setup"], false).await?;   // on the next billing period
subscription.charge_and_invoice("pri_setup").await?; // now
```

### Updating payment information

```rust
return Ok(subscription.redirect_to_update_payment_method().await?);
```

### Changing plans

```rust
subscription.swap("pri_456").await?;
subscription.swap_and_invoice("pri_456").await?;
subscription.no_prorate().swap("pri_456").await?;
subscription.do_not_bill().swap("pri_456").await?;
```

`prorate`, `no_prorate`, `prorate_immediately`, `immediately_without_prorate`, `do_not_bill`, and `proration(ProrationBehavior::..)` choose how Paddle bills the change, as Cashier Paddle's proration methods do.

### Subscription quantity

```rust
subscription.increment_quantity(1, None).await?;
subscription.increment_quantity(5, None).await?;
subscription.decrement_quantity(1, None).await?;
subscription.update_quantity(10, None).await?;
subscription.increment_and_invoice(1, None).await?;

// A subscription with several products needs the price...
subscription.increment_quantity(1, Some("price_chat")).await?;
```

### Subscriptions with multiple products

```rust
let checkout = user
    .subscribe(vec![("price_monthly", 1), ("price_chat", 5)], "default")
    .await?;

subscription.swap(["price_monthly", "price_chat"]).await?;
subscription.has_price("price_chat");
subscription.find_item_or_fail("price_chat").await?.quantity;
```

### Multiple subscriptions

The second argument of `subscribe` names the subscription's type:

```rust
let checkout = user.subscribe("price_swimming_monthly", "swimming").await?;

user.subscribed("swimming").await?;
```

### Pausing subscriptions

```rust
subscription.pause(false, None).await?;      // at the end of the billing period
subscription.pause_now().await?;
subscription.pause_until(until).await?;
subscription.pause_now_until(until).await?;
subscription.resume(None).await?;
```

### Canceling subscriptions

```rust
subscription.cancel(false).await?; // at the end of the billing period
subscription.cancel_now().await?;
subscription.stop_cancelation().await?;
```

## Subscription trials

Trials with a payment method up front come from your price's trial in Paddle; when Paddle reports the subscription as `trialing`, Cashier stores when it ends:

```rust
user.on_trial_for("default", None).await?;
subscription.on_trial();
subscription.extend_trial(laravel::now().plus(10.days()).timestamp()).await?;
subscription.activate().await?;
```

For trials without a payment method, give the customer a generic trial:

```rust
user.create_as_customer_with(json!({
    "trial_ends_at": laravel::now().plus(10.days()).timestamp(),
}))
.await?;

user.on_trial().await?;        // a generic trial, or a trial of the `default` subscription
user.on_generic_trial().await?;
user.trial_ends_at().await?;
```

## Handling Paddle webhooks

Cashier handles `customer.updated`, `transaction.completed`, `transaction.updated`, `subscription.created`, `subscription.updated`, `subscription.paused`, and `subscription.canceled`, and dispatches these events from `laravel_cashier_paddle::events`:

| Event | Fields |
| --- | --- |
| `WebhookReceived` | `payload` |
| `WebhookHandled` | `payload` |
| `CustomerUpdated<B>` | `billable`, `customer`, `payload` |
| `TransactionCompleted<B>` | `billable`, `transaction`, `payload` |
| `TransactionUpdated<B>` | `billable`, `transaction`, `payload` |
| `SubscriptionCreated<B>` | `billable`, `subscription`, `payload` |
| `SubscriptionUpdated` | `subscription`, `payload` |
| `SubscriptionPaused` | `subscription`, `payload` |
| `SubscriptionCanceled` | `subscription`, `payload` |

The events that carry the billable model are generic over its type:

```rust
use laravel::event::{Event, listener};
use laravel_cashier_paddle::events::{SubscriptionCreated, WebhookReceived};

#[listener]
pub async fn welcome_subscriber(event: Event<SubscriptionCreated<User>>) -> laravel::Result<()> {
    // event.billable, event.subscription, event.payload...
    Ok(())
}

#[listener]
pub async fn handle_other_webhooks(event: Event<WebhookReceived>) -> laravel::Result<()> {
    if event.payload["event_type"] == "transaction.billed" {
        // ...
    }

    Ok(())
}
```

### Handling more webhook events

Cashier Paddle lets you extend its `WebhookController` with methods such as `handleTransactionBilled`. Register those handlers on the provider instead. A handler receives the webhook's payload; Cashier then dispatches `WebhookHandled` and responds with `Webhook Handled`. A handler for an event Cashier handles itself, such as `subscription.created`, replaces Cashier's handling:

```rust
providers.add(
    CashierServiceProvider::new()
        .billable::<User>()
        .webhook("transaction.billed", async |payload| {
            // ...
            Ok(())
        }),
);
```

You may also listen to `WebhookReceived`, which every webhook dispatches.

### Verifying webhook signatures

The webhook route runs the `verify_webhook_signature` middleware, which rejects requests whose `Paddle-Signature` doesn't match, is more than five seconds old, or is dated more than five seconds ahead with a `403`. Without `PADDLE_WEBHOOK_SECRET` every webhook is rejected and an error is logged, so a missing secret in production can't let forged events through. For local testing without a secret, set `CASHIER_WEBHOOK_VERIFY=false`; a configured secret is always checked. The route sits outside the `web` group, so it needs no CSRF exception.

## Single charges

```rust
let checkout = user.charge(1200, "T-shirt", json!({})).await?;
let checkout = user.charge_many(vec![json!({ "price_id": "pri_123", "quantity": 2 })]).await?;
```

Both create a transaction on Paddle; open its checkout with `paddle_js::button(&checkout, ..)`, or with `paddle_button(checkout, "Pay", transaction_id=..)` in a view.

## Transactions

```rust
let transactions = user.transactions().get().await?;

for transaction in &transactions {
    transaction.billed_at;
    transaction.formatted_total();
    transaction.formatted_tax();
    transaction.invoice_pdf().await?;
}
```

### Past and upcoming payments

```rust
let last = subscription.last_payment().await?;
let next = subscription.next_payment().await?;

if let Some(next) = next {
    println!("{} due {}", next.amount(), next.date());
}
```

### Refunds and credits

```rust
use laravel_cashier_paddle::Adjustment;

transaction.refund("Accidental charge", ()).await?;                        // every line item
transaction.refund("Accidental charge", ["pri_123"]).await?;               // one line item
transaction.refund("Accidental charge", [("pri_123", 200)]).await?;        // part of a line item
transaction
    .credit("Goodwill", vec![Adjustment::full("pri_123"), Adjustment::partial("pri_456", 200)])
    .await?;
```

## Testing

`CashierFake` fakes Paddle's API and records Cashier's events without running their listeners:

```rust
use laravel_cashier_paddle::CashierFake;
use serde_json::json;

#[laravel::test]
async fn subscribing_works(app: Application) -> laravel::Result<()> {
    let cashier = CashierFake::fake::<User>()
        .response("customers*", json!([{ "id": "ctm_123", "name": "Taylor", "email": "taylor@example.com" }]))
        .error("subscriptions/sub_123/cancel", "Subscription not found.");

    // ...

    cashier.assert_subscription_created::<User>();
    cashier.assert_subscription_canceled_where(|event| event.subscription.paddle_id == "sub_123");

    Ok(())
}
```

`webhook::signature_header(body, secret, timestamp)` signs a webhook body the way Paddle does, for tests that post webhooks to your application.

### This package's tests

```shell
cargo test
```

The tests against Paddle's sandbox are ignored by default. They only call `sandbox-api.paddle.com`:

```shell
PADDLE_SANDBOX_API_KEY=.. PADDLE_SANDBOX_PRICE_ID=pri_.. cargo test --test live -- --ignored --test-threads=1
```

## Customizing models

Cashier Paddle lets you swap its models for subclasses with `Cashier::useSubscriptionModel` and friends. Rust has no subclasses, and Cashier's own code, events, and webhooks need its concrete models, so the models can't be replaced. You can still:

- add methods to them with a trait of your own:

  ```rust
  pub trait SubscriptionExt {
      fn is_gold(&self) -> bool;
  }

  impl SubscriptionExt for laravel_cashier_paddle::Subscription {
      fn is_gold(&self) -> bool {
          self.has_product("pro_gold")
      }
  }
  ```

- react to their writes with Laravel's model events, such as `Event<Updated<Subscription>>`;
- declare a model of your own over the same table, such as `#[model(table = "subscriptions")]`, for your own relationships and queries.

## Differences from Cashier Paddle

- Methods that query or call Paddle are `async` and return `laravel::Result`; Cashier Paddle's exceptions are `PaddleError` (API errors) and `CashierError` (misuse).
- Arguments that default in PHP have their own methods: `on_trial()` and `on_trial_for(type, price)`, `trial_ends_at()` and `trial_ends_at_for(type)`, `swap` and `swap_with_options`. `subscription`, `subscribed`, and `subscribe` take the subscription type explicitly.
- Relationships are never loaded lazily: subscriptions Cashier returns have their items loaded.
- `Transaction::total()` and `tax()` are `formatted_total()` and `formatted_tax()`, because the `total` and `tax` fields hold the raw amounts.
- The `billable_type` columns store the model's morph name, such as `user`, rather than a PHP class name.
- Custom Cashier models (`Cashier::useSubscriptionModel` and friends) can't be swapped in; see [Customizing models](#customizing-models).
- Configuration comes from the environment and `with_config` rather than a published `config/cashier.php`.
- Webhook signatures are always verified: without `PADDLE_WEBHOOK_SECRET` the webhook route rejects every request (Cashier Paddle accepts unsigned webhooks then), unless `CASHIER_WEBHOOK_VERIFY=false`. Signatures dated more than five seconds ahead are rejected too.
- `subscription.*` webhooks are applied in the order they occurred, not the order they arrive: each subscription keeps the `occurred_at` of the newest one applied in `last_event_at`, and an older webhook that arrives later, such as a retry, is skipped and logged instead of undoing newer state. `WebhookReceived` and `WebhookHandled` are still dispatched for it, but not `SubscriptionUpdated`, `SubscriptionPaused` or `SubscriptionCanceled`. Cashier Paddle applies whichever webhook arrives last.
- `Transaction::refund` and `credit` match partial amounts by price ID, as Cashier Paddle's documentation describes; Cashier Paddle 2.x itself compares the price IDs with the amounts.

## License

Laravel Cashier Paddle for Laravel Rust is open-sourced software licensed under the [MIT license](LICENSE.md).
