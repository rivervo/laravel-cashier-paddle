mod common;

use common::{Team, User, WEBHOOK_SECRET, create_user};
use laravel::event;
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_cashier_paddle::events::{
    CustomerUpdated, SubscriptionCanceled, SubscriptionCreated, SubscriptionPaused, SubscriptionUpdated,
    TransactionCompleted, TransactionUpdated, WebhookHandled, WebhookReceived,
};
use laravel_cashier_paddle::webhook::signature_header;
use laravel_cashier_paddle::{
    Billable, CashierFake, Customer, Subscription, SubscriptionItem, Transaction, billable_type,
};
use serde_json::{Value, json};

async fn post_webhook(app: &Application, payload: Value) -> TestResponse {
    let content = payload.to_string();
    let signature = signature_header(&content, WEBHOOK_SECRET, laravel::now().timestamp().as_second());

    app.post("/paddle/webhook")
        .header("content-type", "application/json")
        .header("paddle-signature", signature)
        .body(content)
        .await
}

async fn create_billable() -> laravel::Result<User> {
    let user = create_user("taylor@example.com").await?;

    Customer::create()
        .billable_type(billable_type::<User>())
        .billable_id(user.id)
        .paddle_id("cus_123456789")
        .name("Taylor Otwell")
        .email("taylor@example.com")
        .await?;

    Ok(user)
}

async fn create_subscription(user: &User, status: &str) -> laravel::Result<Subscription> {
    let subscription = Subscription::create()
        .billable_type(billable_type::<User>())
        .billable_id(user.id)
        .r#type("main")
        .paddle_id("sub_123456789")
        .status(status)
        .await?;

    create!(SubscriptionItem {
        subscription_id: subscription.id,
        product_id: "pro_123456789",
        price_id: "pri_123456789",
        status: "active",
        quantity: 1,
    })
    .await?;

    Ok(subscription)
}

fn time(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn php_format(time: Timestamp) -> String {
    time.strftime("%Y-%m-%d %H:%M:%S").to_string()
}

#[laravel::test(app = common::create)]
async fn it_can_handle_a_transaction_completed_event(app: Application) -> laravel::Result<()> {
    let cashier = CashierFake::fake::<User>();
    let user = create_billable().await?;

    app.freeze_second();
    let billed_at = laravel::now().timestamp().checked_add(24.hours())?;

    post_webhook(
        &app,
        json!({
            "event_type": "transaction_completed",
            "occurred_at": php_format(billed_at),
            "data": {
                "id": "txn_123456789",
                "customer_id": "cus_123456789",
                "status": "completed",
                "subscription_id": "sub_123456789",
                "invoice_number": "foo",
                "currency_code": "EUR",
                "details": { "totals": { "total": "1255", "tax": "434" } },
                "billed_at": php_format(billed_at),
            },
        }),
    )
    .await
    .assert_ok()
    .assert_see("Webhook Handled");

    let transaction = Transaction::first_where(Transaction::paddle_id.eq("txn_123456789"))
        .await?
        .expect("the transaction is stored");

    assert_eq!(transaction.billable_type, "user");
    assert_eq!(transaction.billable_id, user.id);
    assert_eq!(transaction.paddle_subscription_id.as_deref(), Some("sub_123456789"));
    assert_eq!(transaction.invoice_number.as_deref(), Some("foo"));
    assert_eq!(transaction.status, "completed");
    assert_eq!(transaction.total, "1255");
    assert_eq!(transaction.tax, "434");
    assert_eq!(transaction.currency, "EUR");
    assert_eq!(transaction.billed_at, billed_at);
    assert_eq!(transaction.formatted_total(), "€12.55");

    cashier.assert_transaction_completed_where::<User>(|event| {
        event.billable.id == user.id && event.transaction.paddle_id == "txn_123456789"
    });

    Ok(())
}

#[laravel::test(app = common::create)]
async fn it_can_handle_a_transaction_updated_event(app: Application) -> laravel::Result<()> {
    let cashier = CashierFake::fake::<User>();
    let user = create_billable().await?;

    Transaction::create()
        .billable_type("user")
        .billable_id(user.id)
        .paddle_id("txn_123456789")
        .paddle_subscription_id(Some("sub_123456789".to_owned()))
        .status(Transaction::STATUS_BILLED)
        .total("3070166")
        .tax("250266")
        .currency("USD")
        .billed_at(laravel::now().timestamp())
        .await?;

    post_webhook(
        &app,
        json!({
            "event_type": "transaction.updated",
            "data": {
                "id": "txn_123456789",
                "invoice_number": "test-123456789",
                "status": Transaction::STATUS_CANCELED,
                "details": { "totals": { "total": "1500", "tax": "300" } },
                "billed_at": "2026-12-03 10:00:00",
            },
        }),
    )
    .await
    .assert_ok();

    let transaction = user.transactions().first().await?.expect("the transaction exists");

    assert_eq!(transaction.status, Transaction::STATUS_CANCELED);
    assert_eq!(transaction.invoice_number.as_deref(), Some("test-123456789"));
    assert_eq!(transaction.total, "1500");
    assert_eq!(transaction.tax, "300");
    assert_eq!(transaction.currency, "USD");
    assert_eq!(transaction.billed_at, time("2026-12-03T10:00:00Z"));

    cashier.assert_transaction_updated_where::<User>(|event| event.transaction.paddle_id == "txn_123456789");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_older_paid_update_does_not_overwrite_a_completed_transaction(app: Application) -> laravel::Result<()> {
    let cashier = CashierFake::fake::<User>();
    create_billable().await?;

    post_webhook(
        &app,
        json!({
            "event_type": "transaction.completed",
            "data": {
                "id": "txn_123456789",
                "customer_id": "cus_123456789",
                "status": Transaction::STATUS_COMPLETED,
                "subscription_id": "sub_123456789",
                "invoice_number": "test-123456789",
                "currency_code": "USD",
                "details": { "totals": { "total": "1500", "tax": "300" } },
                "billed_at": "2026-12-01T10:00:00.123456Z",
            },
        }),
    )
    .await
    .assert_ok();

    post_webhook(
        &app,
        json!({
            "event_type": "transaction.updated",
            "data": {
                "id": "txn_123456789",
                "invoice_number": null,
                "status": Transaction::STATUS_PAID,
                "details": { "totals": { "total": "1255", "tax": "250" } },
                "billed_at": "2026-12-01T10:00:00.123456Z",
            },
        }),
    )
    .await
    .assert_ok();

    let transaction = Transaction::first_where(Transaction::paddle_id.eq("txn_123456789"))
        .await?
        .unwrap();

    assert_eq!(transaction.invoice_number.as_deref(), Some("test-123456789"));
    assert_eq!(transaction.status, Transaction::STATUS_COMPLETED);
    assert_eq!(transaction.total, "1500");
    assert_eq!(transaction.tax, "300");

    cashier.events().assert_not_dispatched::<TransactionUpdated<User>>();

    Ok(())
}

fn subscription_payload(event_type: &str, status: &str, extra: Value) -> Value {
    let mut data = json!({
        "id": "sub_123456789",
        "customer_id": "cus_123456789",
        "status": status,
        "custom_data": { "subscription_type": "main" },
        "items": [{
            "price": { "id": "pri_123456789", "product_id": "pro_123456789" },
            "status": "active",
            "quantity": 1,
        }],
    });

    if let (Some(data), Value::Object(extra)) = (data.as_object_mut(), extra) {
        data.extend(extra);
    }

    json!({ "event_type": event_type, "data": data })
}

#[laravel::test(app = common::create)]
async fn it_can_handle_a_subscription_created_event(app: Application) -> laravel::Result<()> {
    let cashier = CashierFake::fake::<User>();
    let user = create_billable().await?;

    let mut customer = user.customer().await?.unwrap();
    customer.update().trial_ends_at(laravel::now().timestamp()).await?;

    post_webhook(
        &app,
        subscription_payload("subscription_created", Subscription::STATUS_ACTIVE, json!({})),
    )
    .await
    .assert_ok();

    let subscription = user.subscription("main").await?.expect("the subscription is stored");

    assert_eq!(subscription.paddle_id, "sub_123456789");
    assert_eq!(subscription.status, Subscription::STATUS_ACTIVE);
    assert_eq!(subscription.trial_ends_at, None);
    assert_eq!(subscription.items.len(), 1);
    assert_eq!(subscription.items[0].product_id, "pro_123456789");
    assert_eq!(subscription.items[0].price_id, "pri_123456789");
    assert_eq!(subscription.items[0].status, "active");
    assert_eq!(subscription.items[0].quantity, 1);

    assert!(user.subscribed("main").await?);
    assert!(user.subscribed_to_price(["pri_123456789"], "main").await?);
    assert!(user.subscribed_to_product(["pro_123456789"], "main").await?);
    assert!(!user.subscribed("default").await?);

    // The generic trial ends when a subscription starts...
    assert_eq!(user.customer().await?.unwrap().trial_ends_at, None);

    cashier.assert_subscription_created_where::<User>(|event| {
        event.billable.id == user.id
            && event.subscription.paddle_id == "sub_123456789"
            && event.subscription.items.len() == 1
    });

    Ok(())
}

#[laravel::test(app = common::create)]
async fn it_can_handle_a_cardless_trial_subscription_created_event(app: Application) -> laravel::Result<()> {
    let _cashier = CashierFake::fake::<User>();
    let user = create_billable().await?;

    app.freeze_second();
    let trial_ends_at = laravel::now().timestamp().checked_add(336.hours())?;

    post_webhook(
        &app,
        json!({
            "event_type": "subscription_created",
            "data": {
                "id": "sub_123456789",
                "customer_id": "cus_123456789",
                "status": Subscription::STATUS_TRIALING,
                "next_billed_at": null,
                "custom_data": { "subscription_type": "main" },
                "items": [{
                    "price": { "id": "pri_123456789", "product_id": "pro_123456789" },
                    "status": "trialing",
                    "quantity": 1,
                    "trial_dates": {
                        "starts_at": php_format(laravel::now().timestamp()),
                        "ends_at": php_format(trial_ends_at),
                    },
                }],
            },
        }),
    )
    .await
    .assert_ok();

    let subscription = user.subscription("main").await?.unwrap();

    assert_eq!(subscription.status, Subscription::STATUS_TRIALING);
    assert_eq!(subscription.trial_ends_at, Some(trial_ends_at));
    assert!(user.on_trial_for("main", None).await?);
    assert!(user.on_trial_for("main", Some("pri_123456789")).await?);
    assert!(!user.on_trial_for("main", Some("pri_other")).await?);
    assert_eq!(user.trial_ends_at_for("main").await?, Some(trial_ends_at));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn it_can_handle_a_cardless_trial_subscription_updated_event(app: Application) -> laravel::Result<()> {
    let _cashier = CashierFake::fake::<User>();
    let user = create_billable().await?;
    create_subscription(&user, Subscription::STATUS_TRIALING).await?;

    app.freeze_second();
    let trial_ends_at = laravel::now().timestamp().checked_add(336.hours())?;

    post_webhook(
        &app,
        json!({
            "event_type": "subscription_updated",
            "data": {
                "id": "sub_123456789",
                "customer_id": "cus_123456789",
                "status": Subscription::STATUS_TRIALING,
                "next_billed_at": null,
                "items": [{
                    "price": { "id": "pri_123456789", "product_id": "pro_123456789" },
                    "status": "trialing",
                    "quantity": 1,
                    "trial_dates": { "ends_at": php_format(trial_ends_at) },
                }],
            },
        }),
    )
    .await
    .assert_ok();

    let subscription = user.subscription("main").await?.unwrap();

    assert_eq!(subscription.trial_ends_at, Some(trial_ends_at));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn it_can_handle_a_card_required_trial_subscription_created_event(app: Application) -> laravel::Result<()> {
    let _cashier = CashierFake::fake::<User>();
    let user = create_billable().await?;

    post_webhook(
        &app,
        subscription_payload(
            "subscription.created",
            Subscription::STATUS_TRIALING,
            json!({ "next_billed_at": "2026-12-16T09:30:00.000000Z" }),
        ),
    )
    .await
    .assert_ok();

    let subscription = user.subscription("main").await?.unwrap();

    assert_eq!(subscription.trial_ends_at, Some(time("2026-12-16T09:30:00Z")));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn it_can_handle_a_duplicated_subscription_created_event(app: Application) -> laravel::Result<()> {
    let cashier = CashierFake::fake::<User>();
    let user = create_billable().await?;

    for _ in 0..2 {
        post_webhook(
            &app,
            subscription_payload("subscription_created", Subscription::STATUS_ACTIVE, json!({})),
        )
        .await
        .assert_ok();
    }

    assert_eq!(user.subscriptions().count().await?, 1);
    assert_eq!(SubscriptionItem::query().count().await?, 1);

    cashier.events().assert_dispatched_times::<SubscriptionCreated<User>>(1);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn it_can_handle_a_subscription_updated_event(app: Application) -> laravel::Result<()> {
    let cashier = CashierFake::fake::<User>();
    let user = create_billable().await?;
    create_subscription(&user, Subscription::STATUS_ACTIVE).await?;

    post_webhook(
        &app,
        json!({
            "event_type": "subscription_updated",
            "data": {
                "id": "sub_123456789",
                "customer_id": "cus_123456789",
                "status": Subscription::STATUS_PAUSED,
                "paused_at": "2026-12-07 10:00:00",
                "items": [
                    {
                        "price": { "id": "pri_123456789", "product_id": "pro_123456789" },
                        "status": "active",
                        "quantity": 3,
                    },
                    {
                        "price": { "id": "pri_987654321", "product_id": "pro_987654321" },
                        "status": "active",
                    },
                ],
            },
        }),
    )
    .await
    .assert_ok();

    let subscription = user.subscription("main").await?.unwrap();

    assert_eq!(subscription.status, Subscription::STATUS_PAUSED);
    assert_eq!(subscription.paused_at, Some(time("2026-12-07T10:00:00Z")));
    assert_eq!(subscription.ends_at, None);
    assert!(subscription.paused());
    assert!(subscription.has_multiple_prices());

    let first = subscription.find_item_or_fail("pri_123456789").await?;
    assert_eq!(first.quantity, 3);

    let second = subscription.find_item_or_fail("pri_987654321").await?;
    assert_eq!(second.quantity, 1);

    cashier.assert_subscription_updated_where(|event| {
        event.subscription.paddle_id == "sub_123456789" && event.subscription.items.len() == 2
    });

    // Items Paddle no longer lists are removed, and a scheduled cancelation sets `ends_at`...
    post_webhook(
        &app,
        json!({
            "event_type": "subscription.updated",
            "data": {
                "id": "sub_123456789",
                "status": Subscription::STATUS_ACTIVE,
                "paused_at": null,
                "canceled_at": null,
                "scheduled_change": { "action": "cancel", "effective_at": "2027-01-01T00:00:00Z" },
                "items": [{
                    "price": { "id": "pri_987654321", "product_id": "pro_987654321" },
                    "status": "active",
                    "quantity": 2,
                }],
            },
        }),
    )
    .await
    .assert_ok();

    let subscription = user.subscription("main").await?.unwrap();

    assert_eq!(subscription.paused_at, None);
    assert_eq!(subscription.ends_at, Some(time("2027-01-01T00:00:00Z")));
    assert!(subscription.on_grace_period());
    assert!(subscription.has_single_price());
    assert!(subscription.has_price("pri_987654321"));
    assert!(!subscription.has_price("pri_123456789"));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn it_can_handle_a_subscription_paused_event(app: Application) -> laravel::Result<()> {
    let cashier = CashierFake::fake::<User>();
    let user = create_billable().await?;
    create_subscription(&user, Subscription::STATUS_ACTIVE).await?;

    post_webhook(
        &app,
        subscription_payload(
            "subscription.paused",
            Subscription::STATUS_PAUSED,
            json!({ "paused_at": "2026-12-02T10:00:00Z" }),
        ),
    )
    .await
    .assert_ok();

    let subscription = user.subscription("main").await?.unwrap();

    assert_eq!(subscription.status, Subscription::STATUS_PAUSED);
    assert_eq!(subscription.paused_at, Some(time("2026-12-02T10:00:00Z")));

    cashier.assert_subscription_paused();

    Ok(())
}

#[laravel::test(app = common::create)]
async fn it_can_handle_a_subscription_canceled_event(app: Application) -> laravel::Result<()> {
    let cashier = CashierFake::fake::<User>();
    let user = create_billable().await?;
    create_subscription(&user, Subscription::STATUS_ACTIVE).await?;

    post_webhook(
        &app,
        subscription_payload(
            "subscription_canceled",
            Subscription::STATUS_CANCELED,
            json!({ "canceled_at": "2026-12-07 10:00:00" }),
        ),
    )
    .await
    .assert_ok();

    let subscription = user.subscription("main").await?.unwrap();

    assert_eq!(subscription.status, Subscription::STATUS_CANCELED);
    assert_eq!(subscription.ends_at, Some(time("2026-12-07T10:00:00Z")));
    assert!(subscription.canceled());
    assert!(!subscription.valid());

    cashier.assert_subscription_canceled_where(|event| event.subscription.paddle_id == "sub_123456789");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn it_can_handle_a_customer_updated_event(app: Application) -> laravel::Result<()> {
    let cashier = CashierFake::fake::<User>();
    let user = create_billable().await?;

    post_webhook(
        &app,
        json!({
            "event_type": "customer.updated",
            "data": { "id": "cus_123456789", "name": null, "email": "otwell@example.com" },
        }),
    )
    .await
    .assert_ok();

    let customer = user.customer().await?.unwrap();

    assert_eq!(customer.name, "");
    assert_eq!(customer.email, "otwell@example.com");

    cashier.assert_customer_updated_where::<User>(|event| {
        event.billable.id == user.id && event.customer.email == "otwell@example.com"
    });

    Ok(())
}

#[laravel::test(app = common::create)]
async fn webhooks_dispatch_the_events_of_the_billable_models_type(app: Application) -> laravel::Result<()> {
    let cashier = CashierFake::fake::<User>().billable::<Team>();

    let team = create!(Team {
        name: "Laravel",
        billing_email: "billing@example.com"
    })
    .await?;

    Customer::create()
        .billable_type(billable_type::<Team>())
        .billable_id(team.id)
        .paddle_id("cus_123456789")
        .name("Laravel")
        .email("billing@example.com")
        .await?;

    post_webhook(
        &app,
        subscription_payload("subscription.created", Subscription::STATUS_ACTIVE, json!({})),
    )
    .await
    .assert_ok();

    assert!(team.subscribed("main").await?);

    cashier.assert_subscription_created_where::<Team>(|event| event.billable.id == team.id);
    cashier.assert_subscription_not_created::<User>();

    Ok(())
}

#[laravel::test(app = common::create)]
async fn subscription_created_event_without_a_matching_customer_is_ignored(app: Application) -> laravel::Result<()> {
    let cashier = CashierFake::fake::<User>();

    let mut payload = subscription_payload("subscription_created", Subscription::STATUS_ACTIVE, json!({}));
    payload["data"]["customer_id"] = json!("cus_987654321");

    post_webhook(&app, payload).await.assert_ok();

    assert!(
        !Customer::query()
            .filter(Customer::paddle_id.eq("cus_987654321"))
            .exists()
            .await?
    );
    assert!(
        !Subscription::query()
            .filter(Subscription::paddle_id.eq("sub_123456789"))
            .exists()
            .await?
    );

    cashier.assert_subscription_not_created::<User>();

    Ok(())
}

#[laravel::test(app = common::create)]
async fn webhooks_dispatch_received_and_handled_events(app: Application) -> laravel::Result<()> {
    let events = event::fake();

    post_webhook(
        &app,
        json!({ "event_type": "address.created", "data": { "id": "add_123" } }),
    )
    .await
    .assert_ok()
    .assert_dont_see("Webhook Handled");

    events.assert_dispatched_where::<WebhookReceived>(|event| event.payload["event_type"] == "address.created");
    events.assert_not_dispatched::<WebhookHandled>();

    post_webhook(
        &app,
        json!({ "event_type": "subscription.paused", "data": { "id": "sub_unknown" } }),
    )
    .await
    .assert_ok()
    .assert_see("Webhook Handled");

    events.assert_dispatched_times::<WebhookReceived>(2);
    events.assert_dispatched_times::<WebhookHandled>(1);
    events.assert_not_dispatched::<SubscriptionPaused>();
    events.assert_not_dispatched::<SubscriptionCanceled>();
    events.assert_not_dispatched::<SubscriptionUpdated>();
    events.assert_not_dispatched::<CustomerUpdated<User>>();
    events.assert_not_dispatched::<TransactionCompleted<User>>();

    Ok(())
}

#[laravel::test(app = common::create)]
async fn webhooks_with_an_invalid_signature_are_rejected(app: Application) -> laravel::Result<()> {
    let events = event::fake();
    let content = json!({ "event_type": "subscription.paused", "data": { "id": "sub_123" } }).to_string();
    let now = laravel::now().timestamp().as_second();

    // A signature made with another secret...
    app.post("/paddle/webhook")
        .header("content-type", "application/json")
        .header("paddle-signature", signature_header(&content, "another-secret", now))
        .body(content.clone())
        .await
        .assert_forbidden();

    // A signature of another body...
    app.post("/paddle/webhook")
        .header("content-type", "application/json")
        .header("paddle-signature", signature_header("{}", WEBHOOK_SECRET, now))
        .body(content.clone())
        .await
        .assert_forbidden();

    // No signature...
    app.post("/paddle/webhook")
        .header("content-type", "application/json")
        .body(content.clone())
        .await
        .assert_forbidden();

    // A signature more than five seconds old...
    app.post("/paddle/webhook")
        .header("content-type", "application/json")
        .header("paddle-signature", signature_header(&content, WEBHOOK_SECRET, now - 6))
        .body(content.clone())
        .await
        .assert_forbidden();

    // A signature more than five seconds in the future...
    app.post("/paddle/webhook")
        .header("content-type", "application/json")
        .header("paddle-signature", signature_header(&content, WEBHOOK_SECRET, now + 6))
        .body(content.clone())
        .await
        .assert_forbidden();

    events.assert_nothing_dispatched();

    // One of several `h1` hashes matching is enough...
    let valid = signature_header(&content, WEBHOOK_SECRET, now);
    let hash = valid.split_once("h1=").unwrap().1;

    app.post("/paddle/webhook")
        .header("content-type", "application/json")
        .header("paddle-signature", format!("ts={now};h1=0000;h1={hash}"))
        .body(content)
        .await
        .assert_ok();

    events.assert_dispatched::<WebhookReceived>();

    Ok(())
}

fn without_secret() -> Application {
    common::configure().with_env("PADDLE_WEBHOOK_SECRET", "").create()
}

#[laravel::test(app = without_secret)]
async fn webhooks_are_rejected_without_a_secret(app: Application) -> laravel::Result<()> {
    let events = event::fake();
    let content = json!({ "event_type": "subscription.paused", "data": { "id": "sub_123" } }).to_string();

    // No signature...
    app.post("/paddle/webhook")
        .header("content-type", "application/json")
        .body(content.clone())
        .await
        .assert_forbidden();

    // A signature made with an empty secret...
    app.post("/paddle/webhook")
        .header("content-type", "application/json")
        .header(
            "paddle-signature",
            signature_header(&content, "", laravel::now().timestamp().as_second()),
        )
        .body(content)
        .await
        .assert_forbidden();

    events.assert_nothing_dispatched();

    Ok(())
}

fn verification_turned_off() -> Application {
    common::configure()
        .with_env("PADDLE_WEBHOOK_SECRET", "")
        .with_env("CASHIER_WEBHOOK_VERIFY", "false")
        .create()
}

#[laravel::test(app = verification_turned_off)]
async fn webhooks_are_not_verified_when_verification_is_turned_off(app: Application) -> laravel::Result<()> {
    let events = event::fake();

    app.post("/paddle/webhook")
        .header("content-type", "application/json")
        .body(json!({ "event_type": "subscription.paused", "data": { "id": "sub_123" } }).to_string())
        .await
        .assert_ok();

    events.assert_dispatched::<WebhookHandled>();

    Ok(())
}

fn secret_with_verification_turned_off() -> Application {
    common::configure().with_env("CASHIER_WEBHOOK_VERIFY", "false").create()
}

#[laravel::test(app = secret_with_verification_turned_off)]
async fn a_configured_secret_is_always_verified(app: Application) -> laravel::Result<()> {
    let events = event::fake();

    app.post("/paddle/webhook")
        .header("content-type", "application/json")
        .body(json!({ "event_type": "subscription.paused", "data": { "id": "sub_123" } }).to_string())
        .await
        .assert_forbidden();

    events.assert_nothing_dispatched();

    Ok(())
}

fn custom_path() -> Application {
    common::configure().with_env("CASHIER_PATH", "billing/paddle").create()
}

#[laravel::test(app = custom_path)]
async fn the_webhook_path_is_configurable(app: Application) -> laravel::Result<()> {
    let _events = event::fake();
    let content = json!({ "event_type": "address.created", "data": {} }).to_string();
    let signature = signature_header(&content, WEBHOOK_SECRET, laravel::now().timestamp().as_second());

    app.post("/billing/paddle/webhook")
        .header("content-type", "application/json")
        .header("paddle-signature", signature)
        .body(content)
        .await
        .assert_ok();

    assert_eq!(
        laravel_cashier_paddle::Cashier::webhook_url()?,
        "http://localhost/billing/paddle/webhook"
    );

    Ok(())
}

fn custom_webhook_url() -> Application {
    common::configure()
        .with_env("CASHIER_WEBHOOK", "https://example.ngrok.app/paddle/webhook")
        .create()
}

#[laravel::test(app = custom_webhook_url)]
async fn the_webhook_url_can_be_overridden() -> laravel::Result<()> {
    assert_eq!(
        laravel_cashier_paddle::Cashier::webhook_url()?,
        "https://example.ngrok.app/paddle/webhook"
    );

    Ok(())
}

fn occurred_at(mut payload: Value, occurred_at: &str) -> Value {
    payload["occurred_at"] = json!(occurred_at);
    payload
}

#[laravel::test(app = common::create)]
async fn an_older_subscription_event_arriving_late_does_not_undo_a_newer_one(app: Application) -> laravel::Result<()> {
    let events = event::fake();
    let user = create_billable().await?;
    create_subscription(&user, Subscription::STATUS_ACTIVE).await?;

    // The newer event, canceling the subscription, arrives first...
    post_webhook(
        &app,
        occurred_at(
            subscription_payload(
                "subscription.canceled",
                Subscription::STATUS_CANCELED,
                json!({ "canceled_at": "2026-12-07T10:00:00Z" }),
            ),
            "2026-12-07T10:00:00.000000Z",
        ),
    )
    .await
    .assert_ok();

    // ...and a retry of an earlier update after it.
    post_webhook(
        &app,
        occurred_at(
            subscription_payload(
                "subscription.updated",
                Subscription::STATUS_ACTIVE,
                json!({ "paused_at": null, "canceled_at": null }),
            ),
            "2026-12-06T09:00:00.000000Z",
        ),
    )
    .await
    .assert_ok()
    .assert_see("Webhook Handled");

    let subscription = user.subscription("main").await?.unwrap();
    assert_eq!(subscription.status, Subscription::STATUS_CANCELED);
    assert_eq!(subscription.ends_at, Some(time("2026-12-07T10:00:00Z")));
    assert_eq!(subscription.last_event_at, Some(time("2026-12-07T10:00:00Z")));

    // Both webhooks are received and handled, but only the newer one changed the subscription.
    events.assert_dispatched_times::<WebhookReceived>(2);
    events.assert_dispatched_times::<WebhookHandled>(2);
    events.assert_dispatched_times::<SubscriptionCanceled>(1);
    events.assert_not_dispatched::<SubscriptionUpdated>();

    Ok(())
}

#[laravel::test(app = common::create)]
async fn newer_subscription_events_are_applied_in_turn(app: Application) -> laravel::Result<()> {
    let _cashier = CashierFake::fake::<User>();
    let user = create_billable().await?;
    create_subscription(&user, Subscription::STATUS_ACTIVE).await?;

    post_webhook(
        &app,
        occurred_at(
            subscription_payload(
                "subscription.paused",
                Subscription::STATUS_PAUSED,
                json!({ "paused_at": "2026-12-02T10:00:00Z" }),
            ),
            "2026-12-02T10:00:00Z",
        ),
    )
    .await
    .assert_ok();

    post_webhook(
        &app,
        occurred_at(
            subscription_payload(
                "subscription.updated",
                Subscription::STATUS_ACTIVE,
                json!({ "paused_at": null, "canceled_at": null }),
            ),
            "2026-12-03T10:00:00Z",
        ),
    )
    .await
    .assert_ok();

    let subscription = user.subscription("main").await?.unwrap();
    assert_eq!(subscription.status, Subscription::STATUS_ACTIVE);
    assert_eq!(subscription.paused_at, None);
    assert_eq!(subscription.last_event_at, Some(time("2026-12-03T10:00:00Z")));

    // A webhook without `occurred_at` is applied, as before, and keeps the stored time.
    post_webhook(
        &app,
        subscription_payload(
            "subscription.paused",
            Subscription::STATUS_PAUSED,
            json!({ "paused_at": "2026-12-04T10:00:00Z" }),
        ),
    )
    .await
    .assert_ok();

    let subscription = user.subscription("main").await?.unwrap();
    assert_eq!(subscription.status, Subscription::STATUS_PAUSED);
    assert_eq!(subscription.last_event_at, Some(time("2026-12-03T10:00:00Z")));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_created_subscription_remembers_when_its_event_occurred(app: Application) -> laravel::Result<()> {
    let _cashier = CashierFake::fake::<User>();
    let user = create_billable().await?;

    post_webhook(
        &app,
        occurred_at(
            subscription_payload("subscription.created", Subscription::STATUS_ACTIVE, json!({})),
            "2026-12-05T08:00:00Z",
        ),
    )
    .await
    .assert_ok();

    // An update that happened before the subscription was created changes nothing.
    post_webhook(
        &app,
        occurred_at(
            subscription_payload("subscription.updated", Subscription::STATUS_PAST_DUE, json!({})),
            "2026-12-05T07:59:59Z",
        ),
    )
    .await
    .assert_ok();

    let subscription = user.subscription("main").await?.unwrap();
    assert_eq!(subscription.status, Subscription::STATUS_ACTIVE);
    assert_eq!(subscription.last_event_at, Some(time("2026-12-05T08:00:00Z")));

    Ok(())
}
