//! Cashier's configuration section.

use laravel::config::Section;

/// Cashier's settings, read from the environment like `config/cashier.php`.
///
/// Every field may be changed in your application's `with_config` callback:
///
/// ```ignore
/// use laravel_cashier_paddle::CashierConfig;
///
/// Application::configure()
///     .with_config(|config, _| {
///         config.section_mut::<CashierConfig>().deactivate_past_due = false;
///     })
/// ```
#[derive(Debug, Clone, Section)]
pub struct CashierConfig {
    /// The Paddle seller ID, used by Paddle.js when no client-side token is set.
    #[env("PADDLE_SELLER_ID")]
    pub seller_id: Option<String>,

    /// The client-side token Paddle.js initializes with.
    #[env("PADDLE_CLIENT_SIDE_TOKEN")]
    pub client_side_token: Option<String>,

    /// The API key for Paddle's private endpoints. `PADDLE_AUTH_CODE` takes precedence over
    /// `PADDLE_API_KEY`, as in Cashier Paddle.
    #[env("PADDLE_AUTH_CODE", "PADDLE_API_KEY")]
    pub api_key: Option<String>,

    /// The Paddle Retain key, passed to Paddle.js as `pwAuth`.
    #[env("PADDLE_RETAIN_KEY")]
    pub retain_key: Option<String>,

    /// The secret that signs Paddle's webhooks. Without it, the webhook route rejects every
    /// request with a `403`, unless `verifies_webhooks` is turned off.
    #[env("PADDLE_WEBHOOK_SECRET")]
    pub webhook_secret: Option<String>,

    /// Whether the webhook route verifies `Paddle-Signature`. On by default; turn it off
    /// (`CASHIER_WEBHOOK_VERIFY=false`) only for local testing without a secret. A configured
    /// secret is always checked.
    #[env("CASHIER_WEBHOOK_VERIFY", default = true)]
    pub verifies_webhooks: bool,

    /// The URI prefix of Cashier's routes, such as the webhook route at `/paddle/webhook`.
    #[env("CASHIER_PATH", default = "paddle")]
    pub path: String,

    /// A full webhook URL to use instead of the built-in route, such as a tunnel for local
    /// testing.
    #[env("CASHIER_WEBHOOK")]
    pub webhook: Option<String>,

    /// The default currency of one-off charges.
    #[env("CASHIER_CURRENCY", default = "USD")]
    pub currency: String,

    /// The locale money values are formatted in.
    #[env("CASHIER_CURRENCY_LOCALE", default = "en")]
    pub currency_locale: String,

    /// Whether to call Paddle's sandbox instead of the live environment.
    #[env("PADDLE_SANDBOX", default = false)]
    pub sandbox: bool,

    /// Whether Cashier registers its webhook route. `Cashier::ignoreRoutes()` in Cashier Paddle.
    #[section(default = true)]
    pub registers_routes: bool,

    /// Whether past due subscriptions count as invalid.
    /// `Cashier::keepPastDueSubscriptionsActive()` in Cashier Paddle sets this to `false`.
    #[section(default = true)]
    pub deactivate_past_due: bool,
}

/// Returns the Cashier section of the application handling the current request, job, or command.
pub(crate) fn current() -> CashierConfig {
    laravel::config().section::<CashierConfig>().clone()
}

/// Returns whether past due subscriptions count as invalid in the current application.
pub(crate) fn deactivates_past_due() -> bool {
    laravel::config().section::<CashierConfig>().deactivate_past_due
}
