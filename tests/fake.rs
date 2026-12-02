mod common;

use common::{User, create_user};
use laravel::testing::prelude::*;
use laravel_cashier_paddle::{Billable, CashierFake, PaddleError};
use serde_json::json;

#[laravel::test(app = common::create)]
async fn the_fake_answers_the_endpoints_it_fakes(_app: Application) -> laravel::Result<()> {
    let user = create_user("taylor@example.com").await?;

    let cashier = CashierFake::fake::<User>()
        .response(
            "customers*",
            json!([{ "id": "ctm_1", "name": "Taylor Otwell", "email": "taylor@example.com" }]),
        )
        .error("pricing-preview", "Price not found.");

    let customer = user.create_as_customer().await?;
    assert_eq!(customer.paddle_id, "ctm_1");

    let error = user.preview_prices("pri_unknown", json!({})).await.unwrap_err();
    assert_eq!(
        error.downcast_ref::<PaddleError>().map(ToString::to_string),
        Some("Paddle API error 'Price not found.' occurred".to_owned())
    );

    // A later response for the same endpoint replaces the earlier one...
    let cashier = cashier.endpoint(
        "pricing-preview",
        json!({ "data": { "details": { "line_items": [] } } }),
    );

    assert!(user.preview_prices("pri_123", json!({})).await?.is_empty());

    assert_eq!(
        CashierFake::formatted_api_url("/customers"),
        "https://sandbox-api.paddle.com/customers"
    );

    cashier.http().assert_sent_count(3);

    Ok(())
}
