use laravel::db::{self, AnyTransaction};

// A mesma tabela do ptah PHP (2026_03_23_000001_create_ptah_ai_model_configs_table): uma
// configuracao de provedor por linha; `api_key` cifrada com o APP_KEY (o cast `encrypted`), soft
// delete. So cria se faltar (um banco do PHP ja a tem).
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_ai_model_configs").await? {
        return Ok(());
    }

    tx.schema()
        .create("ptah_ai_model_configs", |table| {
            table.id();
            table.string("name");
            table.text("notes").nullable();
            table.string("provider");
            table.string("model").default("gpt-4o-mini");
            table.text("api_key");
            table.string("api_endpoint").nullable();
            table.integer("max_tokens").default(1024);
            table.decimal("temperature", 3, 2).default(db::raw!("0.70"));
            table.text("system_prompt").nullable();
            table.boolean("is_active").default(false).index();
            table.boolean("is_default").default(false).index();
            table.big_integer("created_by").nullable();
            table.big_integer("updated_by").nullable();
            table.big_integer("deleted_by").nullable();
            table.timestamps();
            table.soft_deletes();
            table.index(["is_active", "is_default"]);
        })
        .await
}