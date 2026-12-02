use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("transactions", |table| {
            table.id();
            table.morphs("billable");
            table.string("paddle_id").unique();
            table.string("paddle_subscription_id").nullable().index();
            table.string("invoice_number").nullable();
            table.string("status");
            table.string("total");
            table.string("tax");
            table.string("currency").length(3);
            table.timestamp("billed_at");
            table.timestamps();
        })
        .await
}
