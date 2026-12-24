//! Cashier's service provider.

use std::future::Future;

use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use serde_json::Value;

use crate::billable::Billable;
use crate::config::CashierConfig;
use crate::webhook::{Billables, WebhookHandlers, handle_webhook, verify_webhook_signature};

/// Registers Cashier's configuration, migrations, views, commands, and webhook route.
///
/// ```ignore
/// use laravel_cashier_paddle::CashierServiceProvider;
///
/// Application::configure()
///     .with_providers(|providers| {
///         providers.add(CashierServiceProvider::new().billable::<User>());
///     })
/// ```
#[derive(Clone)]
pub struct CashierServiceProvider {
    billables: Billables,
    handlers: WebhookHandlers,
    registers_migrations: bool,
}

impl Default for CashierServiceProvider {
    fn default() -> Self {
        Self {
            billables: Billables::default(),
            handlers: WebhookHandlers::default(),
            registers_migrations: true,
        }
    }
}

impl CashierServiceProvider {
    /// Creates the provider, without billable models.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers the billable model `B`, so webhooks for its customers update Cashier's tables and
    /// dispatch events that carry it.
    pub fn billable<B: Billable>(mut self) -> Self {
        self.billables.add::<B>();
        self
    }

    /// Handles webhooks of `event_type`, such as `transaction.billed`, with `handler`, which
    /// receives the webhook's payload. Cashier then dispatches `WebhookHandled` and responds with
    /// `Webhook Handled`.
    ///
    /// This is the `handleTransactionBilled` method of a `WebhookController` subclass in Cashier
    /// Paddle. A handler for an event type Cashier handles itself, such as
    /// `subscription.created`, replaces Cashier's handling.
    pub fn webhook<F, Fut>(mut self, event_type: &str, handler: F) -> Self
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        self.handlers.add(event_type, handler);
        self
    }

    /// Doesn't register Cashier's migrations, for an application that runs its own copies from
    /// `cashier:publish --migrations`.
    pub fn ignore_migrations(mut self) -> Self {
        self.registers_migrations = false;
        self
    }
}

laravel::db::migrations!(fn migrations = "database/migrations");

impl ServiceProvider for CashierServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.instance(self.billables.clone());
        app.instance(self.handlers.clone());

        if self.registers_migrations {
            app.migrations().add(migrations());
        }

        app.views().namespace("cashier", laravel::embed!("resources/views"));

        #[cfg(feature = "minijinja")]
        app.views().minijinja(crate::paddle_js::register_functions);

        app.discover(env!("CARGO_CRATE_NAME"));

        let config = app.config().section::<CashierConfig>().clone();

        if config.registers_routes {
            let prefix = format!("/{}", config.path.trim_matches('/'));
            let verifies_signatures = config.verifies_webhooks
                || config
                    .webhook_secret
                    .as_deref()
                    .is_some_and(|secret| !secret.is_empty());

            app.routing().routes(move |route| {
                route.prefix(&prefix).group(|route| {
                    let webhook = route.post("/webhook", handle_webhook);

                    if verifies_signatures {
                        webhook.middleware(verify_webhook_signature);
                    }
                });
            });
        }
    }
}
