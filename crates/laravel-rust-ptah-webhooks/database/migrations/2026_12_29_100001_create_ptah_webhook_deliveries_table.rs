use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_webhook_deliveries").await? {
        return Ok(());
    }
    tx.schema()
        .create("ptah_webhook_deliveries", |table| {
            table.id();
            table.big_integer("webhook_id").index();
            table.big_integer("company_id").nullable().index();
            table.string("event").length(20);
            table.string("screen").length(120);
            table.string("record_id").length(64);
            table.long_text("body");
            table.string("status").length(20).default("waiting");
            table.integer("attempts").default(0);
            table.integer("response_code").nullable();
            table.text("response").nullable();
            table.timestamp("next_attempt_at").nullable();
            table.timestamps();
            table.index(["status", "next_attempt_at"]);
        })
        .await
}
