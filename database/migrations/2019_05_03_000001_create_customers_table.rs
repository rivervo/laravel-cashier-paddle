use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("customers", |table| {
            table.id();
            table.morphs("billable");
            table.string("paddle_id").unique();
            table.string("name");
            table.string("email");
            table.timestamp("trial_ends_at").nullable();
            table.timestamps();
        })
        .await
}
