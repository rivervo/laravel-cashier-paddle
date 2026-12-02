mod common;

use std::path::PathBuf;
use std::sync::Mutex;

use common::{WEBHOOK_SECRET, provider};
use laravel::event;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::view::view;
use laravel_cashier_paddle::events::{SubscriptionCreated, WebhookHandled};
use laravel_cashier_paddle::paddle_js::{self, InlineCheckout};
use laravel_cashier_paddle::webhook::signature_header;
use laravel_cashier_paddle::{Checkout, Subscription};
use serde_json::{Value, json};

/// A fresh application base path with the given files.
fn base_path(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&base);

    for (path, contents) in files {
        let path = base.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    std::fs::create_dir_all(&base).unwrap();
    base
}

fn at(base: PathBuf) -> laravel::foundation::ApplicationBuilder {
    common::configure().with_config(move |config, _| {
        config.app.base_path = base.clone();
    })
}

fn with_page() -> Application {
    at(base_path(
        "with-page",
        &[(
            "resources/views/page.html",
            r#"{{ paddle_js(customer_id="ctm_1", nonce="n0nce") }}
{{ paddle_button(checkout, "Buy <now>", transaction_id=transaction_id, class="px-4", data_test="buy") }}
{{ paddle_checkout(checkout, id="frame", height=400, settings={"theme": "dark"}) }}"#,
        )],
    ))
    .create()
}

#[laravel::test(app = with_page)]
async fn templates_can_call_the_paddle_functions(_app: Application) -> laravel::Result<()> {
    let checkout = Checkout::guest(("pri_123", 2)).return_to("https://example.com/thanks");

    let html = view(
        "page",
        laravel::view::data! { checkout => checkout, transaction_id => "txn_1" },
    )
    .render()?
    .into_string();

    assert!(
        html.contains(r#"<script src="https://cdn.paddle.com/paddle/v2/paddle.js" nonce="n0nce"></script>"#),
        "{html}"
    );
    assert!(html.contains("Paddle.Environment.set('sandbox');"), "{html}");
    assert!(
        html.contains(r#"Paddle.Initialize({"token":"test_client_token"});"#),
        "{html}"
    );

    assert!(html.contains("data-transaction-id='txn_1'"), "{html}");
    assert!(html.contains("data-success-url='https://example.com/thanks'"), "{html}");
    assert!(html.contains(r#"class="paddle_button px-4" data-test="buy""#), "{html}");
    assert!(html.contains("Buy &lt;now&gt;"), "{html}");

    assert!(html.contains(r#"<div class="frame"></div>"#), "{html}");
    assert!(html.contains(r#""frameTarget":"frame""#), "{html}");
    assert!(html.contains(r#""frameInitialHeight":400"#), "{html}");
    assert!(html.contains(r#""theme":"dark""#), "{html}");
    assert!(
        html.contains(r#""items":[{"priceId":"pri_123","quantity":2}]"#),
        "{html}"
    );

    Ok(())
}

fn with_overridden_views() -> Application {
    at(base_path(
        "with-overridden-views",
        &[(
            "resources/views/vendor/cashier/components/checkout.html",
            "<section id=\"{{ class }}\">custom {{ options.settings.frameTarget }}</section>",
        )],
    ))
    .create()
}

#[laravel::test(app = with_overridden_views)]
async fn applications_can_override_cashiers_views(_app: Application) -> laravel::Result<()> {
    let checkout = Checkout::guest("pri_123");

    let html = InlineCheckout::new(&checkout).render()?.into_string();

    assert_eq!(
        html,
        "<section id=\"paddle-checkout-container\">custom paddle-checkout-container</section>"
    );

    // The views it doesn't override stay Cashier's...
    let button = paddle_js::button(&checkout, &[], "Buy")?.into_string();
    assert!(button.contains("paddle_button"), "{button}");

    Ok(())
}

fn publishing() -> Application {
    at(base_path("publishing", &[])).create()
}

#[laravel::test(app = publishing)]
async fn migrations_and_views_can_be_published(app: Application) -> laravel::Result<()> {
    let base = app.config().app.base_path.clone();

    app.command("cashier:publish --views").await.assert_successful();

    assert!(base.join("resources/views/vendor/cashier/js.html").exists());
    assert!(
        base.join("resources/views/vendor/cashier/components/button.html")
            .exists()
    );
    assert!(!base.join("database/migrations").exists());

    app.command("cashier:publish").await.assert_successful();

    let migration =
        std::fs::read_to_string(base.join("database/migrations/2019_05_03_000002_create_subscriptions_table.rs"))?;
    assert!(migration.contains("table.string(\"paddle_id\").unique();"));

    // Published files aren't overwritten without --force...
    std::fs::write(base.join("resources/views/vendor/cashier/js.html"), "mine")?;

    app.command("cashier:publish --views")
        .await
        .assert_successful()
        .assert_error_output_contains("--force");
    assert_eq!(
        std::fs::read_to_string(base.join("resources/views/vendor/cashier/js.html"))?,
        "mine"
    );

    app.command("cashier:publish --views --force").await.assert_successful();
    assert_ne!(
        std::fs::read_to_string(base.join("resources/views/vendor/cashier/js.html"))?,
        "mine"
    );

    Ok(())
}

static BILLED: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static CREATED: Mutex<Vec<Value>> = Mutex::new(Vec::new());

fn with_handlers() -> Application {
    common::configure_with(
        provider()
            .webhook("transaction.billed", async |payload| {
                BILLED.lock().unwrap().push(payload);
                Ok(())
            })
            .webhook("subscription_created", async |payload| {
                CREATED.lock().unwrap().push(payload);
                Ok(())
            }),
    )
    .create()
}

async fn post(app: &Application, payload: Value) -> TestResponse {
    let content = payload.to_string();
    let signature = signature_header(&content, WEBHOOK_SECRET, laravel::now().timestamp().as_second());

    app.post("/paddle/webhook")
        .header("content-type", "application/json")
        .header("paddle-signature", signature)
        .body(content)
        .await
}

#[laravel::test(app = with_handlers)]
async fn applications_can_handle_more_webhooks(app: Application) -> laravel::Result<()> {
    let events = event::fake();

    post(
        &app,
        json!({ "event_type": "transaction.billed", "data": { "id": "txn_1" } }),
    )
    .await
    .assert_ok()
    .assert_see("Webhook Handled");

    assert_eq!(BILLED.lock().unwrap().last().unwrap()["data"]["id"], "txn_1");
    events.assert_dispatched::<WebhookHandled>();

    // A handler replaces Cashier's own handling of the same event...
    post(
        &app,
        json!({ "event_type": "subscription.created", "data": { "id": "sub_1", "customer_id": "ctm_1" } }),
    )
    .await
    .assert_ok();

    assert_eq!(CREATED.lock().unwrap().last().unwrap()["data"]["id"], "sub_1");
    assert_eq!(Subscription::query().count().await?, 0);
    events.assert_not_dispatched::<SubscriptionCreated<common::User>>();

    Ok(())
}

fn without_migrations() -> Application {
    common::configure_with(provider().ignore_migrations()).create()
}

#[laravel::test(app = without_migrations)]
async fn cashiers_migrations_can_be_ignored(_app: Application) -> laravel::Result<()> {
    assert!(Subscription::query().count().await.is_err());

    Ok(())
}
