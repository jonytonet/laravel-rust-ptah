//! O que o layout do @ptah-ui/kit (`PtahLayout`) precisa em volta das telas
//! (Support/StackBoot, ShellApiController e ShellExtrasApiController do ptah
//! PHP): o menu, quem esta logado, a barra do topo, o menu pessoal e os
//! extras (o sino, em `notification::bell`, e o painel de exportacoes, em `export::queue`).
//!
//! As paginas do ptah levam tudo isso numa prop `ptah` (o `data-boot` do PHP),
//! entao o layout desenha completo no primeiro quadro; numa troca de pagina do
//! Inertia o layout ja esta montado e o boot nao e calculado de novo.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use laravel::prelude::*;
use serde_json::{Value, json};

use crate::auth::{self, AuthUser};
use crate::menu::{self, MenuConfig};
use crate::personal;
use crate::screens;

type Resolve = for<'a> fn(&'a Request) -> Pin<Box<dyn Future<Output = laravel::Result<Option<Value>>> + Send + 'a>>;

static USER: OnceLock<Resolve> = OnceLock::new();

/// O usuario do app para o layout e o menu pessoal (o `.auth::<U>()` ou o `.user::<U>()` do provider).
pub(crate) fn set_user<U: AuthUser>() {
    let _ = USER.set(resolve::<U>);
    auth::store::set_users::<U>();
}

fn resolve<U: AuthUser>(request: &Request) -> Pin<Box<dyn Future<Output = laravel::Result<Option<Value>>> + Send + '_>> {
    Box::pin(async move {
        let user: Option<U> = request.user().await?;
        match user {
            Some(user) => Ok(Some(serde_json::to_value(user.auth_id())?)),
            None => Ok(None),
        }
    })
}

/// O app registrou o tipo do usuario (`.auth::<U>()` ou `.user::<U>()`).
pub(crate) fn has_user() -> bool {
    USER.get().is_some()
}

/// O id de quem esta logado; None sem login ou sem o usuario registrado no provider.
pub(crate) async fn user_id(request: &Request) -> laravel::Result<Option<Value>> {
    match USER.get() {
        Some(resolve) => resolve(request).await,
        None => Ok(None),
    }
}

/// O menu pessoal vale para este usuario (`PersonalMenu::enabled`).
fn personal_on(settings: &MenuConfig, user: Option<&Value>) -> bool {
    settings.personal && user.is_some()
}

/// A resposta de `GET /ptah/api/menu` (`StackBoot::menu`): a arvore na ordem do
/// usuario, a lista da busca, o menu pessoal, a marca e a barra do topo.
/// `path`: marca o item ativo (a pagina pedida).
pub(crate) async fn menu_payload(request: &Request, user: Option<&Value>, path: Option<&str>) -> laravel::Result<Value> {
    let settings = menu::settings();
    let tree = menu::tree(request, &settings).await?;
    let flat = menu::flat(&tree);
    let jump = menu::shows_jump(&settings, &flat);

    let enabled = personal_on(&settings, user);
    let layer = match (enabled, user) {
        (true, Some(id)) => personal::load(id).await?,
        _ => personal::Layer::default(),
    };
    let (mut data, favorites) = personal::apply(&tree, &layer);
    if let Some(path) = path {
        menu::mark_active(&mut data, path);
    }

    let mut payload = json!({
        "data": data,
        "flat": flat,
        "personal": {
            "enabled": enabled,
            "url": if enabled { Some(PERSONAL_URL) } else { None },
            "favorites": favorites,
            "layer": if enabled { layer.to_json() } else { Value::Null },
        },
        "jump": jump,
        "brand": brand(),
        "shell": shell_extras(request, user).await?,
    });
    if settings.global_search && user.is_some() {
        payload["search"] = json!({ "url": crate::global_search::URL });
    }
    Ok(payload)
}

/// A barra do topo (`StackPage::shell`): o seletor de empresa (modulo de empresas), o sino (o
/// `NavbarSlot`: com a central de notificacoes ligada, o de verdade; sem ela, o estatico — a nao
/// ser que `PTAH_NAVBAR_NOTIFICATIONS` o esconda) e os links de administracao que esta pessoa pode
/// abrir — empresas e configuracoes para quem administra a estrutura, as telas do RBAC so para
/// MASTER; com o assistente de IA ligado, o chat e a tela de provedores.
async fn shell_extras(request: &Request, user: Option<&Value>) -> laravel::Result<Value> {
    let settings = crate::modules::current();
    let logged = user.is_some();
    let manages = logged && crate::permission::can_manage_structure(request).await?;
    let structure = manages && settings.company_on();
    let master = logged && settings.permissions && crate::permission::is_master(request).await?;
    let ai_on = logged && crate::ai::current().enabled;
    let ai_admin = ai_on && crate::ai::turn::manages_ai_config(request).await;
    let candidates = [
        ("/ptah-companies", "navbar_admin_company", "bx bx-buildings", structure),
        ("/ptah-departments", "navbar_admin_departments", "bx bx-sitemap", master),
        ("/ptah-roles", "navbar_admin_roles", "bx bx-shield-quarter", master),
        ("/ptah-pages", "navbar_admin_pages", "bx bx-layer", master),
        ("/ptah-users-acl", "navbar_admin_users", "bx bx-group", master && has_user()),
        ("/ptah-audit", "navbar_admin_audit", "bx bx-history", master && has_user()),
        ("/ptah-permission-guide", "navbar_admin_guide", "bx bx-book-open", master),
        // F4-B: o admin do menu (o modulo de menu), para quem administra a estrutura.
        ("/ptah-menu", "navbar_admin_menu", "bx bx-menu", manages && crate::menu::module_on()),
        // Extensao do Rust (o StackPage do PHP nao lista a tela): com alguma configuracao declarada.
        ("/ptah-settings", "settings_title", "bx bx-cog", manages && !crate::system_settings::definitions().is_empty()),
        // F5-B: os provedores de IA, para quem tem `read` em `ai.config` ou e MASTER.
        ("/ptah-ai/models", "navbar_admin_ai_models", "bx bx-bot", ai_admin),
    ];
    let admin: Vec<Value> = candidates
        .iter()
        .filter(|(_, _, _, allowed)| *allowed)
        .map(|(url, label, icon, _)| json!({ "label": crate::ai::t(label), "url": url, "icon": icon }))
        .collect();
    let bell = crate::notification::current();
    let (notifications, static_bell) = bell_flags(logged, bell.enabled, bell.slot());
    Ok(json!({
        "company_switcher": logged && settings.company_on(),
        "notifications": notifications,
        "static_bell": static_bell,
        // O assistente flutuante do layout (`StackPage::shell`).
        "ai_chat": ai_on,
        "admin": admin,
    }))
}

/// O sino da barra (`StackPage::shell`): o de verdade com o modulo ligado e o lugar nao escondido;
/// sem ele, o estatico do PHP so com o lugar no padrao (sem `PTAH_NAVBAR_NOTIFICATIONS`).
fn bell_flags(logged: bool, enabled: bool, slot: crate::notification::Slot) -> (bool, bool) {
    let notifications = logged && enabled && slot != crate::notification::Slot::Hidden;
    (notifications, logged && !notifications && slot == crate::notification::Slot::Default)
}

/// A marca do layout: o APP_NAME e o logo (`PTAH_BRAND_LOGO`, `PTAH_BRAND_LOGO_DARK`).
fn brand() -> Value {
    let (logo, logo_dark) = crate::settings::current().brand_logos();
    json!({ "name": laravel::config().app.name, "logo": logo, "logo_dark": logo_dark })
}

/// Onde a camada pessoal e salva (a mesma rota do ptah PHP).
pub const PERSONAL_URL: &str = "/ptah/menu/personal";

/// Quem esta logado, para o menu da conta (`StackBoot::me`). `company_id`: a empresa ativa (com o
/// modulo de empresas; sem ele, null).
pub(crate) async fn me_payload(request: &Request, user: Option<&Value>) -> laravel::Result<Value> {
    let company = if crate::modules::current().company_on() && user.is_some() { crate::company::current(request).await? } else { None };
    let person = match user {
        Some(id) => {
            let account = auth::store::UserRef { id: id.clone() };
            let row = account.row().await?;
            Some(json!({
                "id": id,
                "name": auth::store::text(&row, "name").unwrap_or_default(),
                "email": auth::store::text(&row, "email").unwrap_or_default(),
                "photo_url": auth::photo_url(&row).await,
            }))
        }
        None => None,
    };
    let mut payload = json!({
        "user": person,
        "company_id": company,
        "locale": crate::lang::current().code(),
        "screens": screens::keys(),
    });
    if let Some(by) = crate::impersonation::inside(request, crate::permission::service::int_id(user)) {
        payload["impersonation"] = crate::impersonation::bar(&by);
    }
    Ok(payload)
}

/// A prop `ptah` de toda pagina com o layout: o boot (menu e "me") na primeira
/// carga do documento e os enderecos da barra do topo.
///
/// Para uma pagina do app usar o mesmo layout:
///
/// ```ignore
/// pub async fn show(request: Request) -> laravel::Result<Page> {
///     Ok(inertia::render("Relatorios", props! { ptah => ptah::layout_props(&request).await? }))
/// }
/// ```
///
/// (sem a prop o layout tambem funciona: busca o menu e o usuario pela API).
pub async fn layout_props(request: &Request) -> laravel::Result<Value> {
    // Uma visita do Inertia troca so o conteudo: o layout ja esta na tela.
    let boot = if request.header("X-Inertia").is_some() {
        Value::Null
    } else {
        let user = user_id(request).await?;
        // A carga do documento confere a empresa da sessao (`initSession` do seletor): uma
        // empresa de que a pessoa nao participa mais vira a padrao dela.
        let company_on = crate::modules::current().company_on() && user.is_some();
        if company_on {
            crate::company::init_session(request).await?;
        }
        let menu = menu_payload(request, user.as_ref(), Some(request.path())).await?;
        let switcher = if company_on { crate::company::switcher_payload(request).await? } else { Value::Null };
        json!({
            "menu": menu,
            "me": me_payload(request, user.as_ref()).await?,
            "switcher": switcher,
        })
    };
    let with_auth = auth::enabled();
    Ok(json!({
        "boot": boot,
        "api": "/ptah/api",
        "brand": laravel::config().app.name,
        "locale": crate::lang::current().code(),
        "home": auth::options().home,
        "profile": if with_auth { Some("/profile") } else { None },
        "logout": with_auth,
        "theme_mode": if with_auth { Some("/ptah/appearance/theme-mode") } else { None },
    }))
}

// ── Rotas ─────────────────────────────────────────────────────────────────

/// `GET /ptah/api/menu`.
pub async fn menu(request: Request) -> laravel::Result<Json<Value>> {
    let user = user_id(&request).await?;
    Ok(Json(menu_payload(&request, user.as_ref(), None).await?))
}

/// `GET /ptah/api/me`.
pub async fn me(request: Request) -> laravel::Result<Json<Value>> {
    let user = user_id(&request).await?;
    Ok(Json(me_payload(&request, user.as_ref()).await?))
}

/// `PUT /ptah/menu/personal`: grava a camada conferida contra o menu que o usuario ve. 404 desligado.
pub async fn save_personal(request: Request) -> laravel::Result<Json<Value>> {
    let settings = menu::settings();
    let user = user_id(&request).await?;
    let Some(id) = user.filter(|_| settings.personal) else { laravel::abort!(404) };
    let raw = request.json::<Value>().unwrap_or(Value::Null);
    let tree = menu::tree(&request, &settings).await?;
    let layer = personal::save(&id, &raw, &tree).await?;
    Ok(Json(json!({ "data": layer.to_json() })))
}

pub(crate) fn routes(route: &mut Router) {
    route.get("/ptah/api/menu", menu);
    route.get("/ptah/api/me", me);
    route.put(PERSONAL_URL, save_personal);
    route.get(crate::global_search::URL, crate::global_search::index);
    // O sino (a central de notificacoes; desligada: `enabled: false` e as acoes 404).
    route.get("/ptah/api/notifications", crate::notification::bell::index);
    route.post("/ptah/api/notifications/read-all", crate::notification::bell::read_all);
    route.post("/ptah/api/notifications/{id}/open", crate::notification::bell::open);
    route.post("/ptah/api/notifications/{id}/dismiss", crate::notification::bell::dismiss_one);
    // O painel de exportacoes (a exportacao em fila: crate::export::queue).
    route.get("/ptah/api/exports", crate::export::queue::list);
    route.delete("/ptah/api/exports/{id}", crate::export::queue::remove);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn o_sino_da_barra_pelo_navbar_slot() {
        use crate::notification::Slot;
        // ForgeNavbarNotificationSlotTest / StackPage::shell
        assert_eq!(bell_flags(true, false, Slot::Default), (false, true), "sem o modulo: o sino estatico do PHP");
        assert_eq!(bell_flags(true, false, Slot::Hidden), (false, false));
        assert_eq!(bell_flags(true, true, Slot::Component), (true, false));
        assert_eq!(bell_flags(true, true, Slot::Default), (true, false));
        assert_eq!(bell_flags(true, true, Slot::Hidden), (false, false), "none esconde ate o de verdade");
        assert_eq!(bell_flags(false, true, Slot::Component), (false, false), "visitante: nada");
    }

    #[test]
    fn menu_pessoal_desligado_ate_o_projeto_ligar() {
        let settings = MenuConfig::defaults();
        assert!(!settings.personal);
        assert_eq!(settings.driver, "config");
        assert!(!personal_on(&settings, Some(&json!(1))));
        // O padrao que o env le e o mesmo.
        let source = include_str!("menu.rs");
        assert!(source.contains("#[env(\"PTAH_MENU_PERSONAL\", default = false)]"));
        assert!(source.contains("#[env(\"PTAH_MENU_DRIVER\", default = \"config\")]"));

        let on = MenuConfig { personal: true, ..MenuConfig::defaults() };
        assert!(personal_on(&on, Some(&json!(1))));
        // Sem ninguem logado nao ha camada.
        assert!(!personal_on(&on, None));
    }
}
