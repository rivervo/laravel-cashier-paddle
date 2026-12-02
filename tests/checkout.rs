mod common;

use common::{User, create_user};
use laravel::http::Method;
use laravel::http::client;
use laravel::testing::prelude::*;
use laravel_cashier_paddle::paddle_js::{self, InlineCheckout};
use laravel_cashier_paddle::{
    Billable, Cashier, CashierError, CashierFake, Checkout, Customer, FormatOptions, Item, billable_type,
};
use serde_json::json;

async fn customer() -> laravel::Result<(User, Customer)> {
    let user = create_user("taylor@example.com").await?;

    let customer = Customer::create()
        .billable_type(billable_type::<User>())
        .billable_id(user.id)
        .paddle_id("ctm_123")
        .name("Taylor Otwell")
        .email("taylor@example.com")
        .await?;

    Ok((user, customer))
}

#[laravel::test(app = common::create)]
async fn guest_checkouts_have_the_options_paddle_js_takes(_app: Application) {
    let checkout = Checkout::guest(["pri_123", "pri_456"]).return_to("https://example.com/thanks");

    assert_eq!(
        checkout.options(),
        json!({
            "settings": {
                "displayMode": "inline",
                "frameStyle": "width: 100%; background-color: transparent; border: none;",
                "successUrl": "https://example.com/thanks",
                "allowLogout": false,
            },
            "items": [
                { "priceId": "pri_123", "quantity": 1 },
                { "priceId": "pri_456", "quantity": 1 },
            ],
        })
    );

    assert_eq!(serde_json::to_value(&checkout).unwrap(), checkout.options());
    assert_eq!(checkout.get_return_url(), Some("https://example.com/thanks"));
    assert!(checkout.get_customer().is_none());
}

#[laravel::test(app = common::create)]
async fn billable_models_can_subscribe(_app: Application) -> laravel::Result<()> {
    let (user, _) = customer().await?;
    let _http = client::fake().prevent_stray_requests();

    let checkout = user.subscribe(("pri_123", 5), "swimming").await?;

    assert_eq!(
        checkout.options(),
        json!({
            "settings": {
                "displayMode": "inline",
                "frameStyle": "width: 100%; background-color: transparent; border: none;",
                "allowLogout": false,
            },
            "items": [{ "priceId": "pri_123", "quantity": 5 }],
            "customer": { "id": "ctm_123" },
            "customData": { "subscription_type": "swimming" },
        })
    );

    let error = checkout
        .custom_data(json!({ "subscription_type": "other" }))
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<CashierError>(),
        Some(&CashierError::Logic(
            "The subscription_type can not be overwritten.".into()
        ))
    );

    // Other custom data replaces the checkout's, as in Cashier Paddle...
    let checkout = user
        .checkout(json!({ "pri_123": 2, "pri_456": 1 }))
        .await?
        .custom_data(json!({ "team": 7 }))?;

    assert_eq!(
        checkout.get_items(),
        [
            json!({ "priceId": "pri_123", "quantity": 2 }),
            json!({ "priceId": "pri_456", "quantity": 1 })
        ]
    );
    assert_eq!(checkout.get_custom_data(), &json!({ "team": 7 }));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn one_off_charges_create_a_transaction(_app: Application) -> laravel::Result<()> {
    let (user, _) = customer().await?;
    let cashier = CashierFake::fake::<User>().response("transactions", json!({ "id": "txn_123", "status": "ready" }));

    let checkout = user
        .charge(
            1250,
            "T-shirt",
            json!({ "quantity": 2, "price": { "product": { "tax_category": "digital-goods" } } }),
        )
        .await?;

    cashier.http().assert_sent(|request| {
        request.method() == Method::POST
            && request.url() == "https://sandbox-api.paddle.com/transactions"
            && request.data()
                == json!({
                    "items": [{
                        "price": {
                            "description": "T-shirt Custom Price",
                            "unit_price": { "amount": "1250", "currency_code": "USD" },
                            "product": { "name": "T-shirt", "tax_category": "digital-goods" },
                        },
                        "quantity": 2,
                    }],
                })
    });

    assert_eq!(checkout.get_transaction()["id"], "txn_123");
    assert_eq!(
        checkout.get_customer().map(|customer| customer.paddle_id.as_str()),
        Some("ctm_123")
    );

    let html = paddle_js::button(&checkout, &[("class", "px-4"), ("id", "buy")], "Buy")?.into_string();
    assert!(html.contains("data-transaction-id='txn_123'"), "{html}");
    assert!(html.contains("data-customer-id='ctm_123'"), "{html}");
    assert!(html.contains("class=\"paddle_button px-4\" id=\"buy\""), "{html}");
    assert!(!html.contains("data-items"), "{html}");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn new_subscriptions_to_non_catalog_products(_app: Application) -> laravel::Result<()> {
    let (user, _) = customer().await?;
    let cashier = CashierFake::fake::<User>().response("transactions", json!({ "id": "txn_123" }));

    let checkout = user
        .new_subscription(999, "Gold", "default")
        .yearly()
        .quantity(3)
        .checkout(json!({ "frequency": 2 }))
        .await?;

    cashier.http().assert_sent(|request| {
        request.data()
            == json!({
                "items": [{
                    "price": {
                        "description": "Gold Yearly",
                        "unit_price": { "amount": "999", "currency_code": "USD" },
                        "product": { "name": "Gold", "tax_category": "standard" },
                        "billing_cycle": { "interval": "year", "frequency": 2 },
                    },
                    "quantity": 3,
                    "frequency": 2,
                }],
            })
    });

    assert_eq!(checkout.get_custom_data(), &json!({ "subscription_type": "default" }));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_paddle_js_scripts_initialize_paddle(_app: Application) -> laravel::Result<()> {
    let html = paddle_js::paddle_js(None, Some("abc"))?.into_string();

    assert!(html.contains("<script src=\"https://cdn.paddle.com/paddle/v2/paddle.js\" nonce=\"abc\"></script>"));
    assert!(html.contains("Paddle.Environment.set('sandbox');"));
    assert!(html.contains("Paddle.Initialize({\"token\":\"test_client_token\"});"));

    assert_eq!(paddle_js::seller(None), json!({ "token": "test_client_token" }));

    Ok(())
}

fn with_retain() -> Application {
    common::configure()
        .with_envs([
            ("PADDLE_RETAIN_KEY", "1234"),
            ("PADDLE_CLIENT_SIDE_TOKEN", ""),
            ("PADDLE_SELLER_ID", "5678"),
            ("PADDLE_SANDBOX", "false"),
        ])
        .create()
}

#[laravel::test(app = with_retain)]
async fn paddle_js_passes_the_retain_key_and_customer(_app: Application) -> laravel::Result<()> {
    let (_, customer) = customer().await?;

    assert_eq!(
        paddle_js::seller(Some(&customer)),
        json!({ "pwAuth": 1234, "seller": 5678, "pwCustomer": { "id": "ctm_123" } })
    );

    let html = paddle_js::paddle_js(Some(&customer), None)?.into_string();
    assert!(!html.contains("sandbox"));
    assert!(html.contains("<script src=\"https://cdn.paddle.com/paddle/v2/paddle.js\"></script>"));
    assert_eq!(Cashier::api_url(), "https://api.paddle.com");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn inline_checkouts_render_into_a_container(_app: Application) -> laravel::Result<()> {
    let (_, customer) = customer().await?;
    let checkout =
        Checkout::customer(customer, vec![Item::price("pri_123", 1)]).custom_data(json!({ "note": "</script>" }))?;

    let inline = InlineCheckout::new(&checkout)
        .id("checkout-frame")
        .height(500)
        .settings(json!({ "theme": "dark", "allowLogout": null }));

    assert_eq!(
        inline.options()["settings"],
        json!({
            "displayMode": "inline",
            "frameStyle": "width: 100%; background-color: transparent; border: none;",
            "frameTarget": "checkout-frame",
            "frameInitialHeight": 500,
            "theme": "dark",
        })
    );

    let html = inline.render()?.into_string();
    assert!(html.starts_with("<div class=\"checkout-frame\"></div>"), "{html}");
    assert!(html.contains("Paddle.Checkout.open({"), "{html}");
    assert!(!html.contains("</script>\""), "{html}");

    let button = paddle_js::button(&checkout, &[], "Subscribe")?.into_string();
    assert!(button.contains("data-items='[{"), "{button}");
    assert!(button.contains("\"priceId\":\"pri_123\""), "{button}");
    assert!(button.contains("data-custom-data='{"), "{button}");
    assert!(!button.contains("</script>"), "{button}");
    assert!(button.contains("class=\"paddle_button\""), "{button}");
    assert!(button.contains("Subscribe"), "{button}");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn prices_can_be_previewed(_app: Application) -> laravel::Result<()> {
    let (user, _) = customer().await?;

    let http = client::fake().with(
        "sandbox-api.paddle.com/pricing-preview",
        json!({
            "data": {
                "details": {
                    "line_items": [{
                        "price": {
                            "id": "pri_123",
                            "unit_price": { "amount": "1000", "currency_code": "EUR" },
                            "billing_cycle": { "interval": "month", "frequency": 1 },
                        },
                        "quantity": 1,
                        "formatted_totals": { "total": "€12.10", "subtotal": "€10.00", "tax": "€2.10" },
                        "totals": { "total": "1210", "subtotal": "1000", "tax": "210" },
                    }],
                },
            },
        }),
    );

    let previews = user
        .preview_prices("pri_123", json!({ "address": { "country_code": "BE" } }))
        .await?;

    http.assert_sent(|request| {
        request.data()
            == json!({
                "items": [{ "price_id": "pri_123", "quantity": 1 }],
                "address": { "country_code": "BE" },
                "customer_id": "ctm_123",
            })
    });

    let preview = &previews[0];
    assert_eq!(preview.total(), "€12.10");
    assert_eq!(preview.raw_total(), "1210");
    assert_eq!(preview.subtotal(), "€10.00");
    assert_eq!(preview.raw_subtotal(), "1000");
    assert_eq!(preview.tax(), "€2.10");
    assert!(preview.has_tax());
    assert_eq!(preview.currency(), "EUR");
    assert_eq!(preview.price().amount(), "€10.00");
    assert_eq!(preview.price().interval(), Some("month"));
    assert_eq!(preview.price().frequency(), Some(1));
    assert_eq!(preview.get("quantity"), &json!(1));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn amounts_can_be_formatted(_app: Application) {
    assert_eq!(
        Cashier::format_amount(1000, "usd", None, &FormatOptions::default()),
        "$10.00"
    );
    assert_eq!(
        Cashier::format_amount(1000, "USD", None, &FormatOptions::min_fraction_digits(0)),
        "$10"
    );
    assert!(Cashier::currency_uses_cents("USD"));
    assert!(!Cashier::currency_uses_cents("JPY"));
}

fn in_german() -> Application {
    common::configure()
        .with_env("CASHIER_CURRENCY_LOCALE", "de_DE")
        .create()
}

#[laravel::test(app = in_german)]
async fn amounts_are_formatted_in_the_configured_locale(_app: Application) {
    assert_eq!(
        Cashier::format_amount(123_456, "EUR", None, &FormatOptions::default()),
        "1.234,56\u{a0}€"
    );
    assert_eq!(
        Cashier::format_amount(123_456, "AZN", Some("az"), &FormatOptions::default()),
        "1.234,56\u{a0}₼"
    );
    assert_eq!(
        Cashier::format_amount(123_456, "RUB", Some("ru"), &FormatOptions::default()),
        "1\u{a0}234,56\u{a0}₽"
    );
}
