use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_webhooks").await? {
        return Ok(());
    }
    tx.schema()
        .create("ptah_webhooks", |table| {
            table.id();
            table.big_integer("company_id").nullable().index();
            table.string("name").length(120);
            table.string("url").length(500);
            table.text("screens").nullable();
            table.boolean("on_created").default(true);
            table.boolean("on_updated").default(true);
            table.boolean("on_deleted").default(true);
            table.text("secret");
            table.boolean("is_active").default(true);
            table.timestamps();
            table.soft_deletes();
        })
        .await
}
