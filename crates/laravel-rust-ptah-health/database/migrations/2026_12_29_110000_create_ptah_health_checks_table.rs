use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_health_checks").await? {
        return Ok(());
    }
    tx.schema()
        .create("ptah_health_checks", |table| {
            table.id();
            table.string("name").length(60).unique();
            table.string("label").length(120);
            table.string("status").length(20);
            table.text("message").nullable();
            table.timestamp("checked_at").nullable();
            table.timestamp("changed_at").nullable();
        })
        .await
}
