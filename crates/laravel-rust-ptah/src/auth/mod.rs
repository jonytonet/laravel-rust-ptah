//! O modulo de auth do ptah (opt-in): login, "esqueci a senha", 2FA (app
//! autenticador, codigo por e-mail, codigos de recuperacao) e o perfil, no
//! mesmo contrato JSON do AuthApiController do ptah PHP — as telas do
//! `@ptah-ui/kit` (PtahLogin, PtahTwoFactor, PtahProfile...) funcionam sem mudar.
//!
//! ```ignore
//! // src/app.rs
//! .with_providers(|providers| {
//!     providers.add(ptah::PtahServiceProvider::new().auth::<crate::models::User>());
//! })
//! .with_auth(|auth, _| {
//!     auth.session::<model::Users<User>>();
//!     auth.discover("ptah"); // as paginas de login e de redefinir senha do ptah
//! })
//! ```
//!
//! As regras (limites de tentativa, a senha atual para mudar o 2FA ou o
//! e-mail...) sao as do ptah PHP; as diferencas estao em cada funcao.

pub(crate) mod appearance;
mod codes;
mod guest;
mod mail;
mod pages;
mod profile;
pub(crate) use profile::photo_url;
pub(crate) mod respond;
pub(crate) use respond::looks_like_email;
mod sessions;
pub(crate) mod store;
mod totp;

use std::future::Future;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use laravel::auth::{Authenticatable, Authenticate};
use laravel::db::{self, col};
use laravel::model::Model;
use laravel::prelude::*;

/// As opcoes do modulo (as chaves `ptah.auth.*` do ptah PHP).
#[derive(Debug, Clone)]
pub struct AuthOptions {
    /// Para onde o login leva quando nao havia pagina pedida antes (`ptah.auth.home`).
    pub home: String,
    /// Mostra o "lembrar-me" no login (`ptah.auth.remember_me`).
    pub remember_me: bool,
    /// Deixa configurar o 2FA no perfil (`ptah.auth.two_factor`). Desligado, quem
    /// ja tem 2FA continua sendo desafiado no login e pode desligar o seu.
    pub two_factor: bool,
    /// A aba de sessoes ativas do perfil (`ptah.auth.session_protection`).
    pub session_protection: bool,
    /// O disco das fotos de perfil (`ptah.auth.profile_photo_disk`).
    pub profile_photo_disk: String,
    /// O idioma de todo o ptah por codigo (`pt_BR`, `en`), por cima do `PTAH_LOCALE`. Prefira o env.
    pub locale: Option<String>,
    /// O dashboard do proprio app (`ptah.auth.dashboard`, uma URL): com ele o ptah nao registra o
    /// `/dashboard` generico (os widgets, a pagina `Ptah/Dashboard`).
    pub dashboard: Option<String>,
}

impl Default for AuthOptions {
    fn default() -> Self {
        Self {
            home: "/dashboard".into(),
            remember_me: true,
            two_factor: true,
            session_protection: true,
            profile_photo_disk: "public".into(),
            locale: None,
            dashboard: None,
        }
    }
}

impl AuthOptions {
    #[must_use]
    pub fn home(mut self, path: impl Into<String>) -> Self {
        self.home = path.into();
        self
    }

    #[must_use]
    pub fn remember_me(mut self, on: bool) -> Self {
        self.remember_me = on;
        self
    }

    #[must_use]
    pub fn two_factor(mut self, on: bool) -> Self {
        self.two_factor = on;
        self
    }

    #[must_use]
    pub fn session_protection(mut self, on: bool) -> Self {
        self.session_protection = on;
        self
    }

    #[must_use]
    pub fn profile_photo_disk(mut self, disk: impl Into<String>) -> Self {
        self.profile_photo_disk = disk.into();
        self
    }

    /// O dashboard do app: o ptah nao registra o `/dashboard` dele.
    #[must_use]
    pub fn dashboard(mut self, url: impl Into<String>) -> Self {
        self.dashboard = Some(url.into());
        self
    }

    #[must_use]
    pub fn locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = Some(locale.into());
        self
    }
}

static OPTIONS: OnceLock<AuthOptions> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_options(options: AuthOptions) {
    ENABLED.store(true, Ordering::Relaxed);
    let _ = OPTIONS.set(options);
}

/// O modulo de auth esta ligado (o layout mostra "Sair", o perfil e o claro/escuro salvo).
pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub(crate) fn options() -> &'static AuthOptions {
    OPTIONS.get_or_init(AuthOptions::default)
}

/// O usuario do app, para o ptah: o model que deriva `Authenticatable` (o
/// mesmo do `auth.session::<model::Users<User>>()`). As colunas que o ptah
/// usa e o model nao tem (2FA, foto) sao lidas da tabela dele.
pub trait AuthUser: Authenticatable {
    fn table() -> &'static str;
    fn key_column() -> &'static str;
    fn find_by_id(id: &Self::Id) -> impl Future<Output = laravel::Result<Option<Self>>> + Send;
}

impl<M> AuthUser for M
where
    M: Model + Authenticatable<Id = <M as Model>::Key>,
{
    fn table() -> &'static str {
        M::META.table
    }

    fn key_column() -> &'static str {
        M::META.key.name()
    }

    fn find_by_id(id: &Self::Id) -> impl Future<Output = laravel::Result<Option<Self>>> + Send {
        let key = id.clone();
        async move { db::table(M::META.table).filter(col(M::META.key.name()).eq(key)).first::<M>().await }
    }
}

/// O link de "redefinir a senha" (o mesmo do "esqueci a senha") para um e-mail — o "enviar link
/// de senha" da tela de usuarios do RBAC. Um e-mail sem conta nao e erro (nada e enviado).
pub(crate) async fn send_reset_link<U: AuthUser>(passwords: &laravel::auth::Passwords<U>, email: &str, origin: &str) -> laravel::Result<()> {
    let origin = origin.to_owned();
    let target = email.to_owned();
    passwords
        .send_reset_link_with(email, async move |_user, token| {
            let url = format!("{origin}/reset-password/{}?email={}", totp::url_encode(&token), totp::url_encode(&target));
            mail::reset_link(&target, url).await
        })
        .await
        .map(|_| ())
}

/// A resposta de uma mudanca do perfil recusada porque alguem esta dentro da conta de outra pessoa,
/// no formato de cada acao (o segredo e os codigos vazios, a lista de sessoes como esta).
pub(crate) async fn locked_profile(request: &Request, user: i64, message: &str) -> laravel::Result<Response> {
    let path = request.path();
    let session = request.session()?;
    if path.ends_with("/totp/confirm") && session.get::<serde_json::Value>(store::PENDING_TOTP).is_none() {
        return Err(laravel::abort_with(409, crate::lang::t("auth_no_totp_setup")));
    }
    let account = store::UserRef { id: serde_json::json!(user) };
    let mut body = serde_json::json!({
        "error": message, "errors": {}, "messages": [crate::admin::toast(message, "danger")], "profile": profile::payload_of(&account).await?,
    });
    if path.ends_with("/two-factor/totp") {
        body["secret"] = serde_json::Value::Null;
        body["qr"] = serde_json::Value::Null;
    }
    if path.ends_with("/two-factor/totp") || path.ends_with("/recovery-codes") {
        body["recovery_codes"] = serde_json::json!([]);
    }
    if path.contains("/auth/sessions") {
        body["sessions"] = sessions::list(&account, &session.id()).await?.into();
    }
    Ok(respond::answer(false, body))
}

/// As rotas do modulo, no grupo `web` (sessao e CSRF). Os caminhos e nomes
/// sao os do ptah PHP (routes/ptah-auth.php e routes/ptah-api.php).
pub(crate) fn routes<U: AuthUser>(route: &mut Router) {
    // Visitantes: as paginas e a API do login. Os limites estao nas acoes.
    route.get("/login", pages::login);
    route.get("/forgot-password", pages::forgot_password);
    route.get("/reset-password/{token}", pages::reset_password);
    route.get("/two-factor-challenge", pages::two_factor);
    route.post("/logout", guest::logout_redirect::<U>);

    route.get("/ptah/api/auth/config", guest::config::<U>);
    route.post("/ptah/api/auth/login", guest::login::<U>);
    route.post("/ptah/api/auth/two-factor", guest::two_factor::<U>);
    route.post("/ptah/api/auth/two-factor/email", guest::two_factor_email::<U>);
    route.post("/ptah/api/auth/forgot-password", guest::forgot::<U>);
    route.post("/ptah/api/auth/reset-password", guest::reset::<U>);
    route.post("/ptah/api/auth/logout", guest::logout::<U>);

    // So logado: o perfil.
    route.middleware(Authenticate).group(|route| {
        route.get("/profile", pages::profile);
        // O dashboard generico do pacote (os widgets), a menos que o app tenha o seu.
        if options().dashboard.is_none() {
            route.get("/dashboard", pages::dashboard);
        }
        route.get("/ptah/api/auth/profile", profile::show::<U>);
        route.put("/ptah/api/auth/profile", profile::update::<U>).middleware(crate::impersonation::own_profile);
        route.put("/ptah/api/auth/password", profile::password::<U>).middleware(crate::impersonation::own_profile);
        route.post("/ptah/api/auth/photo", profile::photo::<U>);
        route.delete("/ptah/api/auth/photo", profile::remove_photo::<U>);
        route.put("/ptah/api/auth/appearance", profile::appearance::<U>);
        // O claro/escuro da barra do topo do layout (ptah.appearance.theme-mode).
        route.post("/ptah/appearance/theme-mode", profile::theme_mode::<U>);
        route.post("/ptah/api/auth/two-factor/totp", profile::start_totp::<U>).middleware(crate::impersonation::own_profile);
        route.post("/ptah/api/auth/two-factor/totp/confirm", profile::confirm_totp::<U>).middleware(crate::impersonation::own_profile);
        route.post("/ptah/api/auth/two-factor/email-method", profile::email_method::<U>).middleware(crate::impersonation::own_profile);
        route.post("/ptah/api/auth/two-factor/disable", profile::disable::<U>).middleware(crate::impersonation::own_profile);
        route.post("/ptah/api/auth/two-factor/recovery-codes", profile::recovery_codes::<U>).middleware(crate::impersonation::own_profile);
        route.get("/ptah/api/auth/sessions", sessions::index::<U>);
        route.delete("/ptah/api/auth/sessions/{session}", sessions::revoke::<U>).middleware(crate::impersonation::own_profile);
        route.delete("/ptah/api/auth/sessions", sessions::revoke_others::<U>).middleware(crate::impersonation::own_profile);
    });
}
