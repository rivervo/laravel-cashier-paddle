mod common;

use common::{Team, User, create_user};
use laravel::http::Method;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_cashier_paddle::{
    Billable, CashierError, CashierFake, Customer, PaddleError, Subscription, SubscriptionItem, billable_type,
};
use serde_json::{Value, json};

fn customers_response(email: &str) -> Value {
    json!([{ "id": "cus_123456789", "name": "Taylor Otwell", "email": email }])
}

async fn create_billable(trial_ends_at: Option<Timestamp>) -> laravel::Result<User> {
    let user = create_user("taylor@example.com").await?;
    let _cashier = CashierFake::fake::<User>().response("customers*", customers_response(&user.email));

    user.create_as_customer_with(json!({ "trial_ends_at": trial_ends_at }))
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

    Ok(user.subscription("main").await?.unwrap())
}

fn tomorrow() -> Timestamp {
    laravel::now().timestamp().checked_add(24.hours()).unwrap()
}

fn yesterday() -> Timestamp {
    laravel::now().timestamp().checked_sub(24.hours()).unwrap()
}

#[laravel::test(app = common::create)]
async fn billable_models_can_create_a_customer_record(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    let user = create_user("taylor@example.com").await?;
    let cashier = CashierFake::fake::<User>().response("customers*", customers_response(&user.email));
    let trial_ends_at = laravel::now().timestamp().checked_add(360.hours())?;

    let customer = user
        .create_as_customer_with(json!({ "trial_ends_at": trial_ends_at }))
        .await?;

    assert_eq!(customer.paddle_id, "cus_123456789");
    assert_eq!(customer.billable_type, "user");
    assert_eq!(customer.billable_id, user.id);
    assert_eq!(customer.trial_ends_at, Some(trial_ends_at));
    assert_eq!(user.trial_ends_at().await?, Some(trial_ends_at));
    assert!(user.on_generic_trial().await?);
    assert!(user.on_trial().await?);

    cashier.http().assert_sent(|request| {
        request.method() == Method::GET
            && request.url()
                == "https://sandbox-api.paddle.com/customers?status=active%2Carchived&email=taylor%40example.com"
            && request.has_header("authorization", "Bearer pdl_test_key")
            && request.has_header("paddle-version", "1")
    });

    // The customer is only created once...
    let again = user.create_as_customer().await?;
    assert_eq!(again.id, customer.id);
    cashier.http().assert_sent_count(1);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_customer_is_created_on_paddle_when_none_has_the_email(_app: Application) -> laravel::Result<()> {
    let user = create_user("taylor@example.com").await?;

    let http = client::fake()
        .with(
            "sandbox-api.paddle.com/customers?*",
            json!({ "data": [], "meta": { "pagination": {} } }),
        )
        .with(
            "sandbox-api.paddle.com/customers",
            json!({ "data": { "id": "ctm_new", "name": "Taylor Otwell", "email": "taylor@example.com" } }),
        )
        .prevent_stray_requests();

    let customer = user.create_as_customer().await?;

    assert_eq!(customer.paddle_id, "ctm_new");
    assert_eq!(customer.name, "Taylor Otwell");
    assert_eq!(customer.email, "taylor@example.com");

    http.assert_sent(|request| {
        request.method() == Method::POST
            && request.url() == "https://sandbox-api.paddle.com/customers"
            && request.data() == json!({ "name": "Taylor Otwell", "email": "taylor@example.com" })
    });

    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_customer_needs_an_email(_app: Application) -> laravel::Result<()> {
    let team = create!(Team { name: "Laravel" }).await?;
    let _http = client::fake().prevent_stray_requests();

    let error = team.create_as_customer().await.unwrap_err();

    assert_eq!(
        error.downcast_ref::<CashierError>(),
        Some(&CashierError::Logic(
            "Unable to create Paddle customer without an email.".into()
        ))
    );

    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_paddle_customer_can_only_belong_to_one_billable(_app: Application) -> laravel::Result<()> {
    create_billable(None).await?;
    let other = create_user("other@example.com").await?;
    let _cashier = CashierFake::fake::<User>().response("customers*", customers_response("other@example.com"));

    let error = other.create_as_customer().await.unwrap_err();

    assert_eq!(
        error.to_string(),
        "The Paddle customer [cus_123456789] already exists in the database."
    );

    Ok(())
}

#[laravel::test(app = common::create)]
async fn paddle_errors_become_paddle_errors(_app: Application) -> laravel::Result<()> {
    let user = create_user("taylor@example.com").await?;
    let _http = client::fake().with(
        "sandbox-api.paddle.com/customers*",
        json!({
            "error": {
                "type": "request_error",
                "code": "bad_request",
                "detail": "Invalid request.",
                "errors": [{ "field": "email", "message": "invalid" }],
            },
        }),
    );

    let error = user.create_as_customer().await.unwrap_err();
    let paddle = error.downcast_ref::<PaddleError>().expect("a Paddle error");

    assert_eq!(
        paddle.to_string(),
        r#"Paddle API error 'Invalid request.' occurred with validation errors ([{"field":"email","message":"invalid"}])"#
    );
    assert_eq!(paddle.error()["code"], "bad_request");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn billable_models_without_a_customer_record_can_still_use_some_methods(
    _app: Application,
) -> laravel::Result<()> {
    let user = create_user("taylor@example.com").await?;

    assert!(!user.on_trial().await?);
    assert!(!user.on_generic_trial().await?);
    assert!(!user.on_price("pri_123").await?);
    assert!(!user.subscribed("default").await?);
    assert!(!user.subscribed_to_price(["pri_123"], "default").await?);
    assert!(user.subscriptions().get().await?.is_empty());
    assert!(user.transactions().get().await?.is_empty());
    assert!(user.subscription("default").await?.is_none());
    assert!(user.trial_ends_at().await?.is_none());

    Ok(())
}

#[laravel::test(app = common::create)]
async fn trial_ends_at_works_if_the_generic_trial_is_expired(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    let ends_at = yesterday();
    let user = create_billable(Some(ends_at)).await?;

    assert_eq!(user.trial_ends_at().await?, Some(ends_at));
    assert!(!user.on_generic_trial().await?);
    assert!(user.has_expired_generic_trial().await?);
    assert!(user.has_expired_trial().await?);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn customers_can_perform_subscription_checks(_app: Application) -> laravel::Result<()> {
    let user = create_billable(None).await?;
    let subscription = create_subscription(&user, Subscription::STATUS_ACTIVE).await?;

    assert!(user.subscribed("main").await?);
    assert!(!user.subscribed("default").await?);
    assert!(!user.subscribed_to_price(["pri_123456789"], "default").await?);
    assert!(user.subscribed_to_price(["pri_123456789"], "main").await?);
    assert!(user.subscribed_with_price("main", Some("pri_123456789")).await?);
    assert!(!user.subscribed_with_price("main", Some("pri_987")).await?);
    assert!(user.on_price("pri_123456789").await?);
    assert!(!user.on_price("pri_987").await?);
    assert!(user.on_product("pro_123456789").await?);
    assert!(!user.on_trial_for("main", None).await?);
    assert!(!user.on_generic_trial().await?);

    assert!(subscription.valid());
    assert!(subscription.active());
    assert!(subscription.recurring());
    assert!(!subscription.on_trial());
    assert!(!subscription.paused());
    assert!(!subscription.on_grace_period());
    assert!(!subscription.canceled());

    Ok(())
}

#[laravel::test(app = common::create)]
async fn customers_can_check_if_they_are_on_a_generic_trial(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    let ends_at = tomorrow();
    let user = create_billable(Some(ends_at)).await?;

    assert!(user.on_generic_trial().await?);
    assert!(user.on_trial().await?);
    assert!(!user.on_trial_for("main", None).await?);
    assert_eq!(user.trial_ends_at().await?, Some(ends_at));

    // A subscription doesn't hide the generic trial...
    let subscription = create_subscription(&user, Subscription::STATUS_ACTIVE).await?;

    assert!(user.on_trial().await?);
    assert!(!subscription.on_trial());
    assert_eq!(user.trial_ends_at().await?, Some(ends_at));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn customers_can_check_if_their_subscription_is_on_trial(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    let user = create_billable(None).await?;
    let mut subscription = create_subscription(&user, Subscription::STATUS_TRIALING).await?;
    let ends_at = tomorrow();
    subscription.update().trial_ends_at(ends_at).await?;

    assert!(user.subscribed("main").await?);
    assert!(user.on_price("pri_123456789").await?);
    assert!(user.on_trial_for("main", None).await?);
    assert!(user.on_trial_for("main", Some("pri_123456789")).await?);
    assert!(!user.on_trial_for("main", Some("pri_987")).await?);
    assert!(!user.on_generic_trial().await?);
    assert_eq!(user.trial_ends_at_for("main").await?, Some(ends_at));

    assert!(subscription.valid());
    assert!(!subscription.active());
    assert!(subscription.on_trial());
    assert!(!subscription.has_expired_trial());

    Ok(())
}

#[laravel::test(app = common::create)]
async fn customers_can_check_their_grace_periods_and_pauses(_app: Application) -> laravel::Result<()> {
    let user = create_billable(None).await?;
    let mut subscription = create_subscription(&user, Subscription::STATUS_ACTIVE).await?;

    subscription.update().ends_at(tomorrow()).await?;
    assert!(subscription.valid());
    assert!(subscription.on_grace_period());
    assert!(!subscription.recurring());

    subscription
        .update()
        .status(Subscription::STATUS_CANCELED)
        .ends_at(yesterday())
        .await?;
    assert!(!subscription.valid());
    assert!(subscription.canceled());
    assert!(!subscription.on_grace_period());

    subscription
        .update()
        .status(Subscription::STATUS_PAUSED)
        .ends_at(None::<Timestamp>)
        .await?;
    assert!(!subscription.valid());
    assert!(subscription.paused());

    subscription
        .update()
        .status(Subscription::STATUS_ACTIVE)
        .paused_at(tomorrow())
        .await?;
    assert!(subscription.valid());
    assert!(subscription.on_paused_grace_period());
    assert!(!subscription.paused());

    Ok(())
}

#[laravel::test(app = common::create)]
async fn subscriptions_can_be_queried_with_their_scopes(_app: Application) -> laravel::Result<()> {
    let user = create_billable(None).await?;
    let mut subscription = create_subscription(&user, Subscription::STATUS_ACTIVE).await?;

    let count = async |condition| Subscription::query().filter(condition).count().await;

    assert_eq!(count(Subscription::where_valid()).await?, 1);
    assert_eq!(count(Subscription::where_active()).await?, 1);
    assert_eq!(count(Subscription::where_recurring()).await?, 1);
    assert_eq!(count(Subscription::where_not_canceled()).await?, 1);
    assert_eq!(count(Subscription::where_not_on_trial()).await?, 1);
    assert_eq!(count(Subscription::where_on_trial()).await?, 0);
    assert_eq!(count(Subscription::where_on_grace_period()).await?, 0);

    subscription.update().ends_at(tomorrow()).await?;

    assert_eq!(count(Subscription::where_on_grace_period()).await?, 1);
    assert_eq!(count(Subscription::where_not_on_grace_period()).await?, 0);
    assert_eq!(count(Subscription::where_recurring()).await?, 0);

    subscription
        .update()
        .status(Subscription::STATUS_PAST_DUE)
        .paused_at(tomorrow())
        .trial_ends_at(yesterday())
        .await?;

    assert_eq!(count(Subscription::where_past_due()).await?, 1);
    assert_eq!(count(Subscription::where_valid()).await?, 0);
    assert_eq!(count(Subscription::where_on_paused_grace_period()).await?, 1);
    assert_eq!(count(Subscription::where_expired_trial()).await?, 1);

    Ok(())
}

fn past_due_stays_active() -> Application {
    common::configure()
        .with_config(|config, _| {
            config
                .section_mut::<laravel_cashier_paddle::CashierConfig>()
                .deactivate_past_due = false;
        })
        .create()
}

#[laravel::test(app = past_due_stays_active)]
async fn past_due_subscriptions_can_stay_active(_app: Application) -> laravel::Result<()> {
    let user = create_billable(None).await?;
    let subscription = create_subscription(&user, Subscription::STATUS_PAST_DUE).await?;

    assert!(subscription.valid());
    assert!(user.subscribed("main").await?);
    assert_eq!(
        Subscription::query()
            .filter(Subscription::where_valid())
            .count()
            .await?,
        1
    );

    Ok(())
}

#[laravel::test(app = common::create)]
async fn customers_belong_to_their_billable_model(_app: Application) -> laravel::Result<()> {
    let user = create_billable(None).await?;
    let customer = user.customer().await?.unwrap();

    assert_eq!(customer.billable::<User>().await?.map(|user| user.id), Some(user.id));
    assert!(customer.billable::<Team>().await?.is_none());

    assert_eq!(
        laravel_cashier_paddle::Cashier::find_billable::<User>("cus_123456789")
            .await?
            .map(|user| user.id),
        Some(user.id)
    );
    assert!(
        laravel_cashier_paddle::Cashier::find_billable::<User>("cus_unknown")
            .await?
            .is_none()
    );

    assert!(Customer::query().count().await? == 1);

    Ok(())
}
