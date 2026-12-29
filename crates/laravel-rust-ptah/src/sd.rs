//! O searchdropdown no modo `service` (`SearchDropdownSource` + `SearchDropdownLabelSource`
//! do ptah PHP) e as mascaras dos rotulos (`SearchDropdownMask`).
//!
//! No PHP a config nomeava uma classe; aqui o app registra a fonte com um nome, e a config
//! aponta o nome e uma CHAVE (`colsSDModel: "Filiais\\ativas"`, ou `colsSDService` +
//! `colsSDServiceMethod`). A chave e entregue a fonte, nunca chamada: uma fonte serve
//! varios dropdowns.
//!
//! ```ignore
//! struct Filiais;
//! impl ptah::SearchDropdownSource for Filiais {
//!     fn search<'a>(&'a self, query: &'a str, key: &'a str) -> ptah::LookupFuture<'a, Vec<ptah::LookupItem>> {
//!         Box::pin(async move { Ok(vec![ptah::LookupItem::new(1, "Matriz")]) })
//!     }
//! }
//! PtahServiceProvider::new().lookup_source("Filiais", Filiais)
//! ```

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use serde_json::{Map, Value, json};

use crate::config::scalar_text;

pub type LookupFuture<'a, T> = Pin<Box<dyn Future<Output = laravel::Result<T>> + Send + 'a>>;

/// Uma opcao do dropdown: valor, rotulo e as linhas extras (`labelTwo`/`labelThree`).
#[derive(Debug, Clone, PartialEq)]
pub struct LookupItem {
    pub value: Value,
    pub label: String,
    pub label_two: Option<String>,
    pub label_three: Option<String>,
}

impl LookupItem {
    pub fn new(value: impl Into<Value>, label: impl Into<String>) -> Self {
        Self { value: value.into(), label: label.into(), label_two: None, label_three: None }
    }

    #[must_use]
    pub fn two(mut self, text: impl Into<String>) -> Self {
        self.label_two = Some(text.into());
        self
    }

    #[must_use]
    pub fn three(mut self, text: impl Into<String>) -> Self {
        self.label_three = Some(text.into());
        self
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut item = Map::new();
        let value = match &self.value {
            v @ (Value::String(_) | Value::Number(_) | Value::Bool(_)) => v.clone(),
            other => Value::String(scalar_text(other)),
        };
        item.insert("value".into(), value);
        item.insert("label".into(), Value::String(self.label.clone()));
        if let Some(two) = &self.label_two {
            item.insert("labelTwo".into(), json!(two));
        }
        if let Some(three) = &self.label_three {
            item.insert("labelThree".into(), json!(three));
        }
        Value::Object(item)
    }
}

/// A fonte de um searchdropdown `service`.
pub trait SearchDropdownSource: Send + Sync + 'static {
    /// As opcoes para o que a pessoa digitou (`""`: a lista inicial). `key`: a parte da
    /// config depois do nome da fonte.
    fn search<'a>(&'a self, query: &'a str, key: &'a str) -> LookupFuture<'a, Vec<LookupItem>>;

    /// O rotulo de um valor ja salvo (editar abre o campo com ele). Sem implementar, o
    /// ptah procura o valor em `search(valor, key)`.
    fn label<'a>(&'a self, _value: &'a Value, _key: &'a str) -> LookupFuture<'a, Option<String>> {
        Box::pin(async { Ok(None) })
    }
}

static SOURCES: OnceLock<Vec<(String, Arc<dyn SearchDropdownSource>)>> = OnceLock::new();

pub(crate) fn set(sources: Vec<(String, Arc<dyn SearchDropdownSource>)>) {
    let _ = SOURCES.set(sources);
}

/// Os nomes das fontes registradas (o `ptah:config:doctor` confere os searchdropdown `service`).
pub(crate) fn names() -> Vec<String> {
    SOURCES.get().map(|s| s.iter().map(|(n, _)| n.clone()).collect()).unwrap_or_default()
}

/// A fonte e a chave que a config aponta: `Fonte\chave`, `Fonte/chave`, `Fonte@chave`
/// ou `App\Services\Fonte\chave` (vale o ultimo nome antes da chave).
pub(crate) fn find(target: &str) -> Option<(Arc<dyn SearchDropdownSource>, String)> {
    let target = target.trim();
    let (path, key) = target.rsplit_once(['\\', '/', '@']).unwrap_or((target, ""));
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let sources = SOURCES.get()?;
    sources
        .iter()
        .find(|(n, _)| n == name || n == path)
        .or_else(|| sources.iter().find(|(n, _)| n == target))
        .map(|(_, source)| (source.clone(), if sources.iter().any(|(n, _)| n == target) { String::new() } else { key.to_owned() }))
}

/// `SearchDropdownMask::format`: cnpj, cpf, money, phone, date; outro nome, o valor como esta.
pub fn mask(value: &str, name: &str) -> String {
    let digits: String = value.chars().filter(char::is_ascii_digit).collect();
    match name {
        "cnpj" => crate::validate::bare_cnpj(value)
            .map_or_else(|| value.to_owned(), |v| format!("{}.{}.{}/{}-{}", &v[..2], &v[2..5], &v[5..8], &v[8..12], &v[12..])),
        "cpf" if digits.len() == 11 => format!("{}.{}.{}-{}", &digits[..3], &digits[3..6], &digits[6..9], &digits[9..]),
        "money" => {
            let clean: String = value.chars().filter(|c| c.is_ascii_digit() || matches!(c, ',' | '.')).collect();
            format!("R$ {}", crate::php::number_format(crate::php::float(&clean.replace(',', ".")), 2, ",", "."))
        }
        "phone" if digits.len() == 11 => format!("({}) {} {}-{}", &digits[..2], &digits[2..3], &digits[3..7], &digits[7..]),
        "phone" if digits.len() == 10 => format!("({}) {}-{}", &digits[..2], &digits[2..6], &digits[6..]),
        "date" => crate::php::parse_datetime(value).map_or_else(|| value.to_owned(), |dt| crate::php::date_format(dt, "d/m/Y", crate::lang::current())),
        _ => value.to_owned(),
    }
}

/// A mascara configurada (`colsSDMaskOne|Two|Three`); `defaultMask` ou vazio: nenhuma.
pub fn apply(value: &str, configured: &str) -> String {
    if configured.is_empty() || configured == "defaultMask" { value.to_owned() } else { mask(value, configured) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mascaras_dos_rotulos() {
        assert_eq!(mask("52998224725", "cpf"), "529.982.247-25");
        assert_eq!(mask("11444777000161", "cnpj"), "11.444.777/0001-61");
        assert_eq!(mask("12ABC34501DE35", "cnpj"), "12.ABC.345/01DE-35");
        assert_eq!(mask("12ABC", "cnpj"), "12ABC");
        assert_eq!(mask("11988887777", "phone"), "(11) 9 8888-7777");
        assert_eq!(mask("1133224455", "phone"), "(11) 3322-4455");
        assert_eq!(mask("1234.5", "money"), "R$ 1.234,50");
        assert_eq!(mask("123", "cpf"), "123", "um cpf incompleto fica como esta");
        assert_eq!(apply("x", "defaultMask"), "x");
        let item = LookupItem::new(3, "Agro").two("agro@vida.test").to_json();
        assert_eq!(item, json!({"value": 3, "label": "Agro", "labelTwo": "agro@vida.test"}));
    }
}
