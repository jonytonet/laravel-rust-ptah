//! As preferencias de uma tela por usuario: `user_preferences`, chave
//! `crud.{tabela}` (o `crud.{Model}` do PHP), grupo `crud` — o mesmo registro (formato 2.3.0) que o
//! HasCrudPreferences do PHP le e grava. O que o registro guarda e o que o
//! Runtime le dele ficam em `runtime.rs`; aqui so a leitura e a gravacao.

use laravel::db::{self, Values, col};
use serde_json::Value;

use crate::auth::store::db_key;
use crate::row::JsonRow;

/// A versao do formato gravado (PREFS_VERSION do PHP).
pub const VERSION: &str = "2.3.0";

pub fn key(screen: &str) -> String {
    format!("crud.{screen}")
}

/// O registro salvo (`key`: `crud.{tela}`, ou `crud.{tela}@company:{id}` com o modulo de
/// empresas); Null sem usuario, sem registro ou sem a tabela.
pub async fn load(user: Option<&Value>, key: &str) -> laravel::Result<Value> {
    let Some(user) = user else { return Ok(Value::Null) };
    let row = db::table("user_preferences")
        .select(["value"])
        .filter(col("user_id").eq(db_key(user)) & col("key").eq(key.to_owned()))
        .first::<JsonRow>()
        .await;
    let value = match row {
        Ok(row) => row.and_then(|JsonRow(mut r)| r.remove("value")).unwrap_or(Value::Null),
        // Sem a tabela user_preferences (o app sem o auth do ptah): nada salvo.
        Err(_) => Value::Null,
    };
    // Um json gravado como texto (outra versao) tambem vale.
    Ok(match value {
        Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
        other => other,
    })
}

/// Grava o registro inteiro (sem usuario, nao grava: a sessao do PHP fica para depois).
pub async fn save(user: Option<&Value>, key: &str, value: Value) -> laravel::Result<()> {
    let Some(user) = user else { return Ok(()) };
    let row = Values::new()
        .set("user_id", db_key(user))
        .set("key", key.to_owned())
        .set("value", db::Value::json(value))
        .set("group", "crud")
        .set("created_at", db::raw!("CURRENT_TIMESTAMP"))
        .set("updated_at", db::raw!("CURRENT_TIMESTAMP"));
    db::table("user_preferences").upsert(row, ["user_id", "key"], ["value", "group", "updated_at"]).await?;
    Ok(())
}

/// `version_compare($a, $b, '<')` para os x.y.z do registro.
pub fn older_than(stored: &str, version: &str) -> bool {
    let parse = |v: &str| v.split('.').map(|p| p.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    parse(stored) < parse(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versoes() {
        assert!(older_than("0", "2.2.0"));
        assert!(older_than("2.1.9", "2.2.0"));
        assert!(!older_than("2.3.0", "2.3.0"));
        assert!(!older_than("2.10.0", "2.3.0"));
        assert_eq!(key("orders"), "crud.orders");
    }
}
