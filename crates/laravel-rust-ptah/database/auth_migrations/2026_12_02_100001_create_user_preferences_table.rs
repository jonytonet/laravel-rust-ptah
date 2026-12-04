use laravel::db::AnyTransaction;

// A mesma tabela do ptah PHP (2024_01_01_000000): a aparencia do perfil
// fica na chave `theme`, grupo `appearance`. So cria se faltar.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("user_preferences").await? {
        return Ok(());
    }

    tx.schema()
        .create("user_preferences", |table| {
            table.id();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.string("key");
            table.json("value").nullable();
            table.string("group").default("general");
            table.timestamps();
            table.unique(["user_id", "key"]);
            table.index(["group"]);
        })
        .await
}
