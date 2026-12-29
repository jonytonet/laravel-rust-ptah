use laravel::db::Transaction;

// A mesma tabela do ptah PHP (2024_01_04_000007): log imutavel (so created_at); a poda e o ptah:audit-prune.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_permission_audits").await? {
        return Ok(());
    }

    let driver = tx.driver();
    tx.schema()
        .create("ptah_permission_audits", |table| {
            table.id();
            table.big_integer("user_id").nullable().index();
            table.big_integer("company_id").nullable();
            table.string("resource_key").nullable();
            table.string("action").length(20);
            table.enumeration("result", ["granted", "denied"]).index();
            table.string("ip_address").length(45).nullable();
            table.text("user_agent").nullable();
            crate::dialect::ordered_json(table, driver, "context").nullable();
            table.timestamp("created_at").use_current().index();
            table.index(["user_id", "created_at"]);
            table.index(["result", "created_at"]);
        })
        .await
}
