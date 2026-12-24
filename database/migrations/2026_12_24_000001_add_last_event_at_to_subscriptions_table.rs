use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("subscriptions", |table| {
            table.timestamp("last_event_at").nullable();
        })
        .await
}
