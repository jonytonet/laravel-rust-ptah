use laravel::db::Transaction;

// A mesma tabela do ptah PHP (2026_07_20_000000_create_ptah_exports_table): um pedido de
// exportacao em fila por linha. `payload` leva os ids ja filtrados e ordenados, as colunas e a
// ordem; o job so gera o arquivo a partir deles. So cria se faltar (um banco do PHP ja a tem).
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_exports").await? {
        return Ok(());
    }

    let driver = tx.driver();
    tx.schema()
        .create("ptah_exports", |table| {
            table.id();
            table.big_integer("user_id").index();
            table.big_integer("company_id").nullable();
            table.string("model");
            table.string("route").default("");
            table.string("format");
            table.string("status").default("queued");
            table.string("file_disk").nullable();
            table.string("file_path").nullable();
            table.integer("rows").nullable();
            crate::dialect::ordered_json(table, driver, "payload");
            table.text("error").nullable();
            table.timestamp("expires_at").nullable().index();
            table.timestamps();
            table.index(["user_id", "status"]);
        })
        .await
}
