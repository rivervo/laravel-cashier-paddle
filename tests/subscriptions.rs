mod common;

use common::{User, create_user};
use laravel::http::Method;
use laravel::http::client::{self, Request};
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_cashier_paddle::{
    Billable, CashierError, Customer, ProrationBehavior, Subscription, SubscriptionItem, Transaction, billable_type,
};
use serde_json::{Value, json};

const API: &str = "https://sandbox-api.paddle.com";

async fn subscribed_user(status: &str) -> laravel::Result<(User, Subscription)> {
    let user = create_user("taylor@example.com").await?;

    Customer::create()
        .billable_type(billable_type::<User>())
        .billable_id(user.id)
        .paddle_id("ctm_123")
        .name("Taylor Otwell")
        .email("taylor@example.com")
        .await?;

    let subscription = Subscription::create()
        .billable_type(billable_type::<User>())
        .billable_id(user.id)
        .r#type("default")
        .paddle_id("sub_123")
        .status(status)
        .await?;

    create!(SubscriptionItem {
        subscription_id: subscription.id,
        product_id: "pro_123",
        price_id: "pri_123",
        status: "active",
        quantity: 2,
    })
    .await?;

    let subscription = user.subscription("default").await?.unwrap();

    Ok((user, subscription))
}

fn paddle_subscription(status: &str, items: Value) -> Value {
    json!({
        "data": {
            "id": "sub_123",
            "status": status,
            "paused_at": null,
            "canceled_at": null,
            "next_billed_at": "2027-01-01T00:00:00Z",
            "scheduled_change": null,
            "items": items,
            "management_urls": {
                "update_payment_method": "https://sandbox-buyer-portal.paddle.com/update",
                "cancel": "https://sandbox-buyer-portal.paddle.com/cancel",
            },
        },
    })
}

fn item(price: &str, product: &str, quantity: i64) -> Value {
    json!({ "price": { "id": price, "product_id": product }, "status": "active", "quantity": quantity })
}

fn sent_to(request: &Request, method: Method, path: &str) -> bool {
    request.method() == method && request.url() == format!("{API}/{path}")
}

#[laravel::test(app = common::create)]
async fn subscriptions_can_be_swapped(_app: Application) -> laravel::Result<()> {
    let (_, mut subscription) = subscribed_user(Subscription::STATUS_ACTIVE).await?;

    let http = client::fake().with(
        "sandbox-api.paddle.com/subscriptions/sub_123",
        paddle_subscription(
            "active",
            json!([item("pri_456", "pro_456", 1), item("pri_789", "pro_789", 3)]),
        ),
    );

    subscription.swap(["pri_456", "pri_789"]).await?;

    http.assert_sent(|request| {
        sent_to(request, Method::PATCH, "subscriptions/sub_123")
            && request.data()
                == json!({
                    "items": [
                        { "price_id": "pri_456", "quantity": 1 },
                        { "price_id": "pri_789", "quantity": 1 },
                    ],
                    "proration_billing_mode": "prorated_next_billing_period",
                })
    });

    assert!(subscription.has_price("pri_456"));
    assert!(subscription.has_price("pri_789"));
    assert!(!subscription.has_price("pri_123"));
    assert_eq!(subscription.find_item_or_fail("pri_789").await?.quantity, 3);
    assert_eq!(SubscriptionItem::query().count().await?, 2);

    subscription
        .no_prorate()
        .swap_with_options([("pri_456", 2)], json!({ "custom_data": { "plan": "pro" } }))
        .await?;

    http.assert_sent(|request| {
        request.data()
            == json!({
                "custom_data": { "plan": "pro" },
                "items": [{ "price_id": "pri_456", "quantity": 2 }],
                "proration_billing_mode": "full_next_billing_period",
            })
    });

    subscription.swap_and_invoice("pri_456").await?;
    http.assert_sent(|request| request.data()["proration_billing_mode"] == "prorated_immediately");

    subscription.no_prorate().swap_and_invoice("pri_456").await?;
    http.assert_sent(|request| request.data()["proration_billing_mode"] == "full_immediately");

    let error = subscription
        .do_not_bill()
        .swap_and_invoice("pri_456")
        .await
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<CashierError>(),
        Some(&CashierError::Logic(
            "You cannot combine swapAndInvoice and doNotBill.".into()
        ))
    );

    let error = subscription.swap(Vec::<&str>::new()).await.unwrap_err();
    assert_eq!(error.to_string(), "Please provide at least one item when swapping.");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn subscription_quantities_can_be_updated(_app: Application) -> laravel::Result<()> {
    let (_, mut subscription) = subscribed_user(Subscription::STATUS_ACTIVE).await?;

    let http = client::fake().with(
        "sandbox-api.paddle.com/subscriptions/sub_123",
        paddle_subscription("active", json!([item("pri_123", "pro_123", 5)])),
    );

    subscription.increment_quantity(3, None).await?;

    http.assert_sent(|request| {
        sent_to(request, Method::PATCH, "subscriptions/sub_123")
            && request.data()
                == json!({
                    "items": [{ "price_id": "pri_123", "quantity": 5 }],
                    "proration_billing_mode": "prorated_next_billing_period",
                })
    });
    assert_eq!(subscription.items[0].quantity, 5);

    subscription.decrement_quantity(10, Some("pri_123")).await?;
    assert_eq!(subscription.items[0].quantity, 1);

    subscription.prorate_immediately().update_quantity(4, None).await?;
    http.assert_sent(|request| {
        request.data()
            == json!({
                "items": [{ "price_id": "pri_123", "quantity": 4 }],
                "proration_billing_mode": "prorated_immediately",
            })
    });

    subscription.increment_and_invoice(1, None).await?;
    http.assert_sent(|request| {
        request.data()
            == json!({
                "items": [{ "price_id": "pri_123", "quantity": 5 }],
                "proration_billing_mode": "prorated_immediately",
            })
    });

    let error = subscription.update_quantity(0, None).await.unwrap_err();
    assert_eq!(error.to_string(), "Quantities of zero are not allowed.");

    // A subscription with several prices needs the price...
    create!(SubscriptionItem {
        subscription_id: subscription.id,
        product_id: "pro_456",
        price_id: "pri_456",
        status: "active",
        quantity: 1,
    })
    .await?;

    let error = subscription.increment_quantity(1, None).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "Please provide a price when retrieving an item of a subscription with multiple prices."
    );

    subscription.increment_quantity(1, Some("pri_456")).await?;
    http.assert_sent(|request| {
        request.data()["items"]
            == json!([{ "price_id": "pri_123", "quantity": 5 }, { "price_id": "pri_456", "quantity": 2 }])
    });

    assert!(subscription.increment_quantity(1, Some("pri_unknown")).await.is_err());

    Ok(())
}

#[laravel::test(app = common::create)]
async fn subscriptions_can_be_paused_and_resumed(app: Application) -> laravel::Result<()> {
    let (_, mut subscription) = subscribed_user(Subscription::STATUS_ACTIVE).await?;
    app.freeze_second();

    let mut paused = paddle_subscription("active", json!([item("pri_123", "pro_123", 2)]));
    paused["data"]["scheduled_change"] =
        json!({ "action": "pause", "effective_at": "2027-01-01T00:00:00Z", "resume_at": null });

    let http = client::fake()
        .with("sandbox-api.paddle.com/subscriptions/sub_123/pause", paused)
        .with(
            "sandbox-api.paddle.com/subscriptions/sub_123",
            paddle_subscription("active", json!([item("pri_123", "pro_123", 2)])),
        );

    let until: Timestamp = "2027-02-01T12:00:00Z".parse().unwrap();
    subscription.pause_until(until).await?;

    http.assert_sent(|request| {
        sent_to(request, Method::POST, "subscriptions/sub_123/pause")
            && request.data()
                == json!({ "effective_from": "next_billing_period", "resume_at": "2027-02-01T12:00:00+00:00" })
    });

    assert_eq!(subscription.paused_at, Some("2027-01-01T00:00:00Z".parse().unwrap()));
    assert!(subscription.on_paused_grace_period());

    // A subscription waiting to pause is resumed by clearing the scheduled change...
    subscription.resume(None).await?;

    http.assert_sent(|request| {
        sent_to(request, Method::PATCH, "subscriptions/sub_123")
            && request.data() == json!({ "scheduled_change": null })
    });
    assert_eq!(subscription.paused_at, None);

    let error = subscription.resume(None).await.unwrap_err();
    assert_eq!(error.to_string(), "Cannot resume a subscription that is not paused.");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn paused_subscriptions_can_be_resumed(_app: Application) -> laravel::Result<()> {
    let (_, mut subscription) = subscribed_user(Subscription::STATUS_ACTIVE).await?;

    let mut paused = paddle_subscription("paused", json!([item("pri_123", "pro_123", 2)]));
    paused["data"]["paused_at"] = json!("2026-12-02T10:00:00Z");

    let http = client::fake()
        .with("sandbox-api.paddle.com/subscriptions/sub_123/pause", paused)
        .with(
            "sandbox-api.paddle.com/subscriptions/sub_123/resume",
            paddle_subscription("active", json!([item("pri_123", "pro_123", 2)])),
        );

    subscription.pause_now().await?;

    http.assert_sent(|request| request.data() == json!({ "effective_from": "immediately", "resume_at": null }));
    assert!(subscription.paused());
    assert_eq!(subscription.paused_at, Some("2026-12-02T10:00:00Z".parse().unwrap()));

    let resume_at: Timestamp = "2027-03-01T00:00:00Z".parse().unwrap();
    subscription.resume(Some(resume_at)).await?;

    http.assert_sent(|request| {
        sent_to(request, Method::POST, "subscriptions/sub_123/resume")
            && request.data() == json!({ "effective_from": "2027-03-01T00:00:00+00:00" })
    });
    assert!(subscription.active());
    assert_eq!(subscription.paused_at, None);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn subscriptions_can_be_canceled(app: Application) -> laravel::Result<()> {
    let (_, mut subscription) = subscribed_user(Subscription::STATUS_ACTIVE).await?;
    app.freeze_second();

    let mut scheduled = paddle_subscription("active", json!([]));
    scheduled["data"]["scheduled_change"] = json!({ "action": "cancel", "effective_at": "2027-01-01T00:00:00Z" });

    let http = client::fake()
        .with("sandbox-api.paddle.com/subscriptions/sub_123/cancel", scheduled)
        .with(
            "sandbox-api.paddle.com/subscriptions/sub_123",
            paddle_subscription("active", json!([])),
        );

    subscription.cancel(false).await?;

    http.assert_sent(|request| {
        sent_to(request, Method::POST, "subscriptions/sub_123/cancel")
            && request.data() == json!({ "effective_from": "next_billing_period" })
    });
    assert_eq!(subscription.ends_at, Some("2027-01-01T00:00:00Z".parse().unwrap()));
    assert!(subscription.on_grace_period());
    assert!(subscription.valid());

    subscription.stop_cancelation().await?;

    http.assert_sent(|request| {
        sent_to(request, Method::PATCH, "subscriptions/sub_123")
            && request.data() == json!({ "scheduled_change": null })
    });
    assert_eq!(subscription.ends_at, None);

    let reloaded = Subscription::find(subscription.id).await?.unwrap();
    assert_eq!(reloaded.ends_at, None);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn subscriptions_can_be_canceled_now(_app: Application) -> laravel::Result<()> {
    let (_, mut subscription) = subscribed_user(Subscription::STATUS_TRIALING).await?;
    subscription
        .update()
        .trial_ends_at("2027-01-01T00:00:00Z".parse::<Timestamp>().unwrap())
        .await?;

    let mut canceled = paddle_subscription("canceled", json!([]));
    canceled["data"]["canceled_at"] = json!("2026-12-02T10:00:00Z");

    let http = client::fake().with("sandbox-api.paddle.com/subscriptions/sub_123/cancel", canceled);

    subscription.cancel_now().await?;

    http.assert_sent(|request| request.data() == json!({ "effective_from": "immediately" }));
    assert!(subscription.canceled());
    assert_eq!(subscription.ends_at, Some("2026-12-02T10:00:00Z".parse().unwrap()));
    assert_eq!(subscription.trial_ends_at, None);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn trials_can_be_extended_and_ended(_app: Application) -> laravel::Result<()> {
    let (_, mut subscription) = subscribed_user(Subscription::STATUS_TRIALING).await?;

    let mut extended = paddle_subscription("trialing", json!([item("pri_123", "pro_123", 2)]));
    extended["data"]["next_billed_at"] = json!("2027-01-15T00:00:00Z");

    let http = client::fake()
        .with(
            "sandbox-api.paddle.com/subscriptions/sub_123/activate",
            paddle_subscription("active", json!([item("pri_123", "pro_123", 2)])),
        )
        .with("sandbox-api.paddle.com/subscriptions/sub_123", extended);

    subscription
        .extend_trial("2027-01-15T00:00:00Z".parse().unwrap())
        .await?;

    http.assert_sent(|request| {
        sent_to(request, Method::PATCH, "subscriptions/sub_123")
            && request.data()
                == json!({ "next_billed_at": "2027-01-15T00:00:00+00:00", "proration_billing_mode": "do_not_bill" })
    });
    assert_eq!(
        subscription.trial_ends_at,
        Some("2027-01-15T00:00:00Z".parse().unwrap())
    );

    subscription.activate().await?;

    http.assert_sent(|request| {
        sent_to(request, Method::POST, "subscriptions/sub_123/activate") && request.body().is_empty()
    });
    assert!(subscription.active());
    assert_eq!(subscription.trial_ends_at, None);

    subscription
        .proration(ProrationBehavior::FullImmediately)
        .anchor_billing_cycle_on("2027-02-01T00:00:00Z".parse().unwrap())
        .await?;

    http.assert_sent(|request| {
        request.data()
            == json!({ "next_billed_at": "2027-02-01T00:00:00+00:00", "proration_billing_mode": "full_immediately" })
    });

    Ok(())
}

#[laravel::test(app = common::create)]
async fn subscriptions_can_charge_one_time_items(_app: Application) -> laravel::Result<()> {
    let (_, mut subscription) = subscribed_user(Subscription::STATUS_ACTIVE).await?;

    let http = client::fake().with(
        "sandbox-api.paddle.com/subscriptions/sub_123/charge",
        paddle_subscription("active", json!([])),
    );

    subscription.charge([("pri_setup", 2)], false).await?;

    http.assert_sent(|request| {
        sent_to(request, Method::POST, "subscriptions/sub_123/charge")
            && request.data()
                == json!({ "effective_from": "next_billing_period", "items": [{ "price_id": "pri_setup", "quantity": 2 }] })
    });

    subscription.charge_and_invoice("pri_setup").await?;

    http.assert_sent(|request| request.data()["effective_from"] == "immediately");

    let error = subscription.charge(Vec::<&str>::new(), true).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "Please provide at least one item when charging one-time."
    );

    Ok(())
}

#[laravel::test(app = common::create)]
async fn subscriptions_read_paddle_urls_and_payments(_app: Application) -> laravel::Result<()> {
    let (user, subscription) = subscribed_user(Subscription::STATUS_ACTIVE).await?;

    let mut with_next = paddle_subscription("active", json!([]));
    with_next["data"]["next_transaction"] = json!({
        "billing_period": { "starts_at": "2027-01-01T00:00:00Z", "ends_at": "2027-02-01T00:00:00Z" },
        "details": { "totals": { "grand_total": "1999", "currency_code": "USD" } },
    });

    let http = client::fake()
        .with(
            "sandbox-api.paddle.com/subscriptions/sub_123?include=next_transaction",
            with_next,
        )
        .with(
            "sandbox-api.paddle.com/subscriptions/sub_123/update-payment-method-transaction",
            json!({ "data": { "id": "txn_update" } }),
        )
        .with(
            "sandbox-api.paddle.com/subscriptions/sub_123",
            paddle_subscription("active", json!([])),
        );

    assert_eq!(
        subscription.payment_method_update_url().await?,
        "https://sandbox-buyer-portal.paddle.com/update"
    );
    assert_eq!(
        subscription.cancel_url().await?,
        "https://sandbox-buyer-portal.paddle.com/cancel"
    );
    assert_eq!(
        subscription.payment_method_update_transaction().await?["id"],
        "txn_update"
    );

    let next = subscription.next_payment().await?.unwrap();
    assert_eq!(next.amount(), "$19.99");
    assert_eq!(next.raw_amount(), "1999");
    assert_eq!(next.date(), "2027-01-01T00:00:00Z".parse::<Timestamp>().unwrap());

    http.assert_sent(|request| request.url() == format!("{API}/subscriptions/sub_123?include=next_transaction"));

    assert!(subscription.last_payment().await?.is_none());

    for (paddle_id, billed_at) in [("txn_1", "2026-10-01T00:00:00Z"), ("txn_2", "2026-11-01T00:00:00Z")] {
        Transaction::create()
            .billable_type("user")
            .billable_id(user.id)
            .paddle_id(paddle_id)
            .paddle_subscription_id(Some("sub_123".to_owned()))
            .status("completed")
            .total("4999")
            .tax("0")
            .currency("EUR")
            .billed_at(billed_at.parse::<Timestamp>().unwrap())
            .await?;
    }

    let last = subscription.last_payment().await?.unwrap();
    assert_eq!(last.amount(), "€49.99");
    assert_eq!(last.date(), "2026-11-01T00:00:00Z".parse::<Timestamp>().unwrap());
    assert_eq!(
        serde_json::to_value(&last)?,
        json!({ "amount": "€49.99", "currency": "EUR", "date": "2026-11-01T00:00:00Z" })
    );

    assert_eq!(subscription.transactions().count().await?, 2);
    assert_eq!(
        user.transactions()
            .first()
            .await?
            .map(|transaction| transaction.paddle_id),
        Some("txn_2".to_owned())
    );

    let redirect = subscription.redirect_to_cancel().await?;
    let _ = redirect;

    Ok(())
}
