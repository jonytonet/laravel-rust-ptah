//! Gravar um registro fora do formulario (F4-A): mover um card do kanban e cada linha da
//! importacao passam pelo que uma gravacao do formulario passa — os hooks da tela, o tipo de cada
//! coluna, a empresa ativa e as travas forcadas (`applyWriteScope`), os carimbos `created_by` /
//! `updated_by`, os timestamps, o historico e as regras de notificacao.

use laravel::db::{self, Values, col};
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::coerce;
use crate::config::{ScreenConfig, scalar_text};
use crate::hooks::{HookContext, HookError, Record};
use crate::row::JsonRow;
use crate::screens::Screen;

/// Por que a gravacao nao aconteceu.
pub(crate) enum WriteError {
    /// Um hook `before_*` recusou (ou falhou).
    Hook(HookError),
    /// Um valor nao cabe no tipo da coluna (a mensagem ja diz qual).
    Field(String),
    /// O banco recusou.
    Db(laravel::Error),
}

impl WriteError {
    /// A mensagem para a pessoa (`saveErrorMessage`: o erro do banco fora do debug e generico).
    pub(crate) fn message(self, ctx: &HookContext<'_>, hook: &str) -> String {
        match self {
            Self::Hook(error) => crate::hooks::logged(ctx, hook, error),
            Self::Field(message) => message,
            Self::Db(error) => {
                tracing::error!(screen = ctx.screen, %error, "ptah: the write failed");
                if laravel::config().app.debug {
                    crate::lang::tr("crud_save_error", &[("message", &error.to_string())])
                } else {
                    crate::lang::t("crud_save_error_generic").to_owned()
                }
            }
        }
    }
}

/// Um erro do banco (o `PDOException` do PHP): a mensagem traz SQL, tabela e valores.
pub(crate) fn is_db_error(error: &laravel::Error) -> bool {
    error.is::<laravel::db::QueryError>() || error.is::<laravel::db::DatabaseError>() || error.chain().any(|e| e.is::<laravel::db::QueryError>() || e.is::<laravel::db::DatabaseError>())
}

/// O motivo de uma exclusao que o banco recusou (`deleteFailed` do PHP 1.67.3): fora do debug, um
/// erro do banco (uma FK, por exemplo) vira a frase generica; o erro de verdade vai ao log.
pub(crate) fn delete_failed_message(error: &laravel::Error, debug: bool) -> String {
    if is_db_error(error) && !debug {
        crate::lang::t("crud_delete_error_generic").to_owned()
    } else {
        crate::lang::tr("crud_delete_refused", &[("message", &error.to_string())])
    }
}

/// Os valores no tipo das colunas: so colunas reais da tabela, nunca `id`.
fn typed(cfg: &ScreenConfig, record: &Record) -> Result<Values, WriteError> {
    let mut values = Values::new();
    for (field, value) in record {
        if field == "id" || !cfg.has_column(field) {
            continue;
        }
        let (kind, nullable, label) = match cfg.find(field).filter(|c| c.real) {
            Some(c) => (c.data_type.clone(), c.nullable, c.label.clone()),
            None => (cfg.column_type(field).unwrap_or_default().to_owned(), true, field.clone()),
        };
        match coerce::to_db(value, &kind, nullable, &label) {
            Ok(v) => values = values.set(field.as_str(), v),
            Err(message) => return Err(WriteError::Field(message)),
        }
    }
    Ok(values)
}

/// A empresa ativa e as travas forcadas na gravacao (`applyWriteScope`), e os carimbos.
fn scoped_values(mut values: Values, screen: &Screen, cfg: &ScreenConfig, scope: Option<&(String, i64)>, user: Option<i64>, creating: bool) -> Values {
    if let Some((field, company)) = scope {
        values = values.set(field.as_str(), *company);
    }
    for (field, value) in crate::details::locked_values(screen, cfg) {
        values = values.set(field.as_str(), value);
    }
    if let Some(user) = user {
        if creating && cfg.has_column("created_by") {
            values = values.set("created_by", db::Value::BigInteger(Some(user)));
        }
        if cfg.has_column("updated_by") {
            values = values.set("updated_by", db::Value::BigInteger(Some(user)));
        }
    }
    if creating && cfg.has_column("created_at") {
        values = values.set("created_at", crate::dialect::now());
    }
    if cfg.has_column("updated_at") {
        values = values.set("updated_at", crate::dialect::now());
    }
    values
}

/// A linha inteira, como esta agora.
pub(crate) async fn reread(cfg: &ScreenConfig, id: &Value) -> Map<String, Value> {
    let Some(key) = crate::filters::bind(cfg.column_type("id").unwrap_or("bigint"), &scalar_text(id)) else { return Map::new() };
    db::table(cfg.table.as_str()).filter(col("id").eq(key)).first::<JsonRow>().await.ok().flatten().map(|JsonRow(r)| r).unwrap_or_default()
}

/// Edita `current` (a linha inteira, ja relida pelo escopo da tela) com `data`: before_update,
/// grava, after_update, historico e notificacao `updated`. Devolve a linha nova.
pub(crate) async fn update(screen: &Screen, cfg: &ScreenConfig, request: &Request, scope: Option<&(String, i64)>, current: &Map<String, Value>, mut data: Record) -> Result<Map<String, Value>, WriteError> {
    let ctx = HookContext { screen: &screen.key, table: &cfg.table, request };
    if let Some(hooks) = screen.hooks.as_deref() {
        hooks.before_update(&ctx, &mut data, current).await.map_err(WriteError::Hook)?;
    }
    let user = crate::permission::service::user_of(request).await.map_err(WriteError::Db)?;
    let values = scoped_values(typed(cfg, &data)?, screen, cfg, scope, user, false);
    let id = current.get("id").cloned().unwrap_or(Value::Null);
    let Some(key) = crate::filters::bind(cfg.column_type("id").unwrap_or("bigint"), &scalar_text(&id)) else { return Err(WriteError::Db(laravel::abort(404))) };
    let mut query = db::table(cfg.table.as_str()).filter(col("id").eq(key));
    if let Some((field, company)) = scope {
        query = query.filter(col(field.as_str()).eq(*company));
    }
    if let Some(locked) = crate::details::locked_condition(screen, cfg, false) {
        query = query.filter(locked);
    }
    let fresh = crate::plugin::together(async || {
        query.update(values).await?;
        let fresh = reread(cfg, &id).await;
        let changes = crate::plugin::changes(Some(current), &fresh);
        if !changes.is_empty() {
            crate::plugin::announce(&screen.key, &cfg.table, request, "updated", &id, Some(current), Some(&fresh), changes).await?;
        }
        Ok(fresh)
    })
    .await
    .map_err(WriteError::Db)?;
    crate::history::updated(&cfg.table, &id, current, &fresh, Some(request)).await;
    if let Some(rules) = crate::notification::crud::Rules::load(&cfg.table).await.filter(|r| r.wants("updated")) {
        if crate::notification::crud::changed(current, &fresh) {
            rules.fire("updated", &fresh, request).await;
        }
    }
    if let Some(hooks) = screen.hooks.as_deref() {
        // Como o `try` do PHP em volta do afterUpdate: o erro volta (o kanban o mostra; a importacao
        // desfaz tudo).
        hooks.after_update(&ctx, &data, &fresh).await.map_err(WriteError::Hook)?;
    }
    Ok(fresh)
}

/// Cria um registro com `data`: before_create, grava (com a empresa e as travas), after_create,
/// historico e notificacao `created`. Devolve o id.
pub(crate) async fn create(screen: &Screen, cfg: &ScreenConfig, request: &Request, scope: Option<&(String, i64)>, mut data: Record) -> Result<Value, WriteError> {
    let ctx = HookContext { screen: &screen.key, table: &cfg.table, request };
    // A empresa e as travas ja nos dados que os hooks veem (`applyImportScope` antes do beforeCreate).
    if let Some((field, company)) = scope {
        data.insert(field.clone(), json!(company));
    }
    for (field, value) in &screen.locked {
        data.insert(field.clone(), Value::String(value.clone()));
    }
    if let Some(hooks) = screen.hooks.as_deref() {
        hooks.before_create(&ctx, &mut data).await.map_err(WriteError::Hook)?;
    }
    let user = crate::permission::service::user_of(request).await.map_err(WriteError::Db)?;
    let values = scoped_values(typed(cfg, &data)?, screen, cfg, scope, user, true);
    let (id, fresh, written) = crate::plugin::together(async || {
        let id = json!(db::table(cfg.table.as_str()).insert_get_id(values, "id").await?);
        let fresh = reread(cfg, &id).await;
        let written: Map<String, Value> = fresh.iter().filter(|(k, _)| data.contains_key(*k)).map(|(k, v)| (k.clone(), v.clone())).collect();
        crate::plugin::announce(&screen.key, &cfg.table, request, "created", &id, None, Some(&fresh), crate::plugin::changes(None, &written)).await?;
        Ok((id, fresh, written))
    })
    .await
    .map_err(WriteError::Db)?;
    crate::history::created(&cfg.table, &id, &written, Some(request)).await;
    if let Some(rules) = crate::notification::crud::Rules::load(&cfg.table).await.filter(|r| r.wants("created")) {
        rules.fire("created", &fresh, request).await;
    }
    if let Some(hooks) = screen.hooks.as_deref() {
        hooks.after_create(&ctx, &data, &fresh).await.map_err(WriteError::Hook)?;
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusao_recusada_pelo_banco_sem_detalhe_fora_do_debug() {
        let db = laravel::Error::from(laravel::db::DatabaseError::Protocol("update or delete on table \"customers\" violates foreign key".into()));
        assert!(is_db_error(&db));
        assert_eq!(delete_failed_message(&db, false), crate::lang::t("crud_delete_error_generic"));
        assert!(delete_failed_message(&db, true).contains("violates foreign key"), "em debug o erro de verdade");
        let other = laravel::Error::from(std::io::Error::other("disco cheio"));
        assert!(!is_db_error(&other));
        assert!(delete_failed_message(&other, false).contains("disco cheio"));
    }
}
