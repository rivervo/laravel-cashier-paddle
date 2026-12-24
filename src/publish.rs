//! The `cashier:publish` command, which copies Cashier's migrations and views into the
//! application: `vendor:publish --tag=cashier-migrations` and `--tag=cashier-views` in Cashier
//! Paddle.

use std::path::Path;

use laravel::console::{Console, command};

/// Cashier's migrations, by file name.
pub const MIGRATIONS: &[(&str, &str)] = &[
    (
        "2019_05_03_000001_create_customers_table.rs",
        include_str!("../database/migrations/2019_05_03_000001_create_customers_table.rs"),
    ),
    (
        "2019_05_03_000002_create_subscriptions_table.rs",
        include_str!("../database/migrations/2019_05_03_000002_create_subscriptions_table.rs"),
    ),
    (
        "2019_05_03_000003_create_subscription_items_table.rs",
        include_str!("../database/migrations/2019_05_03_000003_create_subscription_items_table.rs"),
    ),
    (
        "2019_05_03_000004_create_transactions_table.rs",
        include_str!("../database/migrations/2019_05_03_000004_create_transactions_table.rs"),
    ),
    (
        "2026_12_24_000001_add_last_event_at_to_subscriptions_table.rs",
        include_str!("../database/migrations/2026_12_24_000001_add_last_event_at_to_subscriptions_table.rs"),
    ),
];

/// Cashier's views, by path inside the `cashier` view namespace.
pub const VIEWS: &[(&str, &str)] = &[
    ("js.html", include_str!("../resources/views/js.html")),
    (
        "components/button.html",
        include_str!("../resources/views/components/button.html"),
    ),
    (
        "components/checkout.html",
        include_str!("../resources/views/components/checkout.html"),
    ),
];

/// Copy Cashier's migrations and views into the application, so you can customize them.
#[command("cashier:publish")]
pub async fn publish(
    /// Copy only the migrations, into `database/migrations`.
    #[arg(long)]
    migrations: bool,
    /// Copy only the views, into `resources/views/vendor/cashier`.
    #[arg(long)]
    views: bool,
    /// Overwrite files that already exist.
    #[arg(long)]
    force: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let config = laravel::config();
    let (all, base) = (!migrations && !views, &config.app.base_path);

    if migrations || all {
        let directory = base.join("database/migrations");
        copy(console, &directory, MIGRATIONS, force)?;
        console.info(
            "Register your copies instead of Cashier's: `CashierServiceProvider::new().ignore_migrations()`, \
             and touch `build.rs` or rebuild so `migrations!` sees the new files.",
        );
    }

    if views || all {
        let directory = config.app.resource_path("views/vendor/cashier");
        copy(console, &directory, VIEWS, force)?;
    }

    Ok(())
}

fn copy(console: &mut Console, directory: &Path, files: &[(&str, &str)], force: bool) -> laravel::Result<()> {
    for (name, contents) in files {
        let path = directory.join(name);

        if path.exists() && !force {
            console.warn(format!(
                "{} already exists; pass --force to overwrite it.",
                path.display()
            ));
            continue;
        }

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        std::fs::write(&path, contents)?;
        console.success(format!("Copied {}", path.display()));
    }

    Ok(())
}
