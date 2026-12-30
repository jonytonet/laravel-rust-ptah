use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_health_events").await? {
        return Ok(());
    }
    tx.schema()
        .create("ptah_health_events", |table| {
            table.id();
            table.string("name").length(60);
            table.timestamp("started_at");
            table.timestamp("ended_at").nullable().index();
            table.text("message").nullable();
            table.text("detail").nullable();
            table.unique(["name", "started_at"]);
        })
        .await
}
