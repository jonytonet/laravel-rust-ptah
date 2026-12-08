//! Quem pode o que numa tela. As rotas do ptah ja exigem login (middleware
//! `Authenticate`); o gate e o que o app decide alem disso, por tela e por
//! acao. Sem gate, o usuario logado pode tudo na tela.
//!
//! ```ignore
//! struct OnlyAdmins;
//!
//! impl ptah::Gate for OnlyAdmins {
//!     fn allows<'a>(&'a self, request: &'a Request, action: ptah::Action) -> ptah::GateFuture<'a> {
//!         Box::pin(async move {
//!             let user: Option<User> = request.user().await?;
//!             Ok(user.is_some_and(|u| u.is_admin || action == ptah::Action::Read))
//!         })
//!     }
//! }
//! ```

use std::future::Future;
use std::pin::Pin;

use laravel::prelude::*;

use crate::screens::Screen;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Read,
    Create,
    Update,
    Delete,
}

pub type GateFuture<'a> = Pin<Box<dyn Future<Output = laravel::Result<bool>> + Send + 'a>>;

pub trait Gate: Send + Sync + 'static {
    fn allows<'a>(&'a self, request: &'a Request, action: Action) -> GateFuture<'a>;

    /// Uma habilidade nomeada da config (o `Gate::allows('nome')` do Laravel no PHP):
    /// `actionPermission` de uma acao de linha, `permission` de uma acao em massa e os
    /// `permissions.create|edit|delete|restore` da tela. Como no Laravel, uma habilidade
    /// que ninguem definiu nega: sem implementar este metodo, o que pede uma fica escondido.
    fn allows_ability<'a>(&'a self, request: &'a Request, ability: &'a str) -> GateFuture<'a> {
        let _ = (request, ability);
        Box::pin(async { Ok(false) })
    }
}

/// O gate da tela e, com o modulo de permissoes (ou o driver `gate`), o RBAC da chave
/// `permissions.permissionIdentifier` da config — as duas partes precisam deixar.
pub(crate) async fn can(screen: &Screen, request: &Request, action: Action) -> laravel::Result<bool> {
    let app = match &screen.gate {
        Some(gate) => gate.allows(request, action).await?,
        None => true,
    };
    Ok(app && crate::permission::screen_allows(screen, request, action).await?)
}

/// Uma habilidade nomeada: o `objeto:acao` do ACL do ptah vai ao RBAC (modulo ligado); o resto,
/// o gate da tela, senao o do app (`PtahServiceProvider::gate`); sem nenhum, negada.
pub(crate) async fn can_ability(screen: &Screen, request: &Request, ability: &str) -> laravel::Result<bool> {
    crate::permission::ability(screen, request, ability).await
}

/// 403 quando a acao nao e permitida.
pub(crate) async fn authorize(screen: &Screen, request: &Request, action: Action) -> laravel::Result<()> {
    if !can(screen, request, action).await? {
        return Err(laravel::abort_with(403, crate::lang::t("crud_permission_denied")));
    }
    Ok(())
}
