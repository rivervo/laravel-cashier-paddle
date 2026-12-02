//! Tests against Paddle's sandbox. They are ignored by default; run them with the sandbox's keys:
//!
//! ```shell
//! PADDLE_SANDBOX_API_KEY=.. PADDLE_SANDBOX_PRICE_ID=pri_.. cargo test --test live -- --ignored --test-threads=1
//! ```
//!
//! They only ever call `sandbox-api.paddle.com`, and create at most one customer (with an
//! `@example.com` email, found again by later runs) and one transaction per run.

mod common;

use common::{User, create_user};
use laravel::testing::prelude::*;
use laravel_cashier_paddle::{Billable, Cashier, PaddleError, Subscription, billable_type};
use serde_json::json;

const EMAIL: &str = "cashier-paddle-rs@example.com";

fn sandbox() -> Application {
    let key = std::env::var("PADDLE_SANDBOX_API_KEY").expect("set PADDLE_SANDBOX_API_KEY to run the sandbox tests");

    common::configure()
        .with_envs([
            ("PADDLE_API_KEY", key.as_str()),
            ("PADDLE_AUTH_CODE", ""),
            ("PADDLE_SANDBOX", "true"),
        ])
        .create()
}

fn price_id() -> String {
    std::env::var("PADDLE_SANDBOX_PRICE_ID").expect("set PADDLE_SANDBOX_PRICE_ID to run the sandbox tests")
}

fn assert_sandbox() {
    assert_eq!(Cashier::api_url(), "https://sandbox-api.paddle.com");
}

#[laravel::test(app = sandbox)]
#[ignore = "calls Paddle's sandbox"]
async fn sandbox_customers_are_found_or_created(_app: Application) -> laravel::Result<()> {
    assert_sandbox();
    let user = create_user(EMAIL).await?;

    let customer = user.create_as_customer().await?;

    assert!(customer.paddle_id.starts_with("ctm_"), "{}", customer.paddle_id);
    assert_eq!(customer.email, EMAIL);
    assert_eq!(customer.billable_type, billable_type::<User>());

    let checkout = user.subscribe(price_id(), Subscription::DEFAULT_TYPE).await?;

    assert_eq!(checkout.options()["customer"]["id"], customer.paddle_id.as_str());
    assert_eq!(checkout.options()["customData"]["subscription_type"], "default");

    Ok(())
}

#[laravel::test(app = sandbox)]
#[ignore = "calls Paddle's sandbox"]
async fn sandbox_prices_can_be_previewed(_app: Application) -> laravel::Result<()> {
    assert_sandbox();

    let previews = Cashier::preview_prices(
        (price_id(), 2),
        json!({ "address": { "country_code": "US", "postal_code": "10021" } }),
    )
    .await?;

    assert_eq!(previews.len(), 1);

    let preview = &previews[0];
    assert_eq!(preview.price().get("id"), &json!(price_id()));
    assert!(!preview.raw_total().is_empty());
    assert!(!preview.total().is_empty());
    assert!(!preview.currency().is_empty());
    assert!(!preview.price().amount().is_empty());

    Ok(())
}

#[laravel::test(app = sandbox)]
#[ignore = "calls Paddle's sandbox"]
async fn sandbox_one_off_charges_create_a_transaction(_app: Application) -> laravel::Result<()> {
    assert_sandbox();
    let user = create_user(EMAIL).await?;

    let checkout = user.charge(500, "Cashier Paddle test charge", json!({})).await?;
    let transaction = checkout.get_transaction();

    assert!(
        transaction["id"].as_str().is_some_and(|id| id.starts_with("txn_")),
        "{transaction}"
    );
    assert_eq!(transaction["items"][0]["price"]["unit_price"]["amount"], "500");
    // As in Cashier Paddle, the transaction carries no customer; Paddle.js passes the checkout's...
    assert_eq!(
        checkout.get_customer().map(|customer| customer.paddle_id.clone()),
        user.customer().await?.map(|customer| customer.paddle_id)
    );

    Ok(())
}

#[laravel::test(app = sandbox)]
#[ignore = "calls Paddle's sandbox"]
async fn sandbox_errors_become_paddle_errors(_app: Application) -> laravel::Result<()> {
    assert_sandbox();

    let error = Cashier::api(
        laravel::http::Method::GET,
        "subscriptions/sub_01doesnotexist00000000000",
        None,
    )
    .await
    .unwrap_err();

    let paddle = error.downcast_ref::<PaddleError>().expect("a Paddle error");
    assert!(paddle.to_string().starts_with("Paddle API error '"), "{paddle}");
    assert!(paddle.error()["code"].is_string());

    Ok(())
}
