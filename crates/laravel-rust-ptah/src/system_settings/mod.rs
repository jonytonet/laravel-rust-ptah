//! As configuracoes do sistema do ptah PHP (`config/ptah-settings.php`, `SettingsService`,
//! `ptah_setting()`, `/ptah-settings`): valores tipados que um administrador muda sem deploy,
//! gravados em `ptah_settings`, por empresa quando `PTAH_SETTINGS_PER_COMPANY` (padrao) — a da
//! empresa, senao a global, senao o padrao declarado.
//!
//! As definicoes sao registradas no provider (no PHP, o arquivo de config): o
//! `ptah:settings:install` escreve `src/ptah_settings.rs` e a migration da tabela no app.
//!
//! ```ignore
//! // src/ptah_settings.rs
//! pub fn settings() -> Vec<(&'static str, ptah::SettingDef)> {
//!     vec![
//!         ("invoice_due_days", ptah::SettingDef::integer("Vencimento (dias)").group("Financeiro").default(30).rules("min:0|max:365")),
//!         ("default_carrier", ptah::SettingDef::select("Transportadora").options(&[("correios", "Correios"), ("jadlog", "Jadlog")]).default("correios")),
//!     ]
//! }
//! // em qualquer handler:
//! let dias = ptah::setting(&request, "invoice_due_days").await?; // json!(30)
//! ```
//!
//! Leituras em cache por empresa (uma consulta por empresa, nao por chave), esquecido a cada
//! gravacao; mudar o global sobe a geracao (alcanca as empresas ja em cache). Uma chave nao
//! declarada le o padrao de quem pede e nao pode ser gravada: as definicoes sao o contrato.

pub(crate) mod page;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use laravel::cache;
use laravel::config::Section;
use laravel::db::{self, Values, col};
use laravel::prelude::*;
use laravel::time::ToSpan;
use serde_json::{Map, Value, json};

use crate::catalog::Catalog;
use crate::row::JsonRow;

pub const TABLE: &str = "ptah_settings";
/// Os tipos (`SettingsService::TYPES`); uma definicao de outro tipo e ignorada.
pub const TYPES: [&str; 9] = ["text", "textarea", "integer", "decimal", "boolean", "email", "url", "date", "select"];
const GENERATION: &str = "ptah.settings.generation";

/// `ptah-settings.per_company` do PHP.
#[derive(Debug, Clone, Section)]
pub struct SettingsConfig {
    /// Os valores por empresa (a empresa ativa); desligado, so os globais.
    #[env("PTAH_SETTINGS_PER_COMPANY", default = true)]
    pub per_company: bool,
}

pub(crate) fn per_company() -> bool {
    if laravel::context::Context::current().is_none() {
        return true;
    }
    laravel::config().section::<SettingsConfig>().per_company
}

// ── As definicoes ───────────────────────────────────────────────────────────

/// Uma configuracao declarada (uma entrada de `definitions`).
#[derive(Debug, Clone, PartialEq)]
pub struct SettingDef {
    pub kind: String,
    pub label: String,
    /// O grupo na tela (vazio: "Geral").
    pub group: String,
    pub default: Value,
    /// Regras extras do validador do Laravel (`min:0|max:365`): required, min, max, between,
    /// in, not_in, regex, email, url, integer, numeric, digits, date.
    pub rules: String,
    /// As opcoes de um `select` (valor, rotulo), na ordem.
    pub options: Vec<(String, String)>,
    pub help: Option<String>,
    /// Mascara o valor na tela; ele nunca vai ao navegador e um envio em branco e "nao mudou"
    /// (continua gravado como veio — credenciais de verdade ficam no `.env`).
    pub secret: bool,
}

impl SettingDef {
    /// Uma definicao de um tipo de `TYPES` (outro tipo e ignorado, como no PHP).
    pub fn new(kind: &str, label: &str) -> Self {
        Self { kind: kind.to_owned(), label: label.to_owned(), group: String::new(), default: Value::Null, rules: String::new(), options: Vec::new(), help: None, secret: false }
    }
    pub fn text(label: &str) -> Self {
        Self::new("text", label)
    }
    pub fn textarea(label: &str) -> Self {
        Self::new("textarea", label)
    }
    pub fn integer(label: &str) -> Self {
        Self::new("integer", label)
    }
    pub fn decimal(label: &str) -> Self {
        Self::new("decimal", label)
    }
    pub fn boolean(label: &str) -> Self {
        Self::new("boolean", label)
    }
    pub fn email(label: &str) -> Self {
        Self::new("email", label)
    }
    pub fn url(label: &str) -> Self {
        Self::new("url", label)
    }
    pub fn date(label: &str) -> Self {
        Self::new("date", label)
    }
    pub fn select(label: &str) -> Self {
        Self::new("select", label)
    }
    #[must_use]
    pub fn group(mut self, group: &str) -> Self {
        self.group = group.to_owned();
        self
    }
    #[must_use]
    pub fn default(mut self, value: impl Into<Value>) -> Self {
        self.default = value.into();
        self
    }
    #[must_use]
    pub fn rules(mut self, rules: &str) -> Self {
        self.rules = rules.to_owned();
        self
    }
    #[must_use]
    pub fn help(mut self, help: &str) -> Self {
        self.help = Some(help.to_owned());
        self
    }
    #[must_use]
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }
    /// `options => [valor => rotulo]`.
    #[must_use]
    pub fn options(mut self, options: &[(&str, &str)]) -> Self {
        self.options = options.iter().map(|(v, l)| ((*v).to_owned(), (*l).to_owned())).collect();
        self
    }
    #[must_use]
    pub fn option(mut self, value: &str, label: &str) -> Self {
        self.options.push((value.to_owned(), label.to_owned()));
        self
    }
}

static DEFINITIONS: OnceLock<Vec<(String, SettingDef)>> = OnceLock::new();

pub(crate) fn register(defs: Vec<(String, SettingDef)>) {
    let _ = DEFINITIONS.set(defs);
}

/// As definicoes validas, na ordem declarada (uma chave repetida: vale a ultima, como num array PHP).
pub fn definitions() -> Vec<(String, SettingDef)> {
    let mut out: Vec<(String, SettingDef)> = Vec::new();
    for (key, def) in DEFINITIONS.get().into_iter().flatten() {
        if key.is_empty() || !TYPES.contains(&def.kind.as_str()) {
            continue;
        }
        match out.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = def.clone(),
            None => out.push((key.clone(), def.clone())),
        }
    }
    out
}

fn definition(key: &str) -> Option<SettingDef> {
    definitions().into_iter().find(|(k, _)| k == key).map(|(_, d)| d)
}

// ── A tabela ────────────────────────────────────────────────────────────────

/// So um SIM fica guardado (`Setting::tableExists`).
static TABLE_SEEN: AtomicBool = AtomicBool::new(false);

/// A tabela foi instalada (`ptah:settings:install` + `migrate`).
pub async fn installed() -> bool {
    if TABLE_SEEN.load(Ordering::Relaxed) {
        return true;
    }
    let found = Catalog::with("", Vec::new()).has_table(TABLE).await.unwrap_or(false);
    if found {
        TABLE_SEEN.store(true, Ordering::Relaxed);
    }
    found
}

// ── O servico (SettingsService) ─────────────────────────────────────────────

/// `cast()`: o valor no tipo (vazio vira null; no booleano, false).
pub fn cast(value: &Value, def: &SettingDef) -> Value {
    let empty = value.is_null() || value.as_str() == Some("");
    if empty {
        return if def.kind == "boolean" { Value::Bool(false) } else { Value::Null };
    }
    match def.kind.as_str() {
        "integer" => json!(crate::php::float_of(value) as i64),
        "decimal" => {
            let text = crate::render::php_string(value).replace(',', ".");
            json!(crate::php::float_of(&Value::String(text)))
        }
        // O `in_array(..., true)` estrito do PHP.
        "boolean" => Value::Bool(matches!(value, Value::Bool(true)) || value.as_i64() == Some(1) || matches!(value.as_str(), Some("1" | "true" | "on" | "yes"))),
        _ => Value::String(crate::render::php_string(value)),
    }
}

/// `companyFor()`: a empresa dos valores — 0 (global) sem `per_company`; a explicita; senao a
/// ativa deste pedido (sem pedido ou sem o modulo de empresas: 0).
pub async fn company_for(explicit: Option<i64>, request: Option<&Request>) -> laravel::Result<i64> {
    if !per_company() {
        return Ok(0);
    }
    if let Some(company) = explicit {
        return Ok(company.max(0));
    }
    match request {
        Some(request) => Ok(crate::company::current(request).await?.unwrap_or(0).max(0)),
        None => Ok(0),
    }
}

/// As linhas gravadas de uma empresa (0 = global), decodificadas do JSON.
async fn rows(company: i64) -> laravel::Result<Map<String, Value>> {
    if !installed().await {
        return Ok(Map::new());
    }
    let rows = db::table(TABLE).select(["key", "value"]).filter(col("company_id").eq(company)).get::<JsonRow>().await?;
    let mut out = Map::new();
    for JsonRow(row) in rows {
        let Some(key) = row.get("key").and_then(Value::as_str) else { continue };
        let value = match row.get("value") {
            Some(Value::String(text)) => serde_json::from_str::<Value>(text).unwrap_or(Value::Null),
            _ => Value::Null,
        };
        out.insert(key.to_owned(), value);
    }
    Ok(out)
}

async fn generation() -> i64 {
    cache::get::<i64>(GENERATION).await.ok().flatten().unwrap_or(0)
}

async fn cache_key(company: i64) -> String {
    format!("ptah.settings.{}.{company}", generation().await)
}

/// Os valores efetivos de uma empresa: os dela por cima dos globais (em cache).
async fn values(company: i64) -> laravel::Result<Map<String, Value>> {
    let key = cache_key(company).await;
    if let Ok(Some(found)) = cache::get::<Map<String, Value>>(&key).await {
        return Ok(found);
    }
    let mut merged = rows(0).await?;
    if company > 0 {
        merged.extend(rows(company).await?);
    }
    // So guarda o que veio da tabela instalada: um "vazio" de antes do `migrate` nao fica.
    if installed().await {
        if let Err(error) = cache::put(&key, &merged, 3650.days()).await {
            tracing::debug!(%error, "ptah: cache das configuracoes indisponivel");
        }
    }
    Ok(merged)
}

async fn forget(company: i64) {
    let key = cache_key(company).await;
    let _ = cache::forget(&key).await;
    // Mudar o global muda o efetivo de toda empresa sem valor proprio.
    if company == 0 {
        match cache::increment(GENERATION, 1).await {
            Ok(Some(_)) => {}
            _ => {
                let _ = cache::put(GENERATION, 1_i64, 3650.days()).await;
            }
        }
    }
}

/// `get()`: o valor da empresa, senao o global, senao o padrao declarado (senao `default`). Uma
/// chave nao declarada le `default`.
pub async fn get(key: &str, default: Value, company: i64) -> laravel::Result<Value> {
    let Some(def) = definition(key) else { return Ok(default) };
    let values = values(company).await?;
    if let Some(value) = values.get(key) {
        return Ok(value.clone());
    }
    Ok(if def.default.is_null() { default } else { def.default })
}

/// De onde vem um valor efetivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Company,
    Global,
    Default,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Company => "company",
            Self::Global => "global",
            Self::Default => "default",
        }
    }
}

/// `all()`: cada chave declarada com o valor efetivo e de onde veio.
pub async fn all(company: i64) -> laravel::Result<Vec<(String, Value, Source)>> {
    let own = if company > 0 { rows(company).await? } else { Map::new() };
    let global = rows(0).await?;
    Ok(definitions()
        .into_iter()
        .map(|(key, def)| match (own.get(&key), global.get(&key)) {
            (Some(v), _) => (key, v.clone(), Source::Company),
            (None, Some(v)) => (key, v.clone(), Source::Global),
            (None, None) => (key, def.default.clone(), Source::Default),
        })
        .collect())
}

/// `set()`: grava o valor (no tipo) na empresa (0 = global). Uma chave nao declarada e um erro.
pub async fn set(key: &str, value: &Value, company: i64, user: Option<i64>) -> laravel::Result<()> {
    let Some(def) = definition(key) else {
        return Err(laravel::Error::msg(format!("Setting \"{key}\" is not declared (PtahServiceProvider::setting).")));
    };
    let company = company.max(0);
    let stored = serde_json::to_string(&cast(value, &def))?;
    let existing = db::table(TABLE).select(["id"]).filter(col("key").eq(key.to_owned()) & col("company_id").eq(company)).first::<JsonRow>().await?;
    match existing.and_then(|JsonRow(r)| r.get("id").and_then(Value::as_i64)) {
        Some(id) => {
            db::table(TABLE)
                .filter(col("id").eq(id))
                .update(Values::new().set("value", stored).set("updated_by", db::Value::BigInteger(user)).set("updated_at", db::raw!("CURRENT_TIMESTAMP")))
                .await?;
        }
        None => {
            db::table(TABLE)
                .insert(
                    Values::new()
                        .set("key", key.to_owned())
                        .set("company_id", company)
                        .set("value", stored)
                        .set("updated_by", db::Value::BigInteger(user))
                        .set("created_at", db::raw!("CURRENT_TIMESTAMP"))
                        .set("updated_at", db::raw!("CURRENT_TIMESTAMP")),
                )
                .await?;
        }
    }
    forget(company).await;
    Ok(())
}

/// `reset()`: apaga o valor proprio da empresa (volta ao global).
pub async fn reset(key: &str, company: i64) -> laravel::Result<()> {
    let company = company.max(0);
    if installed().await {
        db::table(TABLE).filter(col("key").eq(key.to_owned()) & col("company_id").eq(company)).delete().await?;
    }
    forget(company).await;
    Ok(())
}

// ── Os helpers (ptah_setting) ───────────────────────────────────────────────

/// `ptah_setting('chave')`: o valor da empresa ativa deste pedido, senao o global, senao o padrao
/// declarado. Uma chave nao declarada le `null`.
pub async fn setting(request: &Request, key: &str) -> laravel::Result<Value> {
    setting_or(request, key, Value::Null).await
}

/// `ptah_setting('chave', $default)`.
pub async fn setting_or(request: &Request, key: &str, default: impl Into<Value>) -> laravel::Result<Value> {
    let company = company_for(None, Some(request)).await?;
    get(key, default.into(), company).await
}

/// `ptah_setting('chave', null, $companyId)`: numa empresa explicita (`None`: o valor global) —
/// fora de um pedido (jobs, comandos).
pub async fn setting_in(key: &str, company: Option<i64>) -> laravel::Result<Value> {
    let company = company_for(Some(company.unwrap_or(0)), None).await?;
    get(key, Value::Null, company).await
}

/// `SettingsService::set` (company `None`: global).
pub async fn set_setting(key: &str, value: impl Into<Value>, company: Option<i64>, user: Option<i64>) -> laravel::Result<()> {
    let company = company_for(Some(company.unwrap_or(0)), None).await?;
    set(key, &value.into(), company, user).await
}

/// `SettingsService::reset`: a empresa volta ao valor global.
pub async fn reset_setting(key: &str, company: i64) -> laravel::Result<()> {
    reset(key, company).await
}

// ── O instalador (ptah:settings:install) ────────────────────────────────────

/// A migration que o `ptah:settings:install` escreve no app (o stub do PHP).
pub(crate) const MIGRATION: &str = r#"use laravel::db::AnyTransaction;

// Os valores das configuracoes do sistema (ptah::setting, /ptah-settings), declaradas em
// src/ptah_settings.rs. Escrita por `ptah:settings:install`. So cria se faltar (um banco do
// ptah PHP ja a tem: o mesmo esquema).
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_settings").await? {
        return Ok(());
    }

    tx.schema()
        .create("ptah_settings", |table| {
            table.id();
            table.string("key").length(100);
            // 0 = global (vale para toda empresa sem valor proprio). Nao nulo: um UNIQUE com
            // NULL deixaria duas linhas globais da mesma chave.
            table.big_integer("company_id").default(0);
            table.text("value").nullable();
            table.big_integer("updated_by").nullable();
            table.timestamps();
            table.unique(["key", "company_id"]).name("ptah_settings_key_company_unique");
        })
        .await
}
"#;

/// O `src/ptah_settings.rs` (o `config/ptah-settings.php` publicado): onde o app declara.
pub(crate) const DEFINITIONS_FILE: &str = r#"//! As configuracoes do sistema (`/ptah-settings`, `ptah::setting`): declare aqui o que um
//! administrador pode mudar sem deploy. Os valores ficam na tabela ptah_settings, por empresa
//! com PTAH_SETTINGS_PER_COMPANY=true (o padrao), caindo no global e depois no `default`.
//!
//! Tipos: text, textarea, integer, decimal, boolean, email, url, date, select (com `.options`).
//! `.rules("min:0|max:365")` acrescenta regras do validador. `.secret()` mascara o valor na tela
//! (ele continua gravado como veio — credenciais de verdade ficam no .env).
//!
//! Exemplo:
//!
//! ```ignore
//! ("company_display_name", ptah::SettingDef::text("Nome exibido").group("Geral").default("")),
//! ("invoice_due_days", ptah::SettingDef::integer("Vencimento (dias)").group("Financeiro").default(30).rules("min:0|max:365")),
//! ("orders_require_approval", ptah::SettingDef::boolean("Pedido exige aprovação").group("Vendas").default(false)),
//! ("default_carrier", ptah::SettingDef::select("Transportadora padrão").group("Vendas")
//!     .options(&[("correios", "Correios"), ("jadlog", "Jadlog")]).default("correios")),
//! ```

pub fn settings() -> Vec<(&'static str, ptah::SettingDef)> {
    vec![]
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn defs() -> Vec<(String, SettingDef)> {
        vec![
            ("invoice_due_days".into(), SettingDef::integer("Vencimento").group("Financeiro").default(30).rules("min:0|max:365")),
            ("approval".into(), SettingDef::boolean("Exige aprovação").group("Vendas").default(false)),
            ("carrier".into(), SettingDef::select("Transportadora").options(&[("correios", "Correios"), ("jadlog", "Jadlog")]).default("correios")),
            ("broken".into(), SettingDef::new("color", "Cor")),
        ]
    }

    #[test]
    fn por_empresa_por_padrao_como_no_php() {
        assert!(include_str!("mod.rs").contains("#[env(\"PTAH_SETTINGS_PER_COMPANY\", default = true)]"));
        assert!(per_company());
        assert_eq!(TYPES.len(), 9);
    }

    #[test]
    fn tipo_desconhecido_fica_de_fora() {
        register(defs());
        let keys: Vec<String> = definitions().into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["invoice_due_days", "approval", "carrier"]);
    }

    #[test]
    fn valor_no_tipo() {
        // values_resolve_company_then_global_then_default_with_their_type (o cast)
        let int = SettingDef::integer("x");
        assert_eq!(cast(&json!("45"), &int), json!(45));
        assert_eq!(cast(&json!(""), &int), Value::Null);
        assert_eq!(cast(&json!("1,5"), &SettingDef::decimal("x")), json!(1.5));
        let flag = SettingDef::boolean("x");
        assert_eq!(cast(&json!("1"), &flag), json!(true));
        assert_eq!(cast(&json!(true), &flag), json!(true));
        assert_eq!(cast(&json!(""), &flag), json!(false));
        assert_eq!(cast(&json!("no"), &flag), json!(false));
        assert_eq!(cast(&json!(12), &SettingDef::text("x")), json!("12"));
    }

    #[test]
    fn arquivos_do_instalador() {
        assert!(MIGRATION.contains("table.unique([\"key\", \"company_id\"]).name(\"ptah_settings_key_company_unique\")"));
        assert!(MIGRATION.contains("table.big_integer(\"company_id\").default(0)"));
        assert!(DEFINITIONS_FILE.contains("pub fn settings() -> Vec<(&'static str, ptah::SettingDef)>"));
    }
}
