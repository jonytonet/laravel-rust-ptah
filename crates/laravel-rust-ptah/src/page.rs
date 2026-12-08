//! A pagina de uma tela: o Inertia renderiza `Ptah/Crud` (o componente que o
//! `ptah:install`/`ptah:forge` poe em resources/js/pages/Ptah/Crud.tsx), com a
//! chave e o titulo da tela, dentro do layout do ptah. O resto vem da API.

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;

use crate::config;
use crate::gate::{self, Action};
use crate::screens;

pub async fn show(request: Request) -> laravel::Result<Page> {
    let Some(screen) = screens::by_page(request.path()) else { laravel::abort!(404) };
    gate::authorize(&screen, &request, Action::Read).await?;
    let title = config::load(&screen).await?.map_or_else(|| screen.key.clone(), |cfg| cfg.title);

    // A prop `ptah`: o layout (menu, usuario, barra do topo) — veja shell::layout_props.
    let ptah = crate::shell::layout_props(&request).await?;
    // `Screen::component`: a pagina propria do app para esta tela (o mapa `pages` do PHP).
    let component = screen.component.clone().unwrap_or_else(|| "Ptah/Crud".to_owned());
    Ok(inertia::render(&component, props! { screen => screen.key, title => title, ptah => ptah, locale => crate::lang::current().code() }))
}

/// As paginas de administracao (os modulos de empresas e permissoes): o caminho do PHP e a
/// pagina Inertia (`resources/js/pages/Ptah/Admin/*.tsx`, postas pelo `ptah:install`) com a tela
/// do @ptah-ui/kit. (caminho, componente, chave do titulo, so MASTER).
pub(crate) const ADMIN_PAGES: [(&str, &str, &str, bool); 7] = [
    ("/ptah-companies", "Ptah/Admin/Companies", "navbar_admin_company", false),
    ("/ptah-departments", "Ptah/Admin/Departments", "navbar_admin_departments", true),
    ("/ptah-roles", "Ptah/Admin/Roles", "navbar_admin_roles", true),
    ("/ptah-pages", "Ptah/Admin/Pages", "navbar_admin_pages", true),
    ("/ptah-users-acl", "Ptah/Admin/Users", "navbar_admin_users", true),
    ("/ptah-audit", "Ptah/Admin/Audit", "navbar_admin_audit", true),
    ("/ptah-permission-guide", "Ptah/Admin/PermissionGuide", "navbar_admin_guide", true),
];

/// Uma pagina de administracao: empresas para quem administra a estrutura
/// (`ptah_can_manage_structure`), o resto so para MASTER (403 para os outros).
pub async fn admin(request: Request) -> laravel::Result<Page> {
    let Some((_, component, title, master)) = ADMIN_PAGES.iter().find(|(path, ..)| *path == request.path()) else { laravel::abort!(404) };
    let allowed = if *master { crate::permission::is_master(&request).await? } else { crate::permission::can_manage_structure(&request).await? };
    if !allowed {
        laravel::abort!(403);
    }
    let ptah = crate::shell::layout_props(&request).await?;
    Ok(inertia::render(*component, props! { title => crate::lang::t(title), ptah => ptah, locale => crate::lang::current().code() }))
}

/// `/ptah/exports`: o painel de exportacoes (a pagina Inertia `Ptah/Exports`, com o
/// `PtahExportsPanel` do @ptah-ui/kit), dentro do layout.
pub async fn exports(request: Request) -> laravel::Result<Page> {
    let ptah = crate::shell::layout_props(&request).await?;
    Ok(inertia::render("Ptah/Exports", props! { title => crate::lang::t("exports_panel_title"), ptah => ptah, locale => crate::lang::current().code() }))
}
