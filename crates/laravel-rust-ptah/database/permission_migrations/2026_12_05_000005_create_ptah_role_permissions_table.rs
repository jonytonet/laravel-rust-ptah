use laravel::db::Transaction;

// A mesma tabela do ptah PHP (2024_01_04_000005): as quatro acoes de um role num objeto.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_role_permissions").await? {
        return Ok(());
    }

    let driver = tx.driver();
    tx.schema()
        .create("ptah_role_permissions", |table| {
            table.id();
            table.foreign_id("role_id").references("ptah_roles").cascade_on_delete();
            table.foreign_id("page_object_id").references("ptah_page_objects").cascade_on_delete();
            table.boolean("can_create").default(false);
            table.boolean("can_read").default(true);
            table.boolean("can_update").default(false);
            table.boolean("can_delete").default(false);
            crate::dialect::ordered_json(table, driver, "extra").nullable();
            table.big_integer("created_by").nullable();
            table.big_integer("updated_by").nullable();
            table.big_integer("deleted_by").nullable().index();
            table.timestamps();
            table.soft_deletes();
            table.unique(["role_id", "page_object_id"]);
        })
        .await
}
