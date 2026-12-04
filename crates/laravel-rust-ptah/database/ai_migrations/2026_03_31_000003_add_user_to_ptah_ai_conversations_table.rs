use laravel::db::AnyTransaction;

// A 2026_03_31_000003 do PHP: user_id e title numa tabela antiga (so o que faltar; a criacao acima
// ja os tem).
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let has_user = tx.schema().has_column("ptah_ai_conversations", "user_id").await?;
    let has_title = tx.schema().has_column("ptah_ai_conversations", "title").await?;
    if has_user && has_title {
        return Ok(());
    }

    tx.schema()
        .alter("ptah_ai_conversations", |table| {
            if !has_user {
                table.big_integer("user_id").nullable().index();
            }
            if !has_title {
                table.string("title").length(160).nullable();
            }
        })
        .await
}