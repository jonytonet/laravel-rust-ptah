use laravel::db::AnyTransaction;

// A mesma tabela do ptah PHP (2024_01_04_000002): `is_master` passa tudo. So cria se faltar.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_roles").await? {
        return Ok(());
    }

    tx.schema()
        .create("ptah_roles", |table| {
            table.id();
            table.string("name");
            table.string("description").nullable();
            table.string("color").length(20).nullable();
            table.foreign_id("department_id").nullable().references("ptah_departments").null_on_delete();
            table.boolean("is_master").default(false).index();
            table.boolean("is_active").default(true).index();
            table.big_integer("created_by").nullable();
            table.big_integer("updated_by").nullable();
            table.big_integer("deleted_by").nullable().index();
            table.timestamps();
            table.soft_deletes();
            table.index(["department_id", "is_active"]);
        })
        .await
}
