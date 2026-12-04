//! `/ptah-settings` e a API que o `PtahSettings` do @ptah-ui/kit chama (`core/admin/menu.ts`): o
//! `SettingsPage` + `MenuApiController::settings|saveSettings|resetSetting` do PHP.
//!
//! - quem abre: `ptah_can_manage_structure` (MASTER com o modulo de permissoes; sem ele,
//!   `PTAH_STRUCTURE_EDITOR`), conferido antes de ler qualquer coisa do pedido (403);
//! - `scope`: `company` (a empresa ativa) ou `global` (so MASTER com o modulo de permissoes;
//!   negado e um 403, nunca uma gravacao em outro lugar); outro valor, 422;
//! - so as chaves declaradas sao gravadas, validadas pelo tipo e pelas `rules`; um segredo nunca
//!   vai ao navegador e um segredo em branco e "nao mudou";
//! - sem a tabela: `installed: false` na leitura e 409 na gravacao.

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use super::{SettingDef, Source, all, company_for, definitions, installed, per_company, reset, set};
use crate::admin;
use crate::lang::{t, tr};

/// O estado da tela (`SettingsPage`: `editingGlobal` e os valores carregados).
struct Screen {
    global: bool,
    company: i64,
    values: Map<String, Value>,
    sources: Map<String, Value>,
}

async fn structure(request: &Request) -> laravel::Result<()> {
    if !crate::permission::can_manage_structure(request).await? {
        return Err(laravel::abort_with(403, t("permission_denied")));
    }
    Ok(())
}

/// Quem pode editar o global: todos os que abrem a tela sem o modulo de permissoes; com ele, MASTER.
async fn can_edit_global(request: &Request) -> laravel::Result<bool> {
    Ok(!crate::modules::current().permissions || crate::permission::is_master(request).await?)
}

/// `load()`: os valores efetivos do escopo, o segredo esvaziado.
async fn load(screen: &mut Screen) -> laravel::Result<()> {
    let defs = definitions();
    screen.values = Map::new();
    screen.sources = Map::new();
    for (key, value, source) in all(if screen.global { 0 } else { screen.company }).await? {
        let secret = defs.iter().any(|(k, d)| *k == key && d.secret);
        screen.values.insert(key.clone(), if secret { Value::String(String::new()) } else { value });
        screen.sources.insert(key, Value::String(source.as_str().to_owned()));
    }
    Ok(())
}

/// O `scope` pedido (corpo ou query). 422 para outro valor; 403 para o global negado.
async fn screen_for(request: &Request) -> laravel::Result<Result<Screen, Response>> {
    structure(request).await?;
    let body = admin::body(request);
    let query = admin::query(request);
    let scope = match body.get("scope").or_else(|| query.get("scope")) {
        Some(Value::Null) | None => String::new(),
        Some(other) => crate::render::php_string(other),
    };
    if !scope.is_empty() && scope != "company" && scope != "global" {
        return Ok(Err(admin::invalid(&[("scope".into(), t("settings_scope_invalid").to_owned())])));
    }
    let company = company_for(None, Some(request)).await?;
    // mount(): sem empresa (ou sem `per_company`), o global.
    let mut global = company == 0;
    if scope == "company" || scope == "global" {
        let wants_global = scope == "global";
        // editGlobal(): o global vale para todas as empresas — so MASTER com o modulo de permissoes.
        if !(wants_global && !can_edit_global(request).await?) {
            global = wants_global || company == 0;
        }
        if wants_global && !global {
            return Err(laravel::abort_with(403, t("permission_denied")));
        }
    }
    let mut screen = Screen { global, company, values: Map::new(), sources: Map::new() };
    load(&mut screen).await?;
    Ok(Ok(screen))
}

/// O que a tela desenha: os grupos na ordem das definicoes (sem grupo: "Geral"), cada campo com
/// o valor (o segredo ja vazio) e de onde ele vem. As fontes cruas nunca saem.
async fn payload(request: &Request, screen: &Screen) -> laravel::Result<Value> {
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    for (key, def) in definitions() {
        let name = if def.group.is_empty() { t("settings_group_general").to_owned() } else { def.group.clone() };
        let field = json!({
            "key": key,
            "label": if def.label.is_empty() { key.clone() } else { def.label.clone() },
            "type": def.kind,
            "help": def.help.clone().filter(|h| !h.is_empty()),
            "secret": def.secret,
            "options": def.options.iter().map(|(v, l)| json!({ "value": v, "label": l })).collect::<Vec<_>>(),
            "value": screen.values.get(&key).cloned().unwrap_or(Value::Null),
            "source": screen.sources.get(&key).cloned().unwrap_or_else(|| json!(Source::Default.as_str())),
        });
        match groups.iter_mut().find(|(g, _)| *g == name) {
            Some((_, fields)) => fields.push(field),
            None => groups.push((name, vec![field])),
        }
    }
    Ok(json!({
        "installed": installed().await,
        "scope": if screen.global { "global" } else { "company" },
        "per_company": per_company() && screen.company > 0,
        "can_edit_global": can_edit_global(request).await?,
        "groups": groups.into_iter().map(|(name, fields)| json!({ "name": name, "fields": fields })).collect::<Vec<_>>(),
    }))
}

/// O valor ja e deste escopo (uma linha gravada nele).
fn written(source: &str, own: Source) -> bool {
    source == own.as_str()
}

fn not_installed() -> Response {
    (StatusCode::CONFLICT, Json(json!({ "ok": false, "installed": false, "error": t("settings_not_installed") }))).into_response()
}

// ── A validacao (as regras do SettingsPage::save) ───────────────────────────

/// O primeiro erro de um valor (`nullable` + as regras do tipo + as `rules` da definicao), com a
/// mensagem do validador do Laravel. Vazio (null ou texto em branco) so falha com `required`.
pub(crate) fn validate(value: &Value, def: &SettingDef) -> Option<String> {
    let attribute = def.label.as_str();
    let mut rules: Vec<String> = type_rules(def);
    rules.extend(def.rules.split('|').map(str::trim).filter(|r| !r.is_empty()).map(str::to_owned));
    let empty = value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty());
    let numeric_field = rules.iter().any(|r| r == "integer" || r == "numeric");
    if empty {
        return rules.iter().any(|r| r == "required").then(|| admin::rule("v_required", attribute, None));
    }
    let text = crate::render::php_string(value);
    for rule in &rules {
        let (name, param) = rule.split_once(':').map_or((rule.as_str(), ""), |(n, p)| (n, p));
        let fail = |key: &str, extra: &[(&str, &str)]| {
            let mut args = vec![("attribute", attribute)];
            args.extend_from_slice(extra);
            Some(tr(key, &args))
        };
        let size = || -> f64 {
            if numeric_field && crate::php::is_numeric(text.trim()) {
                crate::php::float_of(&Value::String(text.trim().to_owned()))
            } else {
                text.chars().count() as f64
            }
        };
        let number = |p: &str| p.trim().parse::<f64>().ok();
        let error = match name {
            "nullable" | "required" | "bail" | "sometimes" => None,
            "string" => (!value.is_string()).then(|| fail("v_string", &[])).flatten(),
            "integer" => (!is_integer(value)).then(|| fail("v_integer", &[])).flatten(),
            "numeric" => (!is_number(value)).then(|| fail("v_numeric", &[])).flatten(),
            "boolean" => (!is_boolean(value)).then(|| fail("v_boolean", &[])).flatten(),
            "email" => (!is_email(&text)).then(|| fail("v_email", &[])).flatten(),
            "url" => (!is_url(&text)).then(|| fail("v_url", &[])).flatten(),
            "date" => (!is_date(&text)).then(|| fail("v_date", &[])).flatten(),
            "in" => (!param.split(',').any(|o| o == text)).then(|| fail("v_selected", &[])).flatten(),
            "not_in" => param.split(',').any(|o| o == text).then(|| fail("v_selected", &[])).flatten(),
            "max" => number(param).filter(|max| size() > *max).and_then(|_| fail(if numeric_field { "v_max_number" } else { "v_max" }, &[("n", param.trim())])),
            "min" => number(param).filter(|min| size() < *min).and_then(|_| fail(if numeric_field { "v_min_number" } else { "v_min" }, &[("n", param.trim())])),
            "between" => {
                let (lo, hi) = param.split_once(',').unwrap_or((param, param));
                match (number(lo), number(hi)) {
                    (Some(a), Some(b)) if size() < a || size() > b => {
                        fail(if numeric_field { "v_between_number" } else { "v_between" }, &[("min", lo.trim()), ("max", hi.trim())])
                    }
                    _ => None,
                }
            }
            "digits" => {
                let ok = text.bytes().all(|b| b.is_ascii_digit()) && param.trim().parse::<usize>().is_ok_and(|n| text.len() == n);
                (!ok).then(|| fail("v_digits", &[("n", param.trim())])).flatten()
            }
            "regex" => (!regex_ok(param, &text)).then(|| fail("v_regex", &[])).flatten(),
            // Uma regra que o ptah ainda nao conhece e ignorada.
            _ => None,
        };
        if error.is_some() {
            return error;
        }
    }
    None
}

/// `typeRules()`.
fn type_rules(def: &SettingDef) -> Vec<String> {
    let rules: Vec<String> = match def.kind.as_str() {
        "integer" => vec!["integer".into()],
        "decimal" => vec!["numeric".into()],
        "boolean" => vec!["boolean".into()],
        "email" => vec!["email".into()],
        "url" => vec!["url".into()],
        "date" => vec!["date".into()],
        "select" => vec![format!("in:{}", def.options.iter().map(|(v, _)| v.as_str()).collect::<Vec<_>>().join(","))],
        "textarea" => vec!["string".into(), "max:10000".into()],
        _ => vec!["string".into(), "max:1000".into()],
    };
    rules
}

/// `integer` (FILTER_VALIDATE_INT): um inteiro, ou um texto de inteiro.
fn is_integer(value: &Value) -> bool {
    match value {
        Value::Number(n) => n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.fract() == 0.0),
        Value::String(s) => {
            let s = s.trim();
            let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
        }
        Value::Bool(true) => true,
        _ => false,
    }
}

/// `numeric` (`is_numeric`).
fn is_number(value: &Value) -> bool {
    match value {
        Value::Number(_) => true,
        Value::String(s) => crate::php::is_numeric(s.trim()),
        _ => false,
    }
}

/// `boolean`: true, false, 0, 1, "0", "1".
fn is_boolean(value: &Value) -> bool {
    match value {
        Value::Bool(_) => true,
        Value::Number(n) => matches!(n.as_i64(), Some(0 | 1)),
        Value::String(s) => s == "0" || s == "1",
        _ => false,
    }
}

fn is_email(text: &str) -> bool {
    let Some((local, domain)) = text.rsplit_once('@') else { return false };
    !local.is_empty() && !domain.is_empty() && !text.chars().any(char::is_whitespace) && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
}

/// `url`: um esquema e um host (`https://exemplo.com/x`).
fn is_url(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once("://") else { return false };
    let scheme_ok = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    scheme_ok && !host.is_empty() && !text.chars().any(char::is_whitespace)
}

/// `date` (o `strtotime` do PHP para o que um campo de data manda): AAAA-MM-DD, com hora opcional, ou DD/MM/AAAA.
fn is_date(text: &str) -> bool {
    let text = text.trim();
    !crate::php::is_numeric(text) && crate::php::parse_datetime(text).is_some()
}

fn regex_ok(pattern: &str, text: &str) -> bool {
    let pattern = pattern.trim();
    let (body, flags) = match pattern.chars().next() {
        Some(d) if !d.is_alphanumeric() && d != '\\' && pattern.len() > 1 => match pattern[1..].rfind(d) {
            Some(end) => (&pattern[1..=end], &pattern[end + 2..]),
            None => (pattern, ""),
        },
        _ => (pattern, ""),
    };
    let prefix = if flags.contains('i') { "(?i)" } else { "" };
    regex::Regex::new(&format!("{prefix}{body}")).is_ok_and(|re| re.is_match(text))
}

// ── As rotas ────────────────────────────────────────────────────────────────

/// `GET /ptah-settings`: a pagina Inertia `Ptah/Admin/Settings` (o `PtahSettings` do @ptah-ui/kit).
pub async fn show(request: Request) -> laravel::Result<Page> {
    structure(&request).await?;
    let ptah = crate::shell::layout_props(&request).await?;
    Ok(inertia::render("Ptah/Admin/Settings", props! { title => t("settings_title"), ptah => ptah, locale => crate::lang::current().code() }))
}

/// `GET /ptah/api/admin/settings[?scope=]`.
pub async fn index(request: Request) -> laravel::Result<Response> {
    let screen = match screen_for(&request).await? {
        Ok(screen) => screen,
        Err(refused) => return Ok(refused),
    };
    Ok(Json(payload(&request, &screen).await?).into_response())
}

/// `PUT /ptah/api/admin/settings {scope, values}`: valida e grava no escopo; uma chave que o
/// cliente nao mandou fica como esta (um segredo em branco e "nao mudou").
pub async fn save(request: Request) -> laravel::Result<Response> {
    let mut screen = match screen_for(&request).await? {
        Ok(screen) => screen,
        Err(refused) => return Ok(refused),
    };
    if !installed().await {
        return Ok(not_installed());
    }
    let loaded = screen.values.clone();
    if let Some(Value::Object(incoming)) = admin::body(&request).get("values") {
        screen.values.extend(incoming.clone());
    }
    let defs = definitions();
    let mut input: Vec<(String, Value, SettingDef)> = Vec::new();
    for (key, def) in &defs {
        let Some(value) = screen.values.get(key) else { continue };
        if def.secret && crate::render::php_string(value).is_empty() {
            continue;
        }
        input.push((key.clone(), value.clone(), def.clone()));
    }
    let mut errors = Map::new();
    for (key, value, def) in &input {
        if let Some(message) = validate(value, def) {
            errors.insert(key.clone(), Value::String(message));
        }
    }
    if !errors.is_empty() {
        let settings = payload(&request, &screen).await?;
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "ok": false, "errors": errors, "messages": [], "settings": settings }))).into_response());
    }
    let company = if screen.global { 0 } else { screen.company };
    let user = crate::permission::service::user_of(&request).await?;
    let own = if screen.global { Source::Global } else { Source::Company };
    for (key, value, def) in &input {
        // O formulario manda todo campo: um valor herdado (do global ou o padrao) que ninguem
        // mudou nao vira uma copia no escopo — senao ele deixaria de seguir o global (no PHP vira).
        let source = screen.sources.get(key).and_then(Value::as_str).unwrap_or(Source::Default.as_str());
        if !written(source, own) && loaded.get(key).is_some_and(|before| super::cast(before, def) == super::cast(value, def)) {
            continue;
        }
        set(key, value, company, user).await?;
    }
    load(&mut screen).await?;
    let settings = payload(&request, &screen).await?;
    Ok(Json(json!({ "ok": true, "errors": {}, "messages": [{ "text": t("settings_saved"), "level": "success" }], "settings": settings })).into_response())
}

/// `POST /ptah/api/admin/settings/{key}/reset {scope}`: o valor da empresa sai (volta ao global).
/// No escopo global, ou uma chave nao declarada, nao faz nada.
pub async fn reset_one(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')) {
        laravel::abort!(404);
    }
    let mut screen = match screen_for(&request).await? {
        Ok(screen) => screen,
        Err(refused) => return Ok(refused),
    };
    if !installed().await {
        return Ok(not_installed());
    }
    if !screen.global && definitions().iter().any(|(k, _)| *k == key) {
        reset(&key, company_for(None, Some(&request)).await?).await?;
        load(&mut screen).await?;
    }
    let settings = payload(&request, &screen).await?;
    Ok(Json(json!({ "ok": true, "messages": [], "settings": settings })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn due() -> SettingDef {
        SettingDef::integer("Vencimento").group("Financeiro").default(30).rules("min:0|max:365")
    }

    #[test]
    fn valida_pelo_tipo_e_pelas_regras() {
        // the_screen_saves_validated_values_for_the_active_company (400 > 365)
        assert_eq!(validate(&json!(400), &due()).as_deref(), Some("O campo Vencimento não deve ser maior que 365."));
        assert_eq!(validate(&json!(15), &due()), None);
        assert_eq!(validate(&json!("15"), &due()), None);
        assert_eq!(validate(&json!(-1), &due()).as_deref(), Some("O campo Vencimento deve ser pelo menos 0."));
        assert_eq!(validate(&json!("abc"), &due()).as_deref(), Some("O campo Vencimento deve ser um número inteiro."));
        assert_eq!(validate(&Value::Null, &due()), None, "nullable");
        assert_eq!(validate(&json!(""), &due()), None, "vazio so falha com required");
        assert!(validate(&json!(""), &SettingDef::text("Nome").rules("required")).is_some());
        // a_select_value_outside_its_options_is_refused
        let carrier = SettingDef::select("Transportadora").options(&[("correios", "Correios"), ("jadlog", "Jadlog")]);
        assert_eq!(validate(&json!("hacked"), &carrier).as_deref(), Some("O Transportadora selecionado é inválido."));
        assert_eq!(validate(&json!("jadlog"), &carrier), None);
        let flag = SettingDef::boolean("Exige");
        assert_eq!(validate(&json!(true), &flag), None);
        assert!(validate(&json!("talvez"), &flag).is_some());
        let text = SettingDef::text("Nome");
        assert!(validate(&json!("x".repeat(1001)), &text).is_some(), "max:1000 de texto");
        assert!(validate(&json!(12), &text).is_some(), "string");
        assert!(validate(&json!("a@b"), &SettingDef::email("E-mail")).is_some());
        assert_eq!(validate(&json!("a@b.com"), &SettingDef::email("E-mail")), None);
        assert!(validate(&json!("exemplo.com"), &SettingDef::url("Site")).is_some());
        assert_eq!(validate(&json!("https://exemplo.com/a"), &SettingDef::url("Site")), None);
        assert_eq!(validate(&json!("2026-12-02"), &SettingDef::date("Data")), None);
        assert!(validate(&json!("ontem a noite"), &SettingDef::date("Data")).is_some());
        assert_eq!(validate(&json!("1,5"), &SettingDef::decimal("Taxa")).as_deref(), Some("O campo Taxa deve ser um número."));
        assert_eq!(validate(&json!("1.5"), &SettingDef::decimal("Taxa").rules("between:0,2")), None);
        assert!(validate(&json!("AB-1"), &SettingDef::text("Codigo").rules("regex:/^\\d+$/")).is_some());
        assert_eq!(validate(&json!("123"), &SettingDef::text("Codigo").rules("regex:/^\\d+$/|digits:3")), None);
    }
}
