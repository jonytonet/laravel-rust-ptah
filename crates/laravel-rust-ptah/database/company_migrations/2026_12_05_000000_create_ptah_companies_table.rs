use laravel::db::Transaction;

// A mesma tabela do ptah PHP (2024_01_04_000000): as empresas vao de um para o outro sem conversao. So cria se faltar.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_companies").await? {
        return Ok(());
    }

    let driver = tx.driver();
    tx.schema()
        .create("ptah_companies", |table| {
            table.id();
            table.string("name");
            table.string("slug").unique();
            table.string("label").length(4).nullable();
            table.string("logo_path").nullable();
            table.string("email").nullable();
            table.string("phone").length(30).nullable();
            table.string("tax_id").length(50).nullable();
            table.string("tax_type").length(20).nullable();
            crate::dialect::ordered_json(table, driver, "address").nullable();
            crate::dialect::ordered_json(table, driver, "settings").nullable();
            table.boolean("is_default").default(false).index();
            table.boolean("is_active").default(true).index();
            table.big_integer("created_by").nullable();
            table.big_integer("updated_by").nullable();
            table.big_integer("deleted_by").nullable();
            table.timestamps();
            table.soft_deletes();
        })
        .await
}
