use laravel::db::AnyTransaction;

// A mesma tabela do ptah PHP (2024_01_04_000003): paginas sao registros do sistema, sem lixeira.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_pages").await? {
        return Ok(());
    }

    tx.schema()
        .create("ptah_pages", |table| {
            table.id();
            table.string("slug").unique();
            table.string("name");
            table.string("description").nullable();
            table.string("route").nullable();
            table.string("icon").nullable();
            table.boolean("is_active").default(true).index();
            table.integer("sort_order").default(0);
            table.big_integer("created_by").nullable().index();
            table.big_integer("updated_by").nullable().index();
            table.timestamps();
        })
        .await
}
