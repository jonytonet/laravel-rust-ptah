use laravel::db::AnyTransaction;

// A mesma tabela do ptah PHP (2026_08_23_000000_create_ptah_notifications_table): uma linha por
// usuario (lida/dispensada e pessoal), sem FK. `unique(user_id, dedupe_key)` simples: NULL nunca e
// igual a NULL num indice unico, entao as notificacoes sem chave nao colidem. So cria se faltar
// (um banco do PHP ja a tem).
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_notifications").await? {
        return Ok(());
    }

    tx.schema()
        .create("ptah_notifications", |table| {
            table.id();
            table.big_integer("user_id");
            table.big_integer("company_id").nullable();
            table.string("type").length(20).default("info");
            table.string("category").length(60).nullable();
            table.string("title").length(180);
            table.text("body").nullable();
            table.string("icon").length(60).nullable();
            table.string("url").length(500).nullable();
            table.string("action_label").length(60).nullable();
            table.string("dedupe_key").length(191).nullable();
            table.timestamp("read_at").nullable();
            table.timestamp("dismissed_at").nullable();
            table.timestamps();
            // push() idempotente: o mesmo (user_id, dedupe_key) atualiza a linha.
            table.unique(["user_id", "dedupe_key"]);
            // A contagem do sino e a lista filtram por usuario + lida.
            table.index(["user_id", "read_at"]);
            // A retencao (purge_read / ptah:notification-prune).
            table.index(["created_at"]);
        })
        .await
}
