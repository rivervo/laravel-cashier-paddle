#![allow(dead_code)]

use laravel::foundation::ApplicationBuilder;
use laravel::model::{create, model};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_cashier_paddle::{Billable, CashierServiceProvider};

pub const WEBHOOK_SECRET: &str = "whsec_test_secret";

#[model]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl Billable for User {}

#[model]
pub struct Team {
    pub id: i64,
    pub name: String,
    pub billing_email: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl Billable for Team {
    fn paddle_email(&self) -> Option<String> {
        self.billing_email.clone()
    }
}

pub fn provider() -> CashierServiceProvider {
    CashierServiceProvider::new().billable::<User>().billable::<Team>()
}

pub fn configure() -> ApplicationBuilder {
    configure_with(provider())
}

laravel::db::migrations!(fn migrations = "tests/database/migrations");

pub fn configure_with(provider: CashierServiceProvider) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("DATABASE_URL", "sqlite::memory:"),
            ("PADDLE_API_KEY", "pdl_test_key"),
            ("PADDLE_SANDBOX", "true"),
            ("PADDLE_CLIENT_SIDE_TOKEN", "test_client_token"),
            ("PADDLE_WEBHOOK_SECRET", WEBHOOK_SECRET),
        ])
        .with_providers(|providers| {
            providers.add(provider);
        })
        .with_migrations(migrations())
        .refresh_database()
}

pub fn create() -> Application {
    configure().create()
}

pub async fn create_user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Taylor Otwell",
        email: email,
    })
    .await
}
