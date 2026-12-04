use laravel::db::AnyTransaction;

// A mesma tabela do ptah PHP (2024_01_04_000001 + o deleted_by de 2024_01_05). So cria se faltar.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_departments").await? {
        return Ok(());
    }

    tx.schema()
        .create("ptah_departments", |table| {
            table.id();
            table.string("name");
            table.string("description").nullable();
            table.boolean("is_active").default(true).index();
            table.big_integer("created_by").nullable();
            table.big_integer("updated_by").nullable();
            table.big_integer("deleted_by").nullable().index();
            table.timestamps();
            table.soft_deletes();
        })
        .await
}
