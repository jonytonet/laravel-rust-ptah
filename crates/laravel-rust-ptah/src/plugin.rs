//! Plugins: telas, tipos de campo, ouvintes de registros e o resto do que um app registra, vindos de
//! outro crate. O mesmo contrato do laravel-go-ptah (`ptah.Plugin`).
//!
//! ```ignore
//! PtahServiceProvider::new().plugin(ptah_br::Br::new())
//! ```
//!
//! - Dois plugins que registram o mesmo nome param o app ao iniciar, com o nome dos dois. O que o
//!   proprio app registra com esse nome substitui o do plugin.
//! - Um tipo de campo (`colsTipo: "br.cep"`) vira `text` + mascara + validacao quando a config e lida:
//!   a listagem, os filtros, a exportacao e o navegador continuam vendo um texto. Sem o plugin, o
//!   campo aparece somente leitura.
//! - Um ouvinte de registros roda DENTRO da transacao da gravacao: o que ele grava entra junto com o
//!   registro, e o erro dele desfaz os dois. Sem ouvinte, nada muda e nenhuma consulta e feita a mais.
//!
//! O contrato e experimental: uma versao menor pode muda-lo.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use laravel::container::Registrar;
use laravel::db;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::config::{Col, HIDDEN, ScreenConfig, scalar_text};
use crate::impersonation::Impersonator;
use crate::screens::Screen;
use crate::{AiTool, BulkActionHandler, PtahServiceProvider, SearchDropdownSource, SettingDef, Widget};

pub type PluginFuture<'a, T = ()> = Pin<Box<dyn Future<Output = laravel::Result<T>> + Send + 'a>>;

/// Um plugin do ptah.
pub trait Plugin: Send + Sync + 'static {
    /// Unico entre os plugins do app, como `"br"`: letras minusculas, digitos, `-` e `_`.
    fn name(&self) -> &str;
    /// Roda quando o app inicia.
    fn register(&self, registry: &mut PluginRegistry<'_>);
}

/// Uma gravacao de um registro.
#[derive(Debug, Clone)]
pub struct RecordEvent {
    /// `created`, `updated`, `deleted`, `restored` ou `force_deleted`. Uma exclusao numa tabela sem
    /// lixeira e `deleted`.
    pub name: &'static str,
    pub screen: String,
    pub table: String,
    pub id: String,
    /// A linha antes (None num registro novo) e depois (None no que saiu), sem as colunas escondidas.
    pub before: Option<Map<String, Value>>,
    pub after: Option<Map<String, Value>>,
    /// Os campos que mudaram: `[antes, depois]`.
    pub changes: Map<String, Value>,
    pub user: Option<i64>,
    /// A empresa ativa.
    pub company: Option<i64>,
    /// Quem esta por tras da conta, ou None.
    pub impersonator: Option<Impersonator>,
}

/// Recebe as gravacoes do ptah: formulario, edicao na linha, kanban, acoes em massa, importacao e as
/// ferramentas do assistente. Roda na transacao da gravacao; trabalho demorado vai para a fila.
pub trait RecordListener: Send + Sync + 'static {
    fn written<'a>(&'a self, event: &'a RecordEvent) -> PluginFuture<'a>;
}

/// Os valores que um tipo acha para outros campos, como a rua de um CEP. `colsFill` diz qual campo
/// recebe cada um: `{"street": "address"}` ou o texto `street=address; city=city`. Um erro vai ao log
/// e a pessoa digita.
pub trait FieldFill: Send + Sync + 'static {
    fn fill<'a>(&'a self, text: &'a str) -> PluginFuture<'a, HashMap<String, String>>;
}

type Text = Arc<dyn Fn(&str) -> String + Send + Sync>;
type Check = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Um `colsTipo` de plugin: um texto com mascara, validacao e, quando ele preenche outros campos, uma
/// funcao.
#[derive(Clone, Default)]
pub struct FieldType {
    mask: Option<(Vec<String>, String)>,
    placeholder: String,
    store: Option<Text>,
    format: Option<Text>,
    valid: Option<Check>,
    fill: Option<Arc<dyn FieldFill>>,
}

impl FieldType {
    pub fn new() -> Self {
        Self::default()
    }

    /// A mascara de digitacao, e o que vai ao banco (`digits`, `alnum_upper`...), como em `mask`.
    #[must_use]
    pub fn mask(mut self, patterns: &[&str], store: &str) -> Self {
        self.mask = Some((patterns.iter().map(|p| (*p).to_owned()).collect(), store.to_owned()));
        self
    }

    /// Para um campo sem placeholder na config.
    #[must_use]
    pub fn placeholder(mut self, text: &str) -> Self {
        text.clone_into(&mut self.placeholder);
        self
    }

    /// Muda o texto que vai ao banco, depois da mascara.
    #[must_use]
    pub fn store(mut self, store: impl Fn(&str) -> String + Send + Sync + 'static) -> Self {
        self.store = Some(Arc::new(store));
        self
    }

    /// Como a listagem mostra o valor gravado, no lugar da mascara.
    #[must_use]
    pub fn format(mut self, format: impl Fn(&str) -> String + Send + Sync + 'static) -> Self {
        self.format = Some(Arc::new(format));
        self
    }

    /// Por que o texto nao vale, ou None. `:label` vira o rotulo do campo.
    #[must_use]
    pub fn valid(mut self, valid: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Self {
        self.valid = Some(Arc::new(valid));
        self
    }

    #[must_use]
    pub fn fill(mut self, fill: impl FieldFill) -> Self {
        self.fill = Some(Arc::new(fill));
        self
    }
}

/// Um plugin e o que ele registrou, por tipo de coisa.
#[derive(Debug, Clone, Default)]
pub(crate) struct Installed {
    pub name: String,
    pub items: Vec<(&'static str, Vec<String>)>,
}

#[derive(Default)]
struct Registered {
    installed: Vec<Installed>,
    types: HashMap<String, FieldType>,
    listeners: Vec<(String, Arc<dyn RecordListener>)>,
}

static REGISTERED: OnceLock<Registered> = OnceLock::new();

/// Onde um plugin registra.
pub struct PluginRegistry<'a> {
    app: &'a mut Registrar,
    provider: PtahServiceProvider,
    out: Registered,
    /// `tipo nome` -> o plugin que registrou.
    owners: HashMap<String, String>,
    error: Option<String>,
}

impl PluginRegistry<'_> {
    /// As migracoes, tarefas, comandos, rotas e agendamentos do framework.
    pub fn app(&mut self) -> &mut Registrar {
        self.app
    }

    /// O idioma dos textos: `pt_BR` ou `en`.
    pub fn locale(&self) -> String {
        if self.app.config().section::<crate::PtahConfig>().locale.to_ascii_lowercase().starts_with("en") { "en".into() } else { "pt_BR".into() }
    }

    fn plugin(&self) -> String {
        self.out.installed.last().map(|i| i.name.clone()).unwrap_or_default()
    }

    fn note(&mut self, kind: &'static str, name: &str) {
        let Some(last) = self.out.installed.last_mut() else { return };
        match last.items.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, names)) => names.push(name.to_owned()),
            None => last.items.push((kind, vec![name.to_owned()])),
        }
    }

    /// O plugin pode registrar o nome: nao quando o app ja o fez, e e um erro quando outro plugin fez.
    fn claim(&mut self, kind: &'static str, name: &str, taken: bool) -> bool {
        let key = format!("{kind} {name}");
        let plugin = self.plugin();
        if let Some(owner) = self.owners.get(&key) {
            self.error.get_or_insert_with(|| format!("ptah: the plugins \"{owner}\" and \"{plugin}\" both register the {kind} \"{name}\""));
            return false;
        }
        if taken {
            return false;
        }
        self.owners.insert(key, plugin);
        self.note(kind, name);
        true
    }

    fn change(&mut self, change: impl FnOnce(PtahServiceProvider) -> PtahServiceProvider) {
        self.provider = change(std::mem::take(&mut self.provider));
    }

    pub fn screen(&mut self, screen: Screen) {
        let taken = self.provider.screens.iter().any(|s| s.key == screen.key);
        if self.claim("screen", &screen.key.clone(), taken) {
            self.change(|p| p.add(screen));
        }
    }

    /// Como `PtahServiceProvider::mask`.
    pub fn mask(&mut self, name: &str, patterns: &[&str], store: &str) {
        let name = name.trim().to_ascii_lowercase();
        let taken = self.provider.masks.custom.iter().any(|(n, _)| *n == name);
        if self.claim("mask", &name, taken) {
            self.change(|p| p.mask(&name, patterns, store));
        }
    }

    /// Como `PtahServiceProvider::cell_method`.
    pub fn cell_method<F>(&mut self, name: &str, method: F)
    where
        F: Fn(&[Value], &Map<String, Value>) -> String + Send + Sync + 'static,
    {
        let key = crate::cell_method::normalize(name);
        let taken = self.provider.cell_methods.iter().any(|(n, _)| *n == key);
        if self.claim("cell method", &key, taken) {
            self.change(|p| p.cell_method(name, method));
        }
    }

    /// Como `PtahServiceProvider::action_visibility`.
    pub fn action_visibility<F>(&mut self, name: &str, function: F)
    where
        F: Fn(&Map<String, Value>) -> bool + Send + Sync + 'static,
    {
        let key = crate::action_visibility::normalize(name);
        let taken = self.provider.action_visibility.iter().any(|(n, _)| *n == key);
        if self.claim("action visibility", &key, taken) {
            self.change(|p| p.action_visibility(name, function));
        }
    }

    pub fn lookup_source(&mut self, name: &str, source: impl SearchDropdownSource) {
        let taken = self.provider.lookups.iter().any(|(n, _)| n == name);
        if self.claim("lookup source", name, taken) {
            self.change(|p| p.lookup_source(name, source));
        }
    }

    pub fn bulk_handler(&mut self, name: &str, handler: impl BulkActionHandler) {
        let taken = self.provider.bulk.iter().any(|(n, _)| n == name);
        if self.claim("bulk handler", name, taken) {
            self.change(|p| p.bulk_handler(name, handler));
        }
    }

    pub fn setting(&mut self, key: &str, def: SettingDef) {
        let taken = self.provider.settings.iter().any(|(k, _)| k == key);
        if self.claim("setting", key, taken) {
            self.change(|p| p.setting(key, def));
        }
    }

    pub fn ai_tool(&mut self, tool: impl AiTool) {
        let name = tool.name();
        let taken = self.provider.ai_tools.iter().any(|t| t.name() == name);
        if self.claim("AI tool", &name, taken) {
            self.change(|p| p.ai_tool(tool));
        }
    }

    /// Um widget do dashboard.
    pub fn widget(&mut self, widget: Widget) {
        let label = widget.clone().into_value().get("label").map(scalar_text).unwrap_or_default();
        self.note("widget", &label);
        self.change(|p| p.widget(widget));
    }

    /// Um tipo para o `colsTipo`: o nome do plugin, um ponto e o nome, como `br.cep`.
    pub fn field_type(&mut self, name: &str, kind: FieldType) {
        let plugin = self.plugin();
        if !name.starts_with(&format!("{plugin}.")) || !is_kind(name) {
            self.error.get_or_insert_with(|| format!("ptah: the field type \"{name}\" of the plugin \"{plugin}\" must be {plugin}.something, in lower case"));
            return;
        }
        if self.claim("field type", name, false) {
            if let Some((patterns, store)) = &kind.mask {
                let patterns: Vec<&str> = patterns.iter().map(String::as_str).collect();
                self.mask(name, &patterns, store);
            }
            self.out.types.insert(name.to_owned(), kind);
        }
    }

    /// Ouve cada registro que o ptah grava, em qualquer tela.
    pub fn on_record(&mut self, listener: impl RecordListener) {
        self.note("listener", "record");
        let plugin = self.plugin();
        self.out.listeners.push((plugin, Arc::new(listener)));
    }
}

fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase()) && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Um `colsTipo` de plugin, instalado ou nao.
pub(crate) fn is_kind(kind: &str) -> bool {
    kind.split_once('.').is_some_and(|(plugin, name)| is_name(plugin) && is_name(name))
}

/// Registra os plugins sobre o que o app declarou. Um nome repetido e um erro que para o app.
pub(crate) fn install(provider: PtahServiceProvider, plugins: &[Arc<dyn Plugin>], app: &mut Registrar) -> PtahServiceProvider {
    match collect(provider, plugins, app) {
        Ok((provider, out)) => {
            let _ = REGISTERED.set(out);
            provider
        }
        Err(message) => panic!("{message}"),
    }
}

fn collect(provider: PtahServiceProvider, plugins: &[Arc<dyn Plugin>], app: &mut Registrar) -> Result<(PtahServiceProvider, Registered), String> {
    let mut registry = PluginRegistry { app, provider, out: Registered::default(), owners: HashMap::new(), error: None };
    for plugin in plugins {
        let name = plugin.name().to_owned();
        if !is_name(&name) {
            return Err(format!("ptah: the plugin name \"{name}\" must have only lower case letters, digits, - and _"));
        }
        if registry.out.installed.iter().any(|i| i.name == name) {
            return Err(format!("ptah: the plugin \"{name}\" is registered twice"));
        }
        registry.out.installed.push(Installed { name, items: Vec::new() });
        plugin.register(&mut registry);
        if let Some(error) = registry.error.take() {
            return Err(error);
        }
    }
    Ok((registry.provider, registry.out))
}

pub(crate) fn installed() -> &'static [Installed] {
    REGISTERED.get().map_or(&[], |r| &r.installed)
}

// ── Tipos de campo ──────────────────────────────────────────────────────────

const PLUGIN_TYPE: &str = "colsPluginType";

pub(crate) fn has_type(name: &str) -> bool {
    REGISTERED.get().is_some_and(|r| r.types.contains_key(name))
}

pub(crate) fn has_fill(name: &str) -> bool {
    REGISTERED.get().and_then(|r| r.types.get(name)).is_some_and(|t| t.fill.is_some())
}

/// Os nomes dos tipos, em ordem.
pub(crate) fn type_names() -> Vec<String> {
    let mut names: Vec<String> = REGISTERED.get().map(|r| r.types.keys().cloned().collect()).unwrap_or_default();
    names.sort();
    names
}

/// Os tipos dos plugins, numa config recem-lida, viram os tipos que o ptah conhece.
pub(crate) fn read_types(screen: &str, stored: &mut Value) {
    let empty = HashMap::new();
    read_types_with(REGISTERED.get().map_or(&empty, |r| &r.types), screen, stored);
}

fn read_types_with(types: &HashMap<String, FieldType>, screen: &str, stored: &mut Value) {
    let blank = |raw: &Map<String, Value>, key: &str| crate::crud_store::php_empty(raw.get(key));
    for raw in stored.get_mut("cols").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
        raw.remove(PLUGIN_TYPE);
        let Some(kind) = raw.get("colsTipo").and_then(Value::as_str).filter(|k| is_kind(k)).map(str::to_owned) else { continue };
        raw.insert("colsTipo".into(), json!("text"));
        let Some(found) = types.get(&kind) else {
            // Sem o plugin nada diz o que vale: mostra, e nao grava.
            raw.insert("colsReadonly".into(), json!(true));
            tracing::warn!(screen, field = %raw.get("colsNomeFisico").map(scalar_text).unwrap_or_default(), kind, "ptah: a field has a type of a plugin that is not installed, and is read-only");
            continue;
        };
        if found.mask.is_some() && blank(raw, "colsMask") {
            raw.insert("colsMask".into(), json!(kind));
        }
        if !found.placeholder.is_empty() && blank(raw, "colsPlaceholder") {
            raw.insert("colsPlaceholder".into(), json!(found.placeholder));
        }
        raw.insert(PLUGIN_TYPE.into(), json!(kind));
    }
}

fn type_of(c: &Col) -> Option<&'static FieldType> {
    REGISTERED.get()?.types.get(c.raw.get(PLUGIN_TYPE)?.as_str()?)
}

/// Um valor gravado como a listagem o mostra. O que nao vale para o tipo aparece como esta: a mascara
/// daria a um CPF antigo a cara de um CNPJ.
pub(crate) fn shown(c: &Col, text: String) -> String {
    match type_of(c) {
        Some(kind) if !text.is_empty() && kind.valid.as_ref().is_none_or(|valid| valid(&text).is_none()) => match &kind.format {
            Some(format) => format(&text),
            None => crate::mask::format(&c.text("colsMask"), &text),
        },
        _ => text,
    }
}

/// O texto que vai ao banco, quando o tipo o muda.
pub(crate) fn stored(c: &Col, text: &str) -> Option<String> {
    let store = type_of(c)?.store.as_ref()?;
    Some(match crate::mask::get(&c.text("colsMask")) {
        Some(mask) => store(&crate::mask::store(&mask, text)),
        None => store(text),
    })
}

/// Por que o texto nao vale para o tipo, ou None.
pub(crate) fn problem(c: &Col, text: &str) -> Option<String> {
    type_of(c)?.valid.as_ref()?(text).map(|message| message.replace(":label", &c.label))
}

/// `colsFill`: qual campo recebe cada valor.
pub(crate) fn fill_targets(raw: Option<&Value>) -> Vec<(String, String)> {
    let pairs: Vec<(String, String)> = match raw {
        Some(Value::String(text)) => text.split(';').filter_map(|p| p.split_once('=')).map(|(n, f)| (n.trim().to_owned(), f.trim().to_owned())).collect(),
        Some(Value::Object(map)) => map.iter().map(|(n, f)| (n.clone(), scalar_text(f).trim().to_owned())).collect(),
        _ => Vec::new(),
    };
    pairs.into_iter().filter(|(name, field)| !name.is_empty() && !field.is_empty()).collect()
}

/// O campo preenche outros: o servidor precisa saber quando ele muda.
pub(crate) fn fills(c: &Col) -> bool {
    type_of(c).is_some_and(|t| t.fill.is_some()) && !fill_targets(c.raw.get("colsFill")).is_empty()
}

/// Quanto o formulario espera pelos valores.
const FILL_TIME: Duration = Duration::from_secs(3);

/// Poe no formulario os valores que o tipo achou. Escreve em campo vazio e no que ele mesmo tinha
/// escrito; nunca no que a pessoa digitou.
pub(crate) async fn fill(cfg: &ScreenConfig, screen: &str, request: &Request, field: &str, id: &str, data: &mut Map<String, Value>) {
    let Some(c) = cfg.find(field).filter(|c| fills(c)) else { return };
    let text = data.get(field).map(scalar_text).unwrap_or_default().trim().to_owned();
    let Some(kind) = type_of(c) else { return };
    let Some(finder) = kind.fill.as_ref().filter(|_| !text.is_empty() && problem(c, &text).is_none()) else { return };
    let found = match tokio::time::timeout(FILL_TIME, finder.fill(&text)).await {
        Ok(Ok(found)) => found,
        Ok(Err(error)) => {
            tracing::warn!(screen, field, %error, "ptah: a field type found no values");
            return;
        }
        Err(_) => {
            tracing::warn!(screen, field, "ptah: a field type took too long");
            return;
        }
    };
    // O que foi preenchido fica no servidor: o navegador so manda os valores do formulario.
    let user = crate::permission::service::user_of(request).await.ok().flatten().map(|u| u.to_string()).unwrap_or_default();
    let key = format!("ptah:fill:{}", crate::draft::md5_hex(&[user.as_str(), screen, id, field].join("|")));
    let last: HashMap<String, String> = laravel::cache::get(&key).await.unwrap_or_else(|error| {
        tracing::warn!(%error, "ptah: the cache did not answer");
        None
    }).unwrap_or_default();
    let filled = apply(cfg, field, &fill_targets(c.raw.get("colsFill")), &found, &last, data);
    if !filled.is_empty() && let Err(error) = laravel::cache::put(&key, &filled, 12.hours()).await {
        tracing::warn!(%error, "ptah: the cache did not answer");
    }
}

fn apply(cfg: &ScreenConfig, field: &str, targets: &[(String, String)], found: &HashMap<String, String>, last: &HashMap<String, String>, data: &mut Map<String, Value>) -> HashMap<String, String> {
    let mut filled = HashMap::new();
    for (name, target) in targets {
        let (Some(to), Some(value)) = (cfg.find(target).filter(|c| c.saved() && c.field != field), found.get(name)) else { continue };
        let now = data.get(&to.field).map(scalar_text).unwrap_or_default().trim().to_owned();
        if !now.is_empty() && last.get(&to.field) != Some(&now) {
            continue;
        }
        let value = value.trim().to_owned();
        if now != value {
            data.insert(to.field.clone(), json!(value));
        }
        filled.insert(to.field.clone(), value);
    }
    filled
}

// ── Eventos ─────────────────────────────────────────────────────────────────

pub(crate) fn listening() -> bool {
    REGISTERED.get().is_some_and(|r| !r.listeners.is_empty())
}

/// Roda a gravacao numa transacao quando alguem ouve os registros.
pub(crate) async fn together<T>(write: impl AsyncFnOnce() -> laravel::Result<T>) -> laravel::Result<T> {
    if listening() { db::transaction(async |_| write().await).await } else { write().await }
}

type Row = Map<String, Value>;

/// Os campos que mudaram, com os valores inteiros (o historico corta os longos).
pub(crate) fn changes(before: Option<&Row>, after: &Row) -> Row {
    let mut out = Map::new();
    for (field, new) in after {
        let old = before.and_then(|b| b.get(field)).cloned().unwrap_or(Value::Null);
        if !crate::history::excluded(field) && old != *new {
            out.insert(field.clone(), json!([old, new]));
        }
    }
    out
}

/// Conta aos ouvintes. Chamar dentro da transacao da gravacao.
pub(crate) async fn announce(screen: &str, table: &str, request: &Request, name: &'static str, id: &Value, before: Option<&Row>, after: Option<&Row>, changes: Row) -> laravel::Result<()> {
    if !listening() {
        return Ok(());
    }
    let hidden = crate::screens::hidden_columns(table);
    let seen = |row: &Row| -> Row {
        row.iter().filter(|(field, _)| !HIDDEN.contains(&field.as_str()) && !hidden.contains(field)).map(|(k, v)| (k.clone(), v.clone())).collect()
    };
    let user = crate::permission::service::user_of(request).await?;
    let event = RecordEvent {
        name,
        screen: screen.to_owned(),
        table: table.to_owned(),
        id: scalar_text(id),
        before: before.map(seen),
        after: after.map(seen),
        changes: seen(&changes),
        user,
        company: crate::company::current(request).await?.filter(|c| *c > 0),
        impersonator: crate::impersonation::inside(request, user),
    };
    for (plugin, listener) in REGISTERED.get().into_iter().flat_map(|r| &r.listeners) {
        if let Err(error) = listener.written(&event).await {
            tracing::error!(plugin, screen, event = name, id = %event.id, %error, "ptah: a plugin refused a write");
            // Um erro do banco segue como erro do banco: fora do debug a pessoa ve a frase generica.
            return Err(if crate::write::is_db_error(&error) { error } else { laravel::Error::msg(format!("ptah: the plugin {plugin}: {error}")) });
        }
    }
    Ok(())
}

/// Conta aos plugins uma gravacao que o app fez fora das telas, como `ptah::record_history` faz com o
/// historico. Chamar na transacao da gravacao. `name`: um dos nomes de [`RecordEvent`]; `before` e
/// `after`: a linha em volta da mudanca.
pub async fn record_changed(request: &Request, screen: &str, id: impl Into<Value>, name: &'static str, before: Option<&Row>, after: Option<&Row>) -> laravel::Result<()> {
    let Some(found) = crate::screens::find(screen).filter(|_| listening()) else { return Ok(()) };
    let changed = after.map(|after| changes(before, after)).unwrap_or_default();
    if name == "updated" && changed.is_empty() {
        return Ok(());
    }
    announce(screen, &found.table, request, name, &id.into(), before, after, changed).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn types() -> HashMap<String, FieldType> {
        HashMap::from([("br.cep".to_owned(), FieldType::new().mask(&["00000-000"], "digits").placeholder("00000-000"))])
    }

    #[test]
    fn o_tipo_vira_texto_com_mascara() {
        let mut stored = json!({"cols": [
            {"colsNomeFisico": "zip", "colsTipo": "br.cep", "colsPluginType": "x"},
            {"colsNomeFisico": "own", "colsTipo": "br.cep", "colsMask": "cep", "colsPlaceholder": "CEP"},
            {"colsNomeFisico": "gone", "colsTipo": "geo.map"},
            {"colsNomeFisico": "name", "colsTipo": "text", "colsPluginType": "br.cep"},
        ]});
        read_types_with(&types(), "t", &mut stored);
        assert_eq!(stored, json!({"cols": [
            {"colsNomeFisico": "zip", "colsTipo": "text", "colsMask": "br.cep", "colsPlaceholder": "00000-000", "colsPluginType": "br.cep"},
            {"colsNomeFisico": "own", "colsTipo": "text", "colsMask": "cep", "colsPlaceholder": "CEP", "colsPluginType": "br.cep"},
            {"colsNomeFisico": "gone", "colsTipo": "text", "colsReadonly": true},
            {"colsNomeFisico": "name", "colsTipo": "text"},
        ]}));
    }

    #[test]
    fn nomes() {
        assert!(is_kind("br.cep") && is_kind("my-app.a_1"));
        assert!(!is_kind("text") && !is_kind("br.") && !is_kind("Br.cep") && !is_kind("a.b.c") && !is_kind("datetime-local"));
    }

    #[test]
    fn preenche_o_vazio_e_o_que_ele_mesmo_escreveu() {
        let columns: Vec<(String, String, String)> = ["zip", "street", "city", "note"].iter().map(|c| ((*c).to_owned(), "text".to_owned(), "YES".to_owned())).collect();
        let cfg = crate::config::build(&Screen::new("t", "t"), &columns, json!({"cols": [
            {"colsNomeFisico": "zip"}, {"colsNomeFisico": "street"}, {"colsNomeFisico": "city"}, {"colsNomeFisico": "note", "colsReadonly": true},
        ]}));
        let targets = fill_targets(Some(&json!("street = street; city=city;district=note;x=nope;=a;b=")));
        assert_eq!(targets.len(), 4);
        assert_eq!(fill_targets(Some(&json!({"street": "street"}))), [("street".to_owned(), "street".to_owned())]);
        let found = |street: &str, city: &str| HashMap::from([("street".to_owned(), street.to_owned()), ("city".to_owned(), city.to_owned()), ("district".to_owned(), "d".to_owned())]);
        let mut data = json!({"street": "", "city": "Typed", "note": ""}).as_object().cloned().unwrap();
        let last = apply(&cfg, "zip", &targets, &found("One", "A"), &HashMap::new(), &mut data);
        assert_eq!(Value::Object(data.clone()), json!({"street": "One", "city": "Typed", "note": ""}));
        let last = apply(&cfg, "zip", &targets, &found("Two", "B"), &last, &mut data);
        assert_eq!(data["street"], "Two");
        data.insert("street".into(), json!("Typed too"));
        apply(&cfg, "zip", &targets, &found("Three", "C"), &last, &mut data);
        assert_eq!(data["street"], "Typed too");
    }

    #[test]
    fn so_o_que_mudou() {
        let row = |v: Value| v.as_object().cloned().unwrap();
        let before = row(json!({"id": 1, "a": 1, "b": "x", "updated_at": "1"}));
        let after = row(json!({"id": 1, "a": 2, "b": "x", "updated_at": "2"}));
        assert_eq!(Value::Object(changes(Some(&before), &after)), json!({"a": [1, 2]}));
        assert_eq!(Value::Object(changes(None, &after)), json!({"a": [null, 2], "b": [null, "x"]}));
    }
}
