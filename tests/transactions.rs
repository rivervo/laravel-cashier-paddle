mod common;

use common::{User, create_user};
use laravel::http::Method;
use laravel::http::client;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_cashier_paddle::{Adjustment, CashierError, Transaction};
use serde_json::{Value, json};

async fn transaction(user: &User, status: &str, invoice_number: Option<&str>) -> laravel::Result<Transaction> {
    Transaction::create()
        .billable_type("user")
        .billable_id(user.id)
        .paddle_id("txn_123")
        .paddle_subscription_id(None::<String>)
        .invoice_number(invoice_number.map(str::to_owned))
        .status(status)
        .total("1210")
        .tax("210")
        .currency("EUR")
        .billed_at("2026-11-01T00:00:00Z".parse::<Timestamp>().unwrap())
        .await
}

fn paddle_transaction() -> Value {
    json!({
        "data": {
            "id": "txn_123",
            "details": {
                "line_items": [
                    { "id": "txnitm_1", "price_id": "pri_123" },
                    { "id": "txnitm_2", "price_id": "pri_456" },
                ],
            },
        },
    })
}

#[laravel::test(app = common::create)]
async fn transactions_format_their_amounts(_app: Application) -> laravel::Result<()> {
    let user = create_user("taylor@example.com").await?;
    let transaction = transaction(&user, "completed", None).await?;

    assert_eq!(transaction.formatted_total(), "€12.10");
    assert_eq!(transaction.formatted_tax(), "€2.10");
    assert_eq!(transaction.billable::<User>().await?.map(|user| user.id), Some(user.id));
    assert!(transaction.subscription().await?.is_none());

    Ok(())
}

#[laravel::test(app = common::create)]
async fn transactions_can_be_refunded(_app: Application) -> laravel::Result<()> {
    let user = create_user("taylor@example.com").await?;
    let transaction = transaction(&user, "completed", None).await?;

    let http = client::fake()
        .with("sandbox-api.paddle.com/transactions/txn_123", paddle_transaction())
        .with(
            "sandbox-api.paddle.com/adjustments",
            json!({ "data": { "id": "adj_123" } }),
        );

    let adjustment = transaction.refund("Accidental charge", ()).await?;
    assert_eq!(adjustment["id"], "adj_123");

    http.assert_sent(|request| {
        request.method() == Method::POST
            && request.url() == "https://sandbox-api.paddle.com/adjustments"
            && request.data()
                == json!({
                    "action": "refund",
                    "transaction_id": "txn_123",
                    "reason": "Accidental charge",
                    "items": [
                        { "item_id": "txnitm_1", "type": "full" },
                        { "item_id": "txnitm_2", "type": "full" },
                    ],
                })
    });

    transaction
        .credit(
            "Goodwill",
            vec![Adjustment::full("pri_123"), Adjustment::partial("pri_456", 200)],
        )
        .await?;

    http.assert_sent(|request| {
        request.data()
            == json!({
                "action": "credit",
                "transaction_id": "txn_123",
                "reason": "Goodwill",
                "items": [
                    { "item_id": "txnitm_1", "type": "full" },
                    { "item_id": "txnitm_2", "type": "partial", "amount": "200" },
                ],
            })
    });

    transaction.refund("Partial", [("pri_456", "150")]).await?;

    http.assert_sent(|request| {
        request.data()["items"] == json!([{ "item_id": "txnitm_2", "type": "partial", "amount": "150" }])
    });

    let error = transaction.refund("Unknown", "pri_unknown").await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "Cannot find line items with price ID's `pri_unknown` for transaction `txn_123`."
    );

    Ok(())
}

#[laravel::test(app = common::create)]
async fn only_billed_or_completed_transactions_can_be_adjusted(_app: Application) -> laravel::Result<()> {
    let user = create_user("taylor@example.com").await?;
    let transaction = transaction(&user, "ready", None).await?;
    let _http = client::fake().prevent_stray_requests();

    let error = transaction.refund("Accidental charge", ()).await.unwrap_err();

    assert_eq!(
        error.downcast_ref::<CashierError>(),
        Some(&CashierError::Logic(
            "Only \"billed\" or \"completed\" transactions can be adjusted.".into()
        ))
    );

    Ok(())
}

#[laravel::test(app = common::create)]
async fn transactions_link_to_their_invoice(_app: Application) -> laravel::Result<()> {
    let user = create_user("taylor@example.com").await?;
    let http = client::fake().with(
        "sandbox-api.paddle.com/transactions/txn_123/invoice",
        json!({ "data": { "url": "https://paddle-invoices.example/invoice.pdf" } }),
    );

    let without_invoice = transaction(&user, "completed", None).await?;
    assert_eq!(without_invoice.invoice_pdf().await?, None);
    assert!(without_invoice.redirect_to_invoice_pdf().await.is_err());
    http.assert_nothing_sent();

    let mut with_invoice = without_invoice;
    with_invoice
        .update()
        .invoice_number(Some("2026-0001".to_owned()))
        .await?;

    assert_eq!(
        with_invoice.invoice_pdf().await?.as_deref(),
        Some("https://paddle-invoices.example/invoice.pdf")
    );
    assert!(with_invoice.redirect_to_invoice_pdf().await.is_ok());

    Ok(())
}
