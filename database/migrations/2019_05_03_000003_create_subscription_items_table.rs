use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("subscription_items", |table| {
            table.id();
            table.foreign_id("subscription_id");
            table.string("product_id");
            table.string("price_id");
            table.string("status");
            table.integer("quantity");
            table.timestamps();

            table.unique(["subscription_id", "price_id"]);
        })
        .await
}
