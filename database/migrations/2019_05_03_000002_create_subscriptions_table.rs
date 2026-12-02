use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("subscriptions", |table| {
            table.id();
            table.morphs("billable");
            table.string("type");
            table.string("paddle_id").unique();
            table.string("status");
            table.timestamp("trial_ends_at").nullable();
            table.timestamp("paused_at").nullable();
            table.timestamp("ends_at").nullable();
            table.timestamps();
        })
        .await
}
