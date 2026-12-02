//! A test binary of its own, because the custom formatter is global like Cashier Paddle's.

mod common;

use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_cashier_paddle::{Cashier, FormatOptions, Transaction};

#[laravel::test(app = common::create)]
async fn amounts_can_be_formatted_by_a_custom_formatter(_app: Application) -> laravel::Result<()> {
    Cashier::format_currency_using(|amount, currency, locale, options| {
        format!("{amount} {currency} {locale:?} {:?}", options.min_fraction_digits)
    });

    assert_eq!(
        Cashier::format_amount(5, "EUR", Some("de"), &FormatOptions::min_fraction_digits(0)),
        "5 EUR Some(\"de\") Some(0)"
    );

    let user = common::create_user("taylor@example.com").await?;
    let transaction = Transaction::create()
        .billable_type("user")
        .billable_id(user.id)
        .paddle_id("txn_1")
        .status("completed")
        .total("1210")
        .tax("210")
        .currency("EUR")
        .billed_at("2026-11-01T00:00:00Z".parse::<Timestamp>().unwrap())
        .await?;

    assert_eq!(transaction.formatted_total(), "1210 EUR None None");

    Cashier::forget_currency_formatter();

    assert_eq!(transaction.formatted_total(), "€12.10");

    Ok(())
}
