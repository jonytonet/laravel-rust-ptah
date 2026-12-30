//! laravel-rust-ptah — CRUD low-code e scaffolding para o Laravel for Rust.
//!
//! Telas registradas pelo app, com a config no mesmo formato do ptah PHP
//! (tabela `crud_configs`), servidas no mesmo contrato da API headless
//! (docs/HeadlessApi.md do ptah). O frontend e o pacote npm `@ptah-ui/kit`.
//!
//! ```ignore
//! // src/app.rs
//! .with_providers(|providers| {
//!     providers.add(ptah::PtahServiceProvider::new().screens(crate::ptah_screens::screens()));
//! })
//! ```
//!
//! O modulo de auth (login, 2FA, perfil) e opcional: `.auth::<crate::models::User>()`
//! (veja o modulo `auth`).
//!
//! Toda pagina do ptah vem dentro do layout (sidebar com o menu, barra do topo,
//! menu pessoal): o menu sao as telas com pagina mais o que o app declara com
//! `.menu(ptah::MenuItem::link("Painel", "/dashboard"))`, ou a tabela `menus`
//! com `PTAH_MENU_DRIVER=database`. O menu pessoal liga com `PTAH_MENU_PERSONAL=true`.
//!
//! O idioma (`PTAH_LOCALE`: pt_BR ou en), o logo e as cores da marca estao em
//! [`PtahConfig`]. O `ptah:install` poe `{{ ptah_html_attributes() }}` e
//! `{{ ptah_head() }}` no `resources/views/app.html` (o tema salvo pintado no
//! primeiro quadro) e as paginas de erro em `resources/views/errors`.
//!
//! Modulos opcionais (desligados por padrao, como no PHP): empresas e RBAC (`ptah::ModulesConfig`),
//! a central de notificacoes com o sino (`ptah::notification`, `PTAH_MODULE_NOTIFICATIONS`) e as
//! configuracoes do sistema (`ptah::system_settings`, `ptah::setting`, `ptah:settings:install`).

mod admin;
mod aggregate;
// F5-B: o assistente de IA (chat, provedores, ferramentas, confirmacao, comandos, anexos).
pub mod ai;
mod attachments;
mod auth;
mod boards;
mod details;
mod dialect;
mod conflict;
mod draft;
mod history;
mod import;
mod realtime;
mod write;
mod company;
mod bulk;
mod catalog;
mod action_visibility;
mod cell_method;
mod coerce;
mod config;
// F4-B: a tabela crud_configs + o validador; o editor visual; a CLI ptah:config*; ptah:field e
// ptah:blueprint; o dashboard; o admin do menu.
mod blueprint;
mod config_cli;
mod config_editor;
mod crud_store;
mod dashboard;
// F5-A: os comandos de diagnostico, o servidor MCP, o JSON Schema/IDE e as skills de agente.
mod devtools;
mod field_cmd;
mod menu_admin;
mod document;
mod expr;
mod filters;
mod forge;
mod forge_gen;
mod form;
mod gate;
mod global_search;
mod hooks;
mod impersonation;
mod install;
// F5-B: a stack Vue do ptah:install / ptah:forge.
mod install_vue;
mod lang;
mod listing;
mod listing_charts;
mod listing_tabs;
mod mask;
mod menu;
mod modules;
pub mod notification;
mod page;
mod panel;
pub mod permission;
mod personal;
mod php;
mod plugin;
mod prefs;
mod qs;
mod relations;
mod request_memo;
mod render;
mod links;
mod repeater;
mod rich_text;
mod row;
mod runtime;
mod screens;
mod sd;
mod settings;
mod shell;
pub mod system_settings;
mod upload;
mod validate;
mod export;

use laravel::auth::Authenticate;
use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::http::middleware::LimitUploads;
use laravel::routing::Router;

pub use ai::{AiCommand, AiConfig, AiFuture, AiPreview, AiTool, AiToolContext};
pub use auth::{AuthOptions, AuthUser};
pub use bulk::{BulkActionHandler, BulkFuture};
pub use action_visibility::ActionVisibility;
pub use cell_method::{CellMethod, arg_text as cell_arg_text};
pub use dashboard::{StatFuture, Widget};
pub use devtools::pending_migrations;
pub use gate::{Action, Gate, GateFuture};
pub use hooks::{CrudHooks, HookContext, HookError, HookFuture, Record};
pub use sd::{LookupFuture, LookupItem, SearchDropdownSource};
pub use menu::{MenuConfig, MenuItem, clear_cache as clear_menu_cache};
pub use modules::ModulesConfig;
pub use panel::{Panel, PanelCard, PanelDetail, PanelEvent, PanelItem, PanelList, PanelMark, PanelView, Tone};
pub use notification::{
    Notification, NotificationsConfig, PtahNotificationCreated, channels as notification_channels, notify, notify_all, notify_current, notify_masters, notify_role,
};
pub use system_settings::{SettingDef, SettingsConfig, reset_setting, set_setting, setting, setting_in, setting_or};
pub use plugin::{FieldFill, FieldType, Plugin, PluginFuture, PluginRegistry, RecordEvent, RecordListener, record_changed};
pub use permission::{can, can_in, can_manage_config, can_manage_structure, clear_permission_cache, has_role, is_master, permissions, require_master, require_permission};
pub use history::record_history;
pub use impersonation::{Impersonator, impersonator, require_own_account};
pub use realtime::{PtahScreenChanged, crud_channels, screen_changed};
pub use row::JsonRow;
pub use screens::{Screen, keys as screen_keys};
pub use settings::PtahConfig;
pub use shell::layout_props;

// As migracoes embutidas do crate, uma funcao por pasta (o `migrations!` do Laravel for Rust 0.2
// e declarado no nivel do modulo); o `register` liga so as dos modulos ligados.
laravel::db::migrations!(fn core_migrations = "database/migrations");
laravel::db::migrations!(fn auth_migrations = "database/auth_migrations");
laravel::db::migrations!(fn company_migrations = "database/company_migrations");
laravel::db::migrations!(fn permission_migrations = "database/permission_migrations");
laravel::db::migrations!(fn notification_migrations = "database/notification_migrations");
laravel::db::migrations!(fn ai_migrations = "database/ai_migrations");
laravel::db::migrations!(fn menu_migrations = "database/menu_migrations");

#[derive(Clone, Default)]
pub struct PtahServiceProvider {
    /// Os plugins (`plugin`), na ordem em que registram.
    plugins: Vec<std::sync::Arc<dyn Plugin>>,
    screens: Vec<Screen>,
    /// As rotas do modulo de auth, ja com o tipo do usuario do app.
    auth: Option<fn(&mut Router)>,
    auth_options: AuthOptions,
    /// Os itens do menu declarados pelo app (driver `config`).
    menu: Vec<MenuItem>,
    /// Os handlers das acoes em massa configuradas (`bulkActions[].method`).
    bulk: Vec<(String, std::sync::Arc<dyn BulkActionHandler>)>,
    /// As funcoes dos `colsMetodoCustom` (nome normalizado, funcao).
    cell_methods: Vec<(String, CellMethod)>,
    /// As funcoes dos `actionVisibleWhen: "@Nome"` (nome normalizado, funcao).
    action_visibility: Vec<(String, ActionVisibility)>,
    /// As fontes dos searchdropdown no modo `service`.
    lookups: Vec<(String, std::sync::Arc<dyn SearchDropdownSource>)>,
    /// Os presets e as mascaras do app (`mask_preset`, `mask`).
    masks: mask::Registry,
    /// O `Gate` do app (`gate`): o driver `gate` das permissoes e as habilidades sem gate na tela.
    app_gate: Option<std::sync::Arc<dyn Gate>>,
    /// As rotas da tela de usuarios do RBAC, com o tipo do usuario do app.
    access: Option<fn(&mut Router)>,
    impersonation: Option<fn(&mut Router)>,
    /// As configuracoes do sistema declaradas (`setting`, `settings`): o `config/ptah-settings.php`.
    settings: Vec<(String, system_settings::SettingDef)>,
    /// Os widgets do dashboard (grupo, definicao): o `config/ptah-dashboard.php` do PHP.
    widgets: Vec<(String, Widget)>,
    /// As ferramentas e os /comandos do assistente de IA (o `ptah.ai_agent.tools` / `commands`).
    ai_tools: Vec<std::sync::Arc<dyn AiTool>>,
    ai_commands: Vec<(String, AiCommand)>,
}

impl PtahServiceProvider {
    pub fn new() -> Self {
        Self::default()
    }

    /// Instala um plugin: `.plugin(ptah_br::Br::new())`. O que o app registra com o mesmo nome
    /// ganha do que o plugin registra; dois plugins com o mesmo nome param o app ao iniciar.
    #[must_use]
    pub fn plugin(mut self, plugin: impl Plugin) -> Self {
        self.plugins.push(std::sync::Arc::new(plugin));
        self
    }

    #[must_use]
    pub fn add(mut self, screen: Screen) -> Self {
        self.screens.push(screen);
        self
    }

    /// As telas de `src/ptah_screens.rs` (o arquivo que o `ptah:forge` mantem).
    #[must_use]
    pub fn screens(mut self, screens: impl IntoIterator<Item = Screen>) -> Self {
        self.screens.extend(screens);
        self
    }

    /// Liga o modulo de auth do ptah (login, esqueci a senha, 2FA, perfil)
    /// para o usuario do app, com as opcoes padrao.
    ///
    /// No `with_auth` do app, `auth.discover("ptah")`: e o que marca o
    /// `/login` do ptah como a pagina de login do `Authenticate`.
    #[must_use]
    pub fn auth<U: AuthUser>(self) -> Self {
        self.auth_with::<U>(AuthOptions::default())
    }

    /// `auth` com opcoes: `AuthOptions::default().home("/painel")`.
    #[must_use]
    pub fn auth_with<U: AuthUser>(mut self, options: AuthOptions) -> Self {
        shell::set_user::<U>();
        self.access = Some(permission::access::routes::<U>);
        self.impersonation = Some(impersonation::routes::<U>);
        self.auth = Some(auth::routes::<U>);
        self.auth_options = options;
        self
    }
}

impl PtahServiceProvider {
    /// Um item (ou grupo) do menu, antes das telas automaticas (driver `config`).
    ///
    /// `.menu(ptah::MenuItem::group("Cadastros").icon("bx bx-folder").child(ptah::MenuItem::link("Clientes", "/customers")))`
    #[must_use]
    pub fn menu(mut self, item: MenuItem) -> Self {
        self.menu.push(item);
        self
    }

    /// O handler das acoes em massa que a config nomeia com `"method": "Nome@chave"`:
    /// `.bulk_handler("PedidosEmMassa", PedidosEmMassa)`. A chave depois do `@` e entregue a ele.
    #[must_use]
    pub fn bulk_handler(mut self, name: &str, handler: impl BulkActionHandler) -> Self {
        self.bulk.push((name.to_owned(), std::sync::Arc::new(handler)));
        self
    }

    /// A funcao de um `colsMetodoCustom`, pelo nome que a config usa: a config
    /// `"CellFormatter\dateTime(%created_at%, 'd/m/Y H:i')"` chama a registrada como
    /// `"CellFormatter\dateTime"` (com ou sem `App\Services\`, com `/` ou `\`, sem diferenciar
    /// maiusculas). Recebe os argumentos ja resolvidos (`%campo%` e o valor da linha) e a linha;
    /// o texto devolvido e escapado, salvo `colsMetodoRaw: true`.
    ///
    /// `.cell_method("CellFormatter\\json", |args, _row| args.first().map(ptah::cell_arg_text).unwrap_or_default())`
    #[must_use]
    pub fn cell_method<F>(mut self, name: &str, method: F) -> Self
    where
        F: Fn(&[serde_json::Value], &serde_json::Map<String, serde_json::Value>) -> String + Send + Sync + 'static,
    {
        let key = cell_method::normalize(name);
        self.cell_methods.retain(|(n, _)| *n != key);
        self.cell_methods.push((key, std::sync::Arc::new(method)));
        self
    }

    /// A funcao de um `actionVisibleWhen: "@Nome"`: decide, linha a linha, se a acao aparece. O nome
    /// vale sem o `@` e sem `\` inicial (`@\App\X` == `App\X`) e sem diferenciar maiusculas.
    /// Nao registrada, a acao fica escondida (falha fechada) com um aviso.
    ///
    /// `.action_visibility("App\\CrudActions\\PodeBaixarTitulo", |row| row.get("status").and_then(|v| v.as_str()) == Some("aberto"))`
    #[must_use]
    pub fn action_visibility<F>(mut self, name: &str, function: F) -> Self
    where
        F: Fn(&serde_json::Map<String, serde_json::Value>) -> bool + Send + Sync + 'static,
    {
        let key = action_visibility::normalize(name);
        self.action_visibility.retain(|(n, _)| *n != key);
        self.action_visibility.push((key, std::sync::Arc::new(function)));
        self
    }

    /// A fonte de um searchdropdown `service`: a config aponta `colsSDModel: "Nome\\chave"`
    /// (ou `colsSDService: "Nome"` + `colsSDServiceMethod: "chave"`); a chave e entregue a ela.
    #[must_use]
    pub fn lookup_source(mut self, name: &str, source: impl SearchDropdownSource) -> Self {
        self.lookups.push((name.to_owned(), std::sync::Arc::new(source)));
        self
    }

    /// Liga um preset de mascaras (`br`), como o `PtahMask::preset('br')` no provider do PHP.
    /// Por padrao nenhum esta ligado (como no PHP); `PTAH_MASK_PRESETS=br` tambem liga.
    #[must_use]
    pub fn mask_preset(mut self, name: &str) -> Self {
        let name = name.trim().to_ascii_lowercase();
        if !name.is_empty() && !self.masks.presets.contains(&name) {
            self.masks.presets.push(name);
        }
        self
    }

    /// Uma mascara do app (o `PtahMask::define` / `config/ptah-masks.php`): os padroes (`0`
    /// digito, `A` letra, `*` letra ou digito) e o que vai ao banco (`digits`, `alnum`, `upper`,
    /// `lower`, `trim`, `decimal`, `raw`). Ganha do preset e das embutidas.
    ///
    /// `.mask("zip_us", &["00000", "00000-0000"], "digits")`
    #[must_use]
    pub fn mask(mut self, name: &str, patterns: &[&str], store: &str) -> Self {
        let name = name.trim().to_ascii_lowercase();
        self.masks.custom.retain(|(n, _)| *n != name);
        self.masks.custom.push((name, mask::define(patterns, store)));
        self
    }

    /// O usuario do app para o layout e o menu pessoal, sem o modulo de auth
    /// do ptah (o app tem o seu login). Com `.auth::<U>()` nao precisa.
    #[must_use]
    pub fn user<U: AuthUser>(mut self) -> Self {
        shell::set_user::<U>();
        self.access = Some(permission::access::routes::<U>);
        self.impersonation = Some(impersonation::routes::<U>);
        self
    }

    /// Uma configuracao do sistema (`/ptah-settings`, `ptah::setting`): uma entrada do
    /// `definitions` do `config/ptah-settings.php` do PHP.
    ///
    /// `.setting("invoice_due_days", ptah::SettingDef::integer("Vencimento").group("Financeiro").default(30).rules("min:0|max:365"))`
    #[must_use]
    pub fn setting(mut self, key: &str, def: system_settings::SettingDef) -> Self {
        self.settings.push((key.to_owned(), def));
        self
    }

    /// As configuracoes de `src/ptah_settings.rs` (o arquivo que o `ptah:settings:install` escreve).
    #[must_use]
    pub fn settings<K: Into<String>>(mut self, settings: impl IntoIterator<Item = (K, system_settings::SettingDef)>) -> Self {
        self.settings.extend(settings.into_iter().map(|(k, d)| (k.into(), d)));
        self
    }

    /// Um widget do dashboard (`/ptah/api/dashboard`, o `PtahDashboard` do @ptah-ui/kit):
    /// `.widget(ptah::Widget::stat("Clientes").table("customers"))`.
    #[must_use]
    pub fn widget(mut self, widget: Widget) -> Self {
        self.widgets.push((dashboard::DEFAULT_GROUP.to_owned(), widget));
        self
    }

    /// Um widget de um grupo proprio (`GET /ptah/api/dashboard?group=financeiro`, o
    /// `'financeiro' => [...]` do PHP).
    #[must_use]
    pub fn widget_in(mut self, group: &str, widget: Widget) -> Self {
        self.widgets.push((group.to_owned(), widget));
        self
    }

    /// Uma ferramenta do assistente de IA (`ptah.ai_agent.tools`): `.ai_tool(ContarClientes)`.
    #[must_use]
    pub fn ai_tool(mut self, tool: impl AiTool) -> Self {
        self.ai_tools.push(std::sync::Arc::new(tool));
        self
    }

    /// Um `/comando` do chat (`ptah.ai_agent.commands`): `.ai_command("lembrete", ptah::AiCommand::new("criar_lembrete"))`.
    #[must_use]
    pub fn ai_command(mut self, name: &str, command: AiCommand) -> Self {
        self.ai_commands.push((name.to_owned(), command));
        self
    }

    /// O `Gate` do app, como o `Gate` global do Laravel: com `PTAH_PERMISSION_DRIVER=gate` as
    /// permissoes das telas (`{identifier}.{action}`) e das colunas (a chave `colsPermission`)
    /// perguntam a ele (`allows_ability`); e responde as habilidades nomeadas da config quando a
    /// tela nao tem gate proprio.
    #[must_use]
    pub fn gate(mut self, gate: impl Gate) -> Self {
        self.app_gate = Some(std::sync::Arc::new(gate));
        self
    }
}

impl ServiceProvider for PtahServiceProvider {
    /// `PtahConfig` (PTAH_LOCALE, PTAH_BRAND_*, PTAH_COLOR_*) e `MenuConfig` (PTAH_MENU_*): o app pode mudar no `with_config` com `section_mut::<ptah::MenuConfig>()`.
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        if !self.plugins.is_empty() {
            // O que os plugins registram entra como se o app o tivesse declarado.
            let mut all = self.clone();
            let plugins = std::mem::take(&mut all.plugins);
            return plugin::install(all, &plugins, app).register(app);
        }
        let pages: Vec<String> = self.screens.iter().filter_map(|s| s.page.clone()).collect();
        let panels = self.screens.iter().any(|s| s.panel.is_some());
        screens::set(self.screens.clone());
        bulk::set(self.bulk.clone());
        cell_method::set(self.cell_methods.clone());
        action_visibility::set(self.action_visibility.clone());
        sd::set(self.lookups.clone());
        mask::set(self.masks.clone());
        menu::set_declared(self.menu.clone());
        system_settings::register(self.settings.clone());
        dashboard::set(self.widgets.clone());
        ai::register(self.ai_tools.clone(), self.ai_commands.clone());
        if let Some(gate) = self.app_gate.clone() {
            permission::set_app_gate(gate);
        }

        app.migrations().add(core_migrations());
        let auth_routes = self.auth;
        if auth_routes.is_some() {
            // So com o auth ligado: as colunas do 2FA/foto em users e user_preferences.
            app.migrations().add(auth_migrations());
            auth::set_options(self.auth_options.clone());
        }
        // Os modulos de empresas e permissoes (opt-in, como no PHP): as tabelas so com eles ligados.
        let modules = app.config().section::<ModulesConfig>().clone();
        if modules.company_on() {
            app.migrations().add(company_migrations());
        }
        if modules.permissions {
            app.migrations().add(permission_migrations());
        }
        // A central de notificacoes (PTAH_MODULE_NOTIFICATIONS): a tabela so com ela ligada.
        let notifications = app.config().section::<notification::NotificationsConfig>().enabled;
        if notifications {
            app.migrations().add(notification_migrations());
        }
        // O assistente de IA (PTAH_MODULE_AI_AGENT): as tabelas e as rotas so com ele ligado.
        let ai_on = app.config().section::<ai::AiConfig>().enabled;
        if ai_on {
            app.migrations().add(ai_migrations());
        }
        let access_routes = self.access;
        let impersonation_routes = self.impersonation;
        let attachment_upload_mb = {
            let kb = app.config().section::<PtahConfig>().attachments_max_kb.max(1);
            usize::try_from((kb.saturating_mul(attachments::MAX_FILES as u64) / 1024).saturating_add(2)).unwrap_or(usize::MAX)
        };
        // A tabela `menus` (o esquema do ptah PHP) so com o modulo de menu (`PTAH_MODULE_MENU`) ou o
        // driver `database`: o admin do menu (`/ptah-menu`) e o `ptah:menu-sync` vem com ela.
        let menu_on = modules.menu || app.config().section::<MenuConfig>().driver == "database";
        if menu_on {
            app.migrations().add(menu_migrations());
        }
        // O documento: a aparencia salva no <html> antes do JS (as funcoes ptah_* do MiniJinja,
        // o middleware que descobre a aparencia de quem pede) e o layout das paginas de erro.
        app.views().namespace("ptah", laravel::embed!("resources/views"));
        // /vendor/ptah/ptah-tokens.css: os tokens --ptah-* do ptah PHP (claro/escuro, os presets).
        app.routing().assets("ptah", laravel::embed!("public"));
        app.views().minijinja(document::register);
        app.middleware().web(|web| {
            web.append(document::share_document);
        });

        // Os comandos #[command] do crate: ptah:install, ptah:forge.
        app.discover(env!("CARGO_CRATE_NAME"));
        // A limpeza das exportacoes em fila vencidas (`ptah:export-prune`), de hora em hora,
        // quando o app roda o agendador (`schedule:run`/`schedule:work`).
        app.schedule().command("ptah:export-prune").hourly();

        // Grupo web: sessao do app e protecao de CSRF; Authenticate: so logado
        // (uma chamada JSON de visitante recebe 401). O mesmo caminho do ptah
        // PHP (`/ptah/api/crud`), que e o padrao do PtahApi do frontend.
        app.routing().web(move |route| {
            if let Some(register) = auth_routes {
                register(route);
            }
            // O download da exportacao e a tela de impressao: o link de uso unico que o
            // `export` devolveu (o dono e conferido no handler).
            route.middleware(Authenticate).group(|route| {
                route.get("/ptah/export/download/{token}", export::download);
                route.get("/ptah/print/{token}", export::print);
                // O arquivo de uma exportacao em fila (o dono e o gate da tela conferidos ali).
                route.get("/ptah/export/file/{id}", export::queue::file);
                // O painel de exportacoes (a pagina Inertia `Ptah/Exports`).
                route.get("/ptah/exports", page::exports);
            });
            // Os modulos: o seletor de empresa (todo logado), empresas (quem administra a
            // estrutura, conferido no handler) e as telas do RBAC (so MASTER).
            if modules.company_on() {
                route.middleware(Authenticate).group(|route| {
                    route.get("/ptah/api/admin/company-switcher", company::switcher);
                    route.post("/ptah/api/admin/company-switcher", company::switch);
                    route.get("/ptah/api/admin/companies", company::companies);
                    route.post("/ptah/api/admin/companies", company::store_company);
                    route.get("/ptah/api/admin/companies/{id}", company::company);
                    route.put("/ptah/api/admin/companies/{id}", company::update_company);
                    route.delete("/ptah/api/admin/companies/{id}", company::destroy_company);
                    route.post("/ptah/api/admin/companies/{id}/logo", company::logo);
                    route.delete("/ptah/api/admin/companies/{id}/logo", company::remove_logo);
                    route.get("/ptah-companies", page::admin);
                });
            }
            if modules.permissions {
                route.middleware((Authenticate, permission::require_master)).group(|route| {
                    route.get("/ptah/api/admin/departments", company::departments);
                    route.post("/ptah/api/admin/departments", company::store_department);
                    route.get("/ptah/api/admin/departments/{id}", company::department);
                    route.put("/ptah/api/admin/departments/{id}", company::update_department);
                    route.delete("/ptah/api/admin/departments/{id}", company::destroy_department);
                    route.get("/ptah/api/admin/roles", permission::admin::roles);
                    route.post("/ptah/api/admin/roles", permission::admin::store_role);
                    route.get("/ptah/api/admin/roles/{id}", permission::admin::role);
                    route.put("/ptah/api/admin/roles/{id}", permission::admin::update_role);
                    route.delete("/ptah/api/admin/roles/{id}", permission::admin::destroy_role);
                    route.get("/ptah/api/admin/roles/{id}/permissions", permission::admin::permissions);
                    route.put("/ptah/api/admin/roles/{id}/permissions", permission::admin::save_permissions);
                    route.get("/ptah/api/admin/pages", permission::admin::pages);
                    route.post("/ptah/api/admin/pages", permission::admin::store_page);
                    route.put("/ptah/api/admin/pages/{id}", permission::admin::update_page);
                    route.delete("/ptah/api/admin/pages/{id}", permission::admin::destroy_page);
                    route.get("/ptah/api/admin/pages/{id}/objects", permission::admin::objects);
                    route.post("/ptah/api/admin/pages/{id}/objects", permission::admin::store_object);
                    route.put("/ptah/api/admin/pages/{page}/objects/{object}", permission::admin::update_object);
                    route.delete("/ptah/api/admin/pages/{page}/objects/{object}", permission::admin::destroy_object);
                    route.get("/ptah/api/admin/permission-guide", permission::admin::guide);
                    if let Some(register) = access_routes {
                        register(route);
                    }
                });
                // Nao so para o MASTER: o objeto `ptah.impersonate` tambem abre, e a volta roda como a
                // pessoa em quem se entrou.
                if let (true, Some(register)) = (modules.impersonation, impersonation_routes) {
                    route.middleware(Authenticate).group(register);
                }
                route.middleware(Authenticate).group(|route| {
                    for (path, ..) in page::ADMIN_PAGES.iter().filter(|(_, _, _, master)| *master) {
                        if access_routes.is_none() && (*path == "/ptah-users-acl" || *path == "/ptah-audit") {
                            continue;
                        }
                        route.get(path, page::admin);
                    }
                });
            }
            // F4-B: o admin do menu (o modulo de menu), para quem administra a estrutura (no handler).
            if menu_on {
                route.middleware(Authenticate).group(|route| {
                    route.get("/ptah-menu", menu_admin::page);
                    route.get("/ptah/api/admin/menu", menu_admin::index);
                    route.post("/ptah/api/admin/menu", menu_admin::store);
                    route.get("/ptah/api/admin/menu/{id}", menu_admin::show);
                    route.put("/ptah/api/admin/menu/{id}", menu_admin::update);
                    route.post("/ptah/api/admin/menu/{id}/toggle", menu_admin::toggle);
                    route.delete("/ptah/api/admin/menu/{id}", menu_admin::destroy);
                });
            }
            // F5-B: o assistente de IA (a tela de provedores confere `ai.config` no handler).
            if ai_on {
                route.middleware(Authenticate).group(ai::api::routes);
            }
            // As configuracoes do sistema: sempre carregadas, como no PHP (sem a tabela, a tela
            // explica como instalar); quem administra a estrutura e conferido no handler.
            route.middleware(Authenticate).group(|route| {
                route.get("/ptah-settings", system_settings::page::show);
                route.get("/ptah/api/admin/settings", system_settings::page::index);
                route.put("/ptah/api/admin/settings", system_settings::page::save);
                route.post("/ptah/api/admin/settings/{key}/reset", system_settings::page::reset_one);
            });
            route.middleware(Authenticate).group(|route| {
                // O layout: menu, "me", menu pessoal e os extras da barra do topo (o sino).
                shell::routes(route);
                // F4-B: os widgets do dashboard (o `ShellApiController::dashboard`).
                route.get("/ptah/api/dashboard", dashboard::index);
                if panels {
                    route.get("/ptah/api/panels/{screen}", panel::show);
                    route.post("/ptah/api/panels/{screen}/run", panel::run);
                    route.get("/ptah/api/panels/{screen}/cards/{card}", panel::show_card);
                    route.post("/ptah/api/panels/{screen}/cards/{card}/run", panel::run_card);
                }
                for path in &pages {
                    route.get(path, page::show);
                }
                route.get("/ptah/api/crud/{screen}/schema", listing::schema);
                route.get("/ptah/api/crud/{screen}/preferences", listing::preferences);
                route.put("/ptah/api/crud/{screen}/preferences", listing::update_preferences);
                route.post("/ptah/api/crud/{screen}/saved-filters", listing::save_filter);
                route.delete("/ptah/api/crud/{screen}/saved-filters", listing::forget_filter);
                route.get("/ptah/api/crud/{screen}/columns", listing::columns);
                route.post("/ptah/api/crud/{screen}/columns/reset", listing::reset_columns);
                route.post("/ptah/api/crud/{screen}/bulk", listing::bulk);
                route.post("/ptah/api/crud/{screen}/compare", listing::compare);
                route.get("/ptah/api/crud/{screen}/charts", listing::charts);
                route.post("/ptah/api/crud/{screen}/export", export::start);
                route.get("/ptah/api/crud/{screen}/lookup/{field}", listing::lookup);
                route.post("/ptah/api/crud/{screen}/lookup/{field}", listing::lookup);
                route.get("/ptah/api/crud/{screen}/filters/meta", listing::filters_meta);
                route.get("/ptah/api/crud/{screen}/filters/url", listing::filters_url);
                route.post("/ptah/api/crud/{screen}/filters/by-cell", listing::filters_by_cell);
                route.put("/ptah/api/crud/{screen}/filters/labels", listing::filters_labels);
                // O que o servidor faz quando um campo muda (formula colsOnChange, cascata).
                route.post("/ptah/api/crud/{screen}/form/change", form::change);
                route.get("/ptah/api/crud/{screen}/form/triggers", form::form_triggers);
                // F4-A: o rascunho do formulario, kanban/calendario, importacao, contagens de anexos.
                route.post("/ptah/api/crud/{screen}/form/draft", draft::draft);
                route.get("/ptah/api/crud/{screen}/kanban", boards::kanban);
                route.get("/ptah/api/crud/{screen}/calendar", boards::calendar);
                route.get("/ptah/api/crud/{screen}/attachments/counts", attachments::counts);
                route.get("/ptah/api/crud/{screen}/import", import::info);
                route.post("/ptah/api/crud/{screen}/import", import::upload).middleware(LimitUploads::megabytes(64));
                route.post("/ptah/api/crud/{screen}/import/preview", import::preview);
                route.post("/ptah/api/crud/{screen}/import/run", import::run);
                route.delete("/ptah/api/crud/{screen}/import/{token}", import::discard);
                // F4-B: o editor visual da config (a engrenagem), so para quem configura.
                route.get("/ptah/api/crud/{screen}/config/can", config_editor::can);
                route.get("/ptah/api/crud/{screen}/config", config_editor::show);
                route.put("/ptah/api/crud/{screen}/config", config_editor::update);
                route.post("/ptah/api/crud/{screen}/config/preview", config_editor::preview);
                route.post("/ptah/api/crud/{screen}/config/audience-count", config_editor::audience_count);
                route.post("/ptah/api/crud/{screen}/config/actions/{action}", config_editor::action);
                route.get("/ptah/api/crud/{screen}/create", form::blank);
                route.get("/ptah/api/crud/{screen}", listing::index);
                route.post("/ptah/api/crud/{screen}", form::store);
                route.get("/ptah/api/crud/{screen}/{id}", form::show);
                route.put("/ptah/api/crud/{screen}/{id}", form::update);
                // POST tambem: um corpo multipart (upload) so chega por POST.
                route.post("/ptah/api/crud/{screen}/{id}", form::update);
                route.delete("/ptah/api/crud/{screen}/{id}", form::destroy);
                route.post("/ptah/api/crud/{screen}/{id}/duplicate", form::duplicate);
                route.post("/ptah/api/crud/{screen}/{id}/restore", form::restore);
                // F4-A: mover um card, as telas de detalhe, o historico e os anexos de um registro.
                route.post("/ptah/api/crud/{screen}/{id}/move", boards::move_card);
                route.get("/ptah/api/crud/{screen}/{id}/details", details::details);
                route.get("/ptah/api/crud/{screen}/{id}/history", history::history);
                route.get("/ptah/api/crud/{screen}/{id}/attachments", attachments::index);
                // Ate 10 arquivos de PTAH_ATTACHMENTS_MAX_KB cada (o padrao do servidor e 16 MB por envio).
                route.post("/ptah/api/crud/{screen}/{id}/attachments", attachments::upload).middleware(LimitUploads::megabytes(attachment_upload_mb));
                route.get("/ptah/api/crud/{screen}/{id}/attachments/{attachment}/download", attachments::download);
                route.delete("/ptah/api/crud/{screen}/{id}/attachments/{attachment}", attachments::destroy);
            });
        });
    }
}
