//! As telas que o app registrou. So elas existem para a API.
//!
//! ```ignore
//! Screen::new("products", "products").page("/products")
//! Screen::new("relatorio", "orders").gate(SoLeitura)
//! ```

use std::sync::{Arc, OnceLock};

use serde_json::Value;

use crate::gate::Gate;
use crate::hooks::CrudHooks;

#[derive(Clone)]
pub struct Screen {
    /// A chave que a URL da API usa. O cliente nunca nomeia a tabela.
    pub key: String,
    pub table: String,
    /// O caminho da pagina da tela (Inertia `Ptah/Crud`); None: so a API.
    pub page: Option<String>,
    pub gate: Option<Arc<dyn Gate>>,
    /// O texto no menu; sem ele, o titulo da config salva (`displayName`), senao a chave.
    pub label: Option<String>,
    /// O icone no menu (`bx bx-cube`).
    pub icon: Option<String>,
    /// Aparece no menu (driver `config`) quando tem pagina. Padrao: sim.
    pub in_menu: bool,
    /// Os registros entram na busca da barra do topo (Ctrl+K): `.global_search()`.
    pub(crate) global_search: bool,
    /// Os hooks do ciclo de vida (`ptah::CrudHooks`): antes/depois de criar, editar, excluir.
    pub hooks: Option<Arc<dyn CrudHooks>>,
    /// Grava o historico de alteracoes da tabela (o `use RecordsHistory` do model no PHP):
    /// `.history()`. Vale para toda tela da mesma tabela.
    pub history: bool,
    /// Aceita anexos por registro (o `use HasAttachments` do model no PHP): `.attachments()`.
    pub attachments: bool,
    /// Os filtros travados (`lockedFilters` do PHP): coluna = valor em toda consulta e em toda
    /// gravacao. So o motor os poe (a tela de detalhe do master/detail); o cliente nunca.
    pub(crate) locked: Vec<(String, String)>,
    /// Qual config da tela ler (`crud_configs.route`): o `->configRoute()` do `CrudScreen` do PHP.
    /// Sem ela, a chave da tela; a config da rota cai na global (`route = ''`) quando nao existe.
    pub(crate) config_route: Option<String>,
    /// Colunas que nunca saem do servidor (o `$hidden` do model no PHP): `.hidden(&["secret"])`.
    pub(crate) hidden: Vec<String>,
    /// Campos `colsTipo: password` gravados como vieram, sem hash: `.password_without_hash("secret")`.
    pub(crate) unhashed: Vec<String>,
    /// A pagina Inertia que desenha a tela (padrao `Ptah/Crud`): `.component("Hub/Agents")`.
    pub(crate) component: Option<String>,
    /// What the page shows in place of the listing: `.panel(..)`.
    pub(crate) panel: Option<crate::panel::Panel>,
    /// A config da tela enquanto `crud_configs` nao tem uma: `.default_config(json!({..}))`.
    pub(crate) defaults: Option<Value>,
}

impl Screen {
    pub fn new(key: &str, table: &str) -> Self {
        Self {
            key: key.to_owned(),
            table: table.to_owned(),
            page: None,
            gate: None,
            label: None,
            icon: None,
            in_menu: true,
            global_search: false,
            hooks: None,
            history: false,
            attachments: false,
            locked: Vec::new(),
            config_route: None,
            hidden: Vec::new(),
            unhashed: Vec::new(),
            component: None,
            panel: None,
            defaults: None,
        }
    }

    /// A config da tela enquanto `crud_configs` nao tem uma para ela, com as chaves do editor. E como
    /// um plugin traz uma tela pronta; o que alguem salva no editor toma o lugar dela.
    #[must_use]
    pub fn default_config(mut self, config: Value) -> Self {
        self.defaults = Some(config);
        self
    }

    /// A config gravada ou, sem ela, a padrao.
    pub(crate) fn or_default(&self, stored: Value) -> Value {
        if stored.is_null() { self.defaults.clone().unwrap_or(Value::Null) } else { stored }
    }

    /// Qual config ler (`crud_configs.route`), como o `->configRoute('minhas-vendas')` do PHP: duas
    /// telas da mesma tabela com colunas, filtros e botoes diferentes. Padrao: a chave da tela.
    #[must_use]
    pub fn config_route(mut self, route: &str) -> Self {
        self.config_route = Some(route.trim_matches('/').to_owned());
        self
    }

    /// A rota da config desta tela (`configRoute ?? key` do `CrudScreen::mountArguments`).
    pub fn route(&self) -> String {
        self.config_route.clone().unwrap_or_else(|| self.key.clone())
    }

    /// Grava quem mudou o que e quando (criar, editar, excluir, restaurar) em `ptah_record_history`
    /// — o `use RecordsHistory;` do model no PHP — e mostra o botao Historico no formulario.
    /// Rode `laravel ptah:history:install` e `laravel migrate` antes. Vale para a TABELA: toda
    /// gravacao do motor nela (de qualquer tela, da importacao, do kanban) entra no historico.
    #[must_use]
    pub fn history(mut self) -> Self {
        self.history = true;
        self
    }

    /// Arquivos anexados aos registros (`ptah_attachments`, disco privado `PTAH_ATTACHMENTS_DISK`)
    /// — o `use HasAttachments;` do model no PHP. Rode `laravel ptah:attachments:install` antes.
    #[must_use]
    pub fn attachments(mut self) -> Self {
        self.attachments = true;
        self
    }

    #[must_use]
    pub fn page(mut self, path: &str) -> Self {
        self.page = Some(path.to_owned());
        self
    }

    /// O texto da tela no menu.
    #[must_use]
    pub fn label(mut self, label: &str) -> Self {
        self.label = Some(label.to_owned());
        self
    }

    /// O icone da tela no menu (`bx bx-cube`).
    #[must_use]
    pub fn icon(mut self, icon: &str) -> Self {
        self.icon = Some(icon.to_owned());
        self
    }

    /// Tira a tela do menu automatico (a pagina continua existindo).
    #[must_use]
    pub fn hide_from_menu(mut self) -> Self {
        self.in_menu = false;
        self
    }

    /// Poe os registros da tela na busca da barra do topo (Ctrl+K), com `PTAH_GLOBAL_SEARCH=true`:
    /// o `->globalSearch()` do PHP. A tela precisa de uma pagina (`.page()`).
    #[must_use]
    pub fn global_search(mut self) -> Self {
        self.global_search = true;
        self
    }

    /// Os hooks da tela: `.hooks(ProdutoHooks)` (veja `ptah::CrudHooks`).
    #[must_use]
    pub fn hooks(mut self, hooks: impl CrudHooks) -> Self {
        self.hooks = Some(Arc::new(hooks));
        self
    }

    #[must_use]
    pub fn gate(mut self, gate: impl Gate) -> Self {
        self.gate = Some(Arc::new(gate));
        self
    }

    /// Colunas que nunca saem do servidor, como o `$hidden` do model no PHP: fora da listagem, dos
    /// filtros, da busca, da ordenacao, da exportacao, das preferencias, dos placeholders e do
    /// historico. No formulario o campo abre vazio, e vazio ao gravar mantem o valor atual (um
    /// segredo que se troca, nunca se le). Vale para a TABELA: toda tela dela esconde a coluna.
    /// `password`, `remember_token` e `two_factor_*` ja sao escondidas sempre.
    #[must_use]
    pub fn hidden(mut self, columns: &[&str]) -> Self {
        self.hidden.extend(columns.iter().map(|c| (*c).to_owned()));
        self
    }

    /// Um campo `colsTipo: password` desta tela vai aos hooks como foi digitado, sem o hash
    /// (bcrypt) que o motor aplica antes de gravar, como no PHP. Para um segredo que o app precisa
    /// ler de volta (uma chave de API): o hook `before_create`/`before_update` cifra o valor. Sem
    /// um hook que cifre, o valor e gravado como veio.
    #[must_use]
    pub fn password_without_hash(mut self, field: &str) -> Self {
        self.unhashed.push(field.to_owned());
        self
    }

    /// A pagina Inertia que desenha esta tela, no lugar de `Ptah/Crud` (o mapa `pages` do
    /// `ptah-app` no PHP): `.component("Hub/Agents")`. Recebe as mesmas props (`screen`, ...).
    #[must_use]
    pub fn component(mut self, name: &str) -> Self {
        self.component = Some(name.trim().to_owned()).filter(|n| !n.is_empty());
        self
    }

    /// Makes the screen a panel, drawn by the page `Ptah/Panel` that `ptah:install` writes. The table,
    /// the gate, and the menu of the screen stay as they are.
    #[must_use]
    pub fn panel(mut self, panel: crate::panel::Panel) -> Self {
        self.panel = Some(panel);
        self.component("Ptah/Panel")
    }
}

static SCREENS: OnceLock<Vec<Screen>> = OnceLock::new();

pub(crate) fn set(screens: Vec<Screen>) {
    for screen in &screens {
        if let Some(Err(error)) = screen.defaults.as_ref().map(|config| crate::crud_store::validate_with(config, &screen.table, &|_| true)) {
            panic!("ptah: the default config of the screen \"{}\": {}", screen.key, error.message);
        }
    }
    for screen in screens.iter().filter(|s| s.key.contains("..")) {
        tracing::warn!(key = %screen.key, "ptah: a registered screen cannot have `..` in its key (it is the form of the key of a detail screen) — ignored");
    }
    let _ = SCREENS.set(screens);
}

pub(crate) fn all() -> Vec<Screen> {
    SCREENS.get().cloned().unwrap_or_default()
}

/// As chaves das telas registradas.
pub fn keys() -> Vec<String> {
    SCREENS.get().map(|list| list.iter().map(|s| s.key.clone()).collect()).unwrap_or_default()
}

pub(crate) fn find(key: &str) -> Option<Screen> {
    // Uma chave com `..` so nomeia a tela de detalhe de uma linha: nunca uma registrada (o
    // registro do PHP recusa; aqui ela fica de fora, com um aviso no registro).
    if key.contains("..") {
        return None;
    }
    SCREENS.get()?.iter().find(|screen| screen.key == key).cloned()
}

/// A tabela grava historico: alguma tela registrada dela pediu `.history()`.
pub(crate) fn records_history(table: &str) -> bool {
    SCREENS.get().is_some_and(|list| list.iter().any(|s| s.table == table && s.history))
}

/// As colunas escondidas da tabela (`Screen::hidden`) por qualquer tela registrada dela.
pub(crate) fn hidden_columns(table: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in SCREENS.get().into_iter().flatten().filter(|s| s.table == table) {
        for c in &s.hidden {
            if !out.contains(c) {
                out.push(c.clone());
            }
        }
    }
    out
}

/// A tabela aceita anexos: alguma tela registrada dela pediu `.attachments()`.
pub(crate) fn has_attachments(table: &str) -> bool {
    SCREENS.get().is_some_and(|list| list.iter().any(|s| s.table == table && s.attachments))
}

/// A primeira tela registrada de uma tabela (o gate e os hooks de uma tela de detalhe).
pub(crate) fn by_table(table: &str) -> Option<Screen> {
    SCREENS.get()?.iter().find(|screen| screen.table == table).cloned()
}

/// A tela de um pedido: uma registrada, ou uma tela de detalhe (`{pai}..{id}.{indice}`) montada
/// no servidor a partir da config do pai (veja `details`). None: 404.
pub(crate) async fn resolve(key: &str, request: &laravel::prelude::Request) -> laravel::Result<Option<Screen>> {
    if let Some(screen) = find(key) {
        return Ok(Some(screen));
    }
    Box::pin(crate::details::resolve(key, request)).await
}

pub(crate) fn by_page(path: &str) -> Option<Screen> {
    SCREENS.get()?.iter().find(|screen| screen.page.as_deref() == Some(path)).cloned()
}

#[cfg(test)]
mod tests {
    use super::Screen;

    #[test]
    fn a_rota_da_config_e_a_chave_ou_a_declarada() {
        // `configRoute ?? key` do `CrudScreen::mountArguments` do PHP.
        assert_eq!(Screen::new("sales", "sales").route(), "sales");
        assert_eq!(Screen::new("minhas-vendas", "sales").config_route("/vendas/minhas/").route(), "vendas/minhas");
        assert_eq!(Screen::new("x", "sales").config_route("").route(), "", "a rota vazia e a config global");
    }
}
