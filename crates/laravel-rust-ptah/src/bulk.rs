//! As acoes em massa configuradas (`bulkActions`): o `BulkActionHandler` do
//! ptah PHP (1.49.0). A config nomeia `"method": "PedidosEmMassa@faturar"`; o
//! app registra o handler por esse nome no provider, e a parte depois do `@` e
//! uma CHAVE entregue a ele — nunca um metodo que o ptah chama por nome.
//!
//! ```ignore
//! struct PedidosEmMassa;
//!
//! impl ptah::BulkActionHandler for PedidosEmMassa {
//!     fn handle<'a>(&'a self, ids: &'a [serde_json::Value], screen: &'a str, key: &'a str) -> ptah::BulkFuture<'a> {
//!         Box::pin(async move {
//!             if key == "faturar" { /* ... */ }
//!             Ok(())
//!         })
//!     }
//! }
//!
//! PtahServiceProvider::new().bulk_handler("PedidosEmMassa", PedidosEmMassa)
//! ```
//!
//! Os `ids` ja vem re-escopados pela tela (so os que a listagem alcanca).

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use serde_json::Value;

pub type BulkFuture<'a> = Pin<Box<dyn Future<Output = laravel::Result<()>> + Send + 'a>>;

pub trait BulkActionHandler: Send + Sync + 'static {
    fn handle<'a>(&'a self, ids: &'a [Value], screen: &'a str, key: &'a str) -> BulkFuture<'a>;
}

type Registry = Vec<(String, Arc<dyn BulkActionHandler>)>;

static HANDLERS: OnceLock<Registry> = OnceLock::new();

pub(crate) fn set(handlers: Registry) {
    let _ = HANDLERS.set(handlers);
}

/// Os nomes registrados (o `ptah:config:doctor` confere as acoes em massa da config).
pub(crate) fn names() -> Vec<String> {
    HANDLERS.get().map(|h| h.iter().map(|(n, _)| n.clone()).collect()).unwrap_or_default()
}

/// O handler registrado com esse nome (o que vem antes do `@` em `method`).
pub(crate) fn find(name: &str) -> Option<Arc<dyn BulkActionHandler>> {
    // `App\Services\PedidosEmMassa` e `PedidosEmMassa` sao o mesmo nome (o basename da classe).
    let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
    HANDLERS.get()?.iter().find(|(n, _)| n == name || n == base).map(|(_, h)| h.clone())
}
