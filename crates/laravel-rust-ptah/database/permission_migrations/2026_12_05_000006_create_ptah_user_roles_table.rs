use laravel::db::AnyTransaction;

// A mesma tabela do ptah PHP (2024_01_04_000006): sem FK para o usuario nem para a empresa; company_id nulo e global.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_user_roles").await? {
        return Ok(());
    }

    tx.schema()
        .create("ptah_user_roles", |table| {
            table.id();
            table.big_integer("user_id").index();
            table.foreign_id("role_id").references("ptah_roles").cascade_on_delete();
            table.big_integer("company_id").nullable().index();
            table.boolean("is_active").default(true).index();
            table.big_integer("created_by").nullable();
            table.big_integer("updated_by").nullable().index();
            table.big_integer("deleted_by").nullable().index();
            table.timestamps();
            table.soft_deletes();
            table.unique(["user_id", "role_id", "company_id"]).name("ptah_user_roles_unique");
            table.index(["user_id", "is_active"]);
        })
        .await
}
