use laravel::db::AnyTransaction;

// A mesma tabela do ptah PHP: uma config exportada de la importa aqui.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("crud_configs", |table| {
            table.id();
            table.string("model");
            table.string("route").default("");
            table.jsonb("config");
            table.timestamps();
            table.unique(["model", "route"]);
        })
        .await
}
