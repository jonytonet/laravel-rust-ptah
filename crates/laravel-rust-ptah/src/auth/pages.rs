//! As paginas do modulo: o Inertia renderiza os componentes que o
//! `ptah:install` poe em resources/js/pages/Ptah (Login, ForgotPassword,
//! ResetPassword, TwoFactor, Profile), cada um com a tela do `@ptah-ui/kit`.
//!
//! Login e redefinir senha sao marcadas para o Laravel: o `Authenticate`
//! manda o visitante para o login, e um link de redefinicao abre a pagina
//! do ptah. Um pacote nao registra essas marcas sozinho: o app chama
//! `auth.discover("ptah")` no `with_auth` (o `ptah:install` faz isso).
//!
//! A resposta do `GET auth/config` vai junto (`answers`): o aviso do login
//! e o `status` depois de redefinir a senha valem uma vez, e a pagina os le.

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::{Value, json};

use super::guest::config_value;

/// O idioma das telas (`PTAH_LOCALE`): a prop `locale` de toda pagina do ptah.
fn locale() -> &'static str {
    crate::lang::current().code()
}

async fn answers(request: &Request) -> laravel::Result<Value> {
    Ok(json!({ "/auth/config": config_value(request).await? }))
}

#[laravel::auth::page(login)]
pub async fn login(request: Request) -> laravel::Result<Page> {
    Ok(inertia::render("Ptah/Login", props! { answers => answers(&request).await?, locale => locale() }))
}

pub async fn forgot_password(request: Request) -> laravel::Result<Page> {
    Ok(inertia::render("Ptah/ForgotPassword", props! { answers => answers(&request).await?, locale => locale() }))
}

#[laravel::query]
pub struct ResetLink {
    #[default]
    email: String,
}

#[laravel::auth::page(reset_password)]
pub async fn reset_password(Params(token): Params<String>, Query(link): Query<ResetLink>, request: Request) -> laravel::Result<Page> {
    Ok(inertia::render(
        "Ptah/ResetPassword",
        props! { token => token, email => link.email, answers => answers(&request).await?, locale => locale() },
    ))
}

pub async fn two_factor(request: Request) -> laravel::Result<Page> {
    Ok(inertia::render("Ptah/TwoFactor", props! { answers => answers(&request).await?, locale => locale() }))
}

/// O perfil, dentro do layout (a prop `ptah`: menu, usuario, barra do topo).
pub async fn profile(request: Request) -> laravel::Result<Page> {
    Ok(inertia::render("Ptah/Profile", props! { ptah => crate::shell::layout_props(&request).await?, locale => locale() }))
}

/// `/dashboard`: a pagina `Ptah/Dashboard` (o `PtahDashboard` do @ptah-ui/kit: os widgets do provider,
/// ou os quatro cards padrao), dentro do layout.
pub async fn dashboard(request: Request) -> laravel::Result<Page> {
    Ok(inertia::render("Ptah/Dashboard", props! { title => crate::lang::t("dashboard"), ptah => crate::shell::layout_props(&request).await?, locale => locale() }))
}
