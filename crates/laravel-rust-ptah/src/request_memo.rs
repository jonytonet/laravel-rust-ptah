//! O que esta requisicao (ou comando, ou job) ja leu do banco: a config das telas e as respostas
//! do RBAC. Fica so na memoria e so neste contexto. Os valores de `laravel::context` nao servem:
//! eles vao no payload dos jobs, e o worker responderia com a permissao de quando o job foi criado.

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

/// O teto de um contexto longo (um comando que passa por muitos usuarios).
const MAX: usize = 1000;

type Store = Arc<Mutex<HashMap<String, Arc<dyn Any + Send + Sync>>>>;

/// None fora do app (testes sem contexto): nada e guardado.
async fn store() -> Option<Store> {
    laravel::context::Context::current()?;
    Some(laravel::once(|| async { Store::default() }).await)
}

pub(crate) async fn get<T: Clone + 'static>(key: &str) -> Option<T> {
    let store = store().await?;
    let known = store.lock().unwrap_or_else(PoisonError::into_inner);
    known.get(key)?.downcast_ref::<T>().cloned()
}

pub(crate) async fn put<T: Send + Sync + 'static>(key: &str, value: T) {
    let Some(store) = store().await else { return };
    let mut known = store.lock().unwrap_or_else(PoisonError::into_inner);
    if known.len() >= MAX {
        known.clear();
    }
    known.insert(key.to_owned(), Arc::new(value));
}

/// Esquece as chaves com este prefixo.
pub(crate) async fn forget(prefix: &str) {
    let Some(store) = store().await else { return };
    store.lock().unwrap_or_else(PoisonError::into_inner).retain(|key, _| !key.starts_with(prefix));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn guarda_no_contexto_e_fora_dos_valores_dos_jobs() {
        let app = laravel::Application::configure().replace_env(laravel::config::Env::default()).create();
        app.scope(async || {
            put("config:a|", 1_i64).await;
            put("rbac:x", true).await;
            assert_eq!(get::<i64>("config:a|").await, Some(1));
            forget("config:").await;
            assert_eq!(get::<i64>("config:a|").await, None);
            assert_eq!(get::<bool>("rbac:x").await, Some(true));
            assert!(laravel::context::all().is_empty() && laravel::context::get_hidden::<serde_json::Value>("ptah.permission.memo").is_none());
        })
        .await;
        app.scope(async || { assert_eq!(get::<bool>("rbac:x").await, None, "outra requisicao le de novo") }).await;
        put("solto", 1_i64).await;
        assert_eq!(get::<i64>("solto").await, None, "sem contexto nada e guardado");
    }
}
