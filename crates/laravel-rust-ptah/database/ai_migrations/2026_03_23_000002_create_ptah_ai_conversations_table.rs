use laravel::db::Transaction;

// A mesma tabela do ptah PHP (2026_03_23_000002_create_ptah_ai_conversations_table + a
// 2026_03_31_000003 que acrescenta user_id e title): a conversa inteira em JSON, por usuario.
// So cria se faltar.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_ai_conversations").await? {
        return Ok(());
    }

    let driver = tx.driver();
    tx.schema()
        .create("ptah_ai_conversations", |table| {
            table.id();
            table.big_integer("user_id").nullable().index();
            table.string("session_id").length(64).index();
            table.string("title").length(160).nullable();
            crate::dialect::ordered_json(table, driver, "messages").nullable();
            table.string("provider_used").nullable();
            table.string("model_used").nullable();
            table.integer("tokens_used").default(0);
            table.timestamps();
        })
        .await
}