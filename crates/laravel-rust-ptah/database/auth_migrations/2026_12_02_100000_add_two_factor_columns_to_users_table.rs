use laravel::db::AnyTransaction;

// As mesmas colunas do ptah PHP (2024_01_03_000001): um usuario vindo de la
// traz o 2FA e a foto. Cada coluna so entra se faltar (Fortify/Jetstream
// tambem criam algumas). So para frente: nada e removido.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let missing = [
        "two_factor_secret",
        "two_factor_recovery_codes",
        "two_factor_confirmed_at",
        "two_factor_type",
        "profile_photo_path",
    ];
    let mut add = Vec::new();
    for column in missing {
        if !tx.schema().has_column("users", column).await? {
            add.push(column);
        }
    }
    if add.is_empty() {
        return Ok(());
    }

    tx.schema()
        .alter("users", |table| {
            for column in &add {
                match *column {
                    "two_factor_secret" => {
                        table.text("two_factor_secret").nullable();
                    }
                    "two_factor_recovery_codes" => {
                        table.text("two_factor_recovery_codes").nullable();
                    }
                    "two_factor_confirmed_at" => {
                        table.timestamp("two_factor_confirmed_at").nullable();
                    }
                    // totp | email
                    "two_factor_type" => {
                        table.string("two_factor_type").length(10).nullable();
                    }
                    _ => {
                        table.string("profile_photo_path").length(2048).nullable();
                    }
                }
            }
        })
        .await
}
