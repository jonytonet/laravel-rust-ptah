//! Os hooks do ciclo de vida de uma tela (`CrudHooksInterface` + `GuardsDeletion` do ptah
//! PHP), registrados no `Screen` — sem reflexao, sem nome de classe na config:
//!
//! ```ignore
//! struct ProdutoHooks;
//!
//! impl ptah::CrudHooks for ProdutoHooks {
//!     fn before_create<'a>(&'a self, ctx: &'a ptah::HookContext<'a>, data: &'a mut ptah::Record) -> ptah::HookFuture<'a> {
//!         Box::pin(async move {
//!             if data.get("name").and_then(|v| v.as_str()) == Some("Proibido") {
//!                 return Err(ptah::HookError::abort("nome reservado"));
//!             }
//!             data.insert("slug".into(), "...".into());
//!             Ok(())
//!         })
//!     }
//! }
//!
//! Screen::new("produtos", "produtos").page("/produtos").hooks(ProdutoHooks)
//! ```
//!
//! - `before_*` recebe os dados que vao ao banco (ja validados, transformados pelas
//!   mascaras e com o caminho do upload) e pode muda-los. Um `Err` cancela a gravacao: a
//!   resposta e 422 com `errors._general` = "Operacao cancelada: <mensagem>"
//!   (`HookError::abort`) ou os erros por campo (`HookError::fields`).
//! - `after_*` roda com o registro ja gravado (a linha relida do banco); `Ok(Some(url))`
//!   manda o cliente para `url` (o `redirect` do SaveResult). Um `Err` ali diz que o
//!   registro foi salvo mas o passo seguinte falhou (`crud_hook_after_failed`).
//! - `before_delete` e uma barreira (como o PHP: falha barra a exclusao); e
//!   `deletion_blocked` e o `GuardsDeletion::deletionBlockedReason`: o motivo de nao poder
//!   excluir agora, perguntado na exclusao simples e em massa (as linhas barradas ficam).

use std::future::Future;
use std::pin::Pin;

use laravel::prelude::Request;
use serde_json::{Map, Value};

/// Os campos de um registro (o formulario ou a linha do banco), por nome de coluna.
pub type Record = Map<String, Value>;

/// O futuro de um hook.
pub type HookFuture<'a, T = ()> = Pin<Box<dyn Future<Output = Result<T, HookError>> + Send + 'a>>;

/// Quem esta gravando e em que tela.
pub struct HookContext<'a> {
    /// A chave da tela (`Screen::new(chave, ..)`).
    pub screen: &'a str,
    pub table: &'a str,
    pub request: &'a Request,
}

/// Por que um hook parou a operacao.
#[derive(Debug)]
pub enum HookError {
    /// Uma mensagem para a pessoa (a faixa geral do formulario, o toast da exclusao).
    Abort(String),
    /// Erros por campo (`ValidationException` de um hook no PHP). Uma chave que nao e campo
    /// do formulario vai para a faixa geral.
    Fields(Vec<(String, String)>),
    /// Uma falha do proprio hook (banco, rede): registrada no log; a pessoa ve a mensagem.
    Failed(laravel::Error),
}

impl HookError {
    pub fn abort(message: impl Into<String>) -> Self {
        Self::Abort(message.into())
    }

    pub fn fields<K: Into<String>, M: Into<String>>(errors: impl IntoIterator<Item = (K, M)>) -> Self {
        Self::Fields(errors.into_iter().map(|(k, m)| (k.into(), m.into())).collect())
    }

    /// A mensagem desta falha (a primeira dos campos).
    pub fn message(&self) -> String {
        match self {
            Self::Abort(message) => message.clone(),
            Self::Fields(errors) => errors.first().map(|(_, m)| m.clone()).unwrap_or_default(),
            Self::Failed(error) => error.to_string(),
        }
    }
}

impl From<laravel::Error> for HookError {
    fn from(error: laravel::Error) -> Self {
        Self::Failed(error)
    }
}

impl std::fmt::Display for HookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

/// Os hooks de uma tela. Todo metodo tem padrao (nao faz nada): implemente so os que usa.
pub trait CrudHooks: Send + Sync + 'static {
    fn before_create<'a>(&'a self, _ctx: &'a HookContext<'a>, _data: &'a mut Record) -> HookFuture<'a> {
        Box::pin(async { Ok(()) })
    }

    /// `record`: a linha criada, relida do banco. `Ok(Some(url))`: para onde o cliente vai.
    fn after_create<'a>(&'a self, _ctx: &'a HookContext<'a>, _data: &'a Record, _record: &'a Record) -> HookFuture<'a, Option<String>> {
        Box::pin(async { Ok(None) })
    }

    /// `record`: a linha ANTES da mudanca.
    fn before_update<'a>(&'a self, _ctx: &'a HookContext<'a>, _data: &'a mut Record, _record: &'a Record) -> HookFuture<'a> {
        Box::pin(async { Ok(()) })
    }

    /// `record`: a linha DEPOIS da mudanca.
    fn after_update<'a>(&'a self, _ctx: &'a HookContext<'a>, _data: &'a Record, _record: &'a Record) -> HookFuture<'a, Option<String>> {
        Box::pin(async { Ok(None) })
    }

    /// Antes de excluir (simples ou em massa): um `Err` barra a exclusao desta linha.
    fn before_delete<'a>(&'a self, _ctx: &'a HookContext<'a>, _record: &'a Record) -> HookFuture<'a> {
        Box::pin(async { Ok(()) })
    }

    /// `GuardsDeletion`: o motivo de esta linha nao poder ser excluida agora, ou None.
    fn deletion_blocked<'a>(&'a self, _ctx: &'a HookContext<'a>, _record: &'a Record) -> HookFuture<'a, Option<String>> {
        Box::pin(async { Ok(None) })
    }
}

/// Por que esta linha nao pode ser excluida (deletion_blocked, depois before_delete), ou None.
pub(crate) async fn delete_refusal(hooks: Option<&dyn CrudHooks>, ctx: &HookContext<'_>, record: &Record) -> Option<String> {
    let hooks = hooks?;
    match hooks.deletion_blocked(ctx, record).await {
        Ok(Some(reason)) => return Some(reason),
        Ok(None) => {}
        Err(error) => return Some(logged(ctx, "deletion_blocked", error)),
    }
    match hooks.before_delete(ctx, record).await {
        Ok(()) => None,
        Err(error) => Some(logged(ctx, "before_delete", error)),
    }
}

/// A mensagem da falha, registrando no log uma falha que nao foi pedida pelo hook.
pub(crate) fn logged(ctx: &HookContext<'_>, hook: &str, error: HookError) -> String {
    if let HookError::Failed(inner) = &error {
        tracing::error!(screen = ctx.screen, hook, error = %inner, "ptah: the hook failed");
    }
    error.message()
}
