//! Brazilian field types for [laravel-rust-ptah](https://crates.io/crates/laravel-rust-ptah): CEP,
//! CNPJ, CPF, phone, and Pix key.
//!
//! ```ignore
//! PtahServiceProvider::new().plugin(ptah_br::Br::new())
//! ```
//!
//! A screen uses them in `colsTipo`, and `colsFill` says which fields receive what the CEP or the
//! CNPJ finds:
//!
//! ```json
//! {"colsNomeFisico": "zip", "colsTipo": "br.cep",
//!  "colsFill": {"street": "address", "district": "district", "city": "city", "state": "uf"}}
//! ```
//!
//! The CEP gives `street`, `district`, `city`, and `state`. The CNPJ gives `name`, `trade_name`,
//! `street`, `number`, `complement`, `district`, `city`, `state`, `zip`, `email`, and `phone`.

mod documents;

use std::collections::HashMap;

use laravel::http::client;
use laravel::prelude::*;
use ptah::{FieldFill, FieldType, Plugin, PluginFuture, PluginRegistry};
use serde_json::Value;

use documents::{bare_cnpj, digits, is_cnpj, is_cpf, is_phone, pix_key, show_pix};

/// The plugin.
#[derive(Debug, Clone)]
pub struct Br {
    offline: bool,
    brasil: String,
    via_cep: String,
}

impl Default for Br {
    fn default() -> Self {
        Self { offline: false, brasil: "https://brasilapi.com.br".into(), via_cep: "https://viacep.com.br".into() }
    }
}

impl Br {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sends nothing to another service: the types keep their masks and validations, and fill no
    /// field.
    #[must_use]
    pub fn offline(mut self) -> Self {
        self.offline = true;
        self
    }

    /// The addresses of BrasilAPI and ViaCEP, for a copy of your own.
    #[must_use]
    pub fn services(mut self, brasil_api: &str, via_cep: &str) -> Self {
        brasil_api.trim_end_matches('/').clone_into(&mut self.brasil);
        via_cep.trim_end_matches('/').clone_into(&mut self.via_cep);
        self
    }
}

impl Plugin for Br {
    fn name(&self) -> &str {
        "br"
    }

    fn register(&self, r: &mut PluginRegistry<'_>) {
        let portuguese = r.locale() == "pt_BR";
        let check = |valid: fn(&str) -> bool, en: &'static str, pt: &'static str| {
            let why = if portuguese { pt } else { en };
            move |text: &str| (!valid(text)).then(|| why.to_owned())
        };
        let invalid = ("The field :label is invalid.", "O campo :label é inválido.");
        let mut cep = FieldType::new()
            .mask(&["00000-000"], "digits")
            .valid(check(|text| digits(text).len() == 8, "The field :label must have 8 digits.", "O campo :label deve ter 8 dígitos."));
        let mut cnpj = FieldType::new().mask(&["**.***.***/****-00"], "alnum_upper").valid(check(is_cnpj, invalid.0, invalid.1));
        if !self.offline {
            cep = cep.fill(Cep(self.clone()));
            cnpj = cnpj.fill(Cnpj(self.clone()));
        }
        r.field_type("br.cep", cep);
        r.field_type("br.cnpj", cnpj);
        r.field_type("br.cpf", FieldType::new().mask(&["000.000.000-00"], "digits").valid(check(is_cpf, invalid.0, invalid.1)));
        r.field_type(
            "br.phone",
            FieldType::new()
                .mask(&["(00) 0000-0000", "(00) 00000-0000"], "digits")
                .valid(check(is_phone, "The field :label must be a phone with its area code.", "O campo :label deve ser um telefone com DDD.")),
        );
        r.field_type(
            "br.pix",
            FieldType::new()
                .store(|text| pix_key(text).map_or_else(|| text.trim().to_owned(), |(_, key)| key))
                .format(show_pix)
                .valid(check(|text| pix_key(text).is_some(), "The field :label is not a Pix key.", "O campo :label não é uma chave Pix.")),
        );
    }
}

type Found = HashMap<String, String>;

struct Cep(Br);

impl FieldFill for Cep {
    fn fill<'a>(&'a self, text: &'a str) -> PluginFuture<'a, Found> {
        Box::pin(async move {
            let cep = digits(text);
            remembered(format!("cep:{cep}"), async || {
                // O segundo servico fica com parte do tempo que o formulario espera.
                let first = ask(format!("{}/api/cep/v2/{cep}", self.0.brasil), 1_500).await;
                if let Ok(found) = &first
                    && !text_of(found, "city").is_empty()
                {
                    return Ok(address(found, ["street", "neighborhood", "city", "state"]));
                }
                let other = match ask(format!("{}/ws/{cep}/json/", self.0.via_cep), 1_500).await {
                    Ok(other) => other,
                    Err(second) => return Err(laravel::Error::msg(match first {
                        Err(first) => format!("{first}; {second}"),
                        Ok(_) => second.to_string(),
                    })),
                };
                if text_of(&other, "localidade").is_empty() {
                    return Err(nothing());
                }
                Ok(address(&other, ["logradouro", "bairro", "localidade", "uf"]))
            })
            .await
        })
    }
}

struct Cnpj(Br);

impl FieldFill for Cnpj {
    fn fill<'a>(&'a self, text: &'a str) -> PluginFuture<'a, Found> {
        Box::pin(async move {
            let cnpj = bare_cnpj(text);
            remembered(format!("cnpj:{cnpj}"), async || {
                let found = ask(format!("{}/api/cnpj/v1/{cnpj}", self.0.brasil), 3_000).await?;
                if text_of(&found, "razao_social").is_empty() {
                    return Err(nothing());
                }
                let mut out = address(&found, ["logradouro", "bairro", "municipio", "uf"]);
                let street = format!("{} {}", text_of(&found, "descricao_tipo_de_logradouro"), text_of(&found, "logradouro"));
                for (name, value) in [
                    ("street", street.trim().to_owned()),
                    ("name", text_of(&found, "razao_social")),
                    ("trade_name", text_of(&found, "nome_fantasia")),
                    ("number", text_of(&found, "numero")),
                    ("complement", text_of(&found, "complemento")),
                    ("zip", zip_text(found.get("cep"))),
                    ("email", text_of(&found, "email").to_lowercase()),
                    ("phone", digits(&text_of(&found, "ddd_telefone_1"))),
                ] {
                    out.insert(name.to_owned(), value);
                }
                Ok(out)
            })
            .await
        })
    }
}

async fn ask(url: String, milliseconds: i64) -> laravel::Result<Value> {
    Ok(client::get(url).timeout(milliseconds.milliseconds()).await?.ensure_successful()?.json::<Value>()?)
}

fn nothing() -> laravel::Error {
    laravel::Error::msg("the service has no answer for it")
}

fn text_of(found: &Value, key: &str) -> String {
    found.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// `[street, district, city, state]`: os nomes no servico.
fn address(found: &Value, keys: [&str; 4]) -> Found {
    ["street", "district", "city", "state"].into_iter().zip(keys).map(|(name, key)| (name.to_owned(), text_of(found, key))).collect()
}

/// Um CEP que veio como texto ou como numero, que perde o primeiro zero.
fn zip_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => digits(text),
        Some(Value::Number(n)) => n.as_u64().map(|n| format!("{n:08}")).unwrap_or_default(),
        _ => String::new(),
    }
}

/// Guarda a resposta por 30 dias. Uma falha e perguntada de novo na proxima vez.
async fn remembered(key: String, find: impl AsyncFnOnce() -> laravel::Result<Found>) -> laravel::Result<Found> {
    let key = format!("ptah:br:{key}");
    if let Ok(Some(known)) = laravel::cache::get::<Found>(&key).await {
        return Ok(known);
    }
    let found = find().await?;
    // Sem cache, a resposta serve do mesmo jeito.
    let _ = laravel::cache::put(&key, &found, 30.days()).await;
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn documentos() {
        for (valid, text, want) in [
            (is_cpf as fn(&str) -> bool, "529.982.247-25", true),
            (is_cpf, "52998224725", true),
            (is_cpf, "52998224724", false),
            (is_cpf, "11111111111", false),
            (is_cpf, "a52998224725", false),
            (is_cnpj, "11.222.333/0001-81", true),
            (is_cnpj, "12.abc.345/01DE-35", true),
            (is_cnpj, "12ABC34501DE34", false),
            (is_cnpj, "00000000000000", false),
            (is_cnpj, "", false),
            (is_phone, "(41) 99999-1234", true),
            (is_phone, "(41) 3333-1234", true),
            (is_phone, "(20) 99999-1234", false),
            (is_phone, "(41) 89999-1234", false),
            (is_phone, "9999-1234", false),
            (is_phone, "tel 4133331234", false),
        ] {
            assert_eq!(valid(text), want, "{text}");
        }
    }

    #[test]
    fn chaves_pix() {
        for (text, want) in [
            ("529.982.247-25", Some(("cpf", "52998224725"))),
            ("12.abc.345/01de-35", Some(("cnpj", "12ABC34501DE35"))),
            (" Ana@Example.com ", Some(("email", "ana@example.com"))),
            ("(41) 99999-1234", Some(("phone", "+5541999991234"))),
            ("+55 41 99999-1234", Some(("phone", "+5541999991234"))),
            ("+55 55 99999-1234", Some(("phone", "+5555999991234"))),
            ("123E4567-E89B-12D3-A456-426614174000", Some(("random", "123e4567-e89b-12d3-a456-426614174000"))),
            ("ana", None),
            ("a@b", None),
            ("+1 41 99999-1234", None),
        ] {
            assert_eq!(pix_key(text), want.map(|(kind, key)| (kind, key.to_owned())), "{text}");
        }
        for (stored, want) in [
            ("52998224725", "529.982.247-25 (CPF)"),
            ("12ABC34501DE35", "12.ABC.345/01DE-35 (CNPJ)"),
            ("+5541999991234", "(41) 99999-1234"),
            ("ana@example.com", "ana@example.com"),
        ] {
            assert_eq!(show_pix(stored), want);
        }
    }

    #[test]
    fn cep_em_texto_ou_numero() {
        assert_eq!(zip_text(Some(&json!(1_001_000))), "01001000");
        assert_eq!(zip_text(Some(&json!("80010-000"))), "80010000");
        assert_eq!(zip_text(None), "");
    }

    fn found(pairs: &[(&str, &str)]) -> Found {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    #[test]
    fn preenche_pelo_servico_e_pela_reserva() {
        let app = laravel::Application::configure().replace_env(laravel::config::Env::default()).create();
        laravel::testing::__run(app.scope(async || {
            let http = client::fake()
                .with("brasilapi.com.br/api/cep/v2/80010000", json!({"street": "Rua XV", "neighborhood": "Centro", "city": "Curitiba", "state": "PR"}))
                .with("brasilapi.com.br/api/cep/v2/*", 500)
                .with("viacep.com.br/ws/01001000/json/", json!({"logradouro": "Praça da Sé", "bairro": "Sé", "localidade": "São Paulo", "uf": "SP"}))
                .with("viacep.com.br/*", json!({"erro": true}))
                .with("brasilapi.com.br/api/cnpj/v1/11222333000181", json!({"razao_social": "ACME LTDA", "nome_fantasia": "Acme", "descricao_tipo_de_logradouro": "RUA", "logradouro": "XV", "numero": "10", "complemento": "", "bairro": "CENTRO", "municipio": "CURITIBA", "uf": "PR", "cep": "80010000", "email": "OI@ACME.COM", "ddd_telefone_1": "41 33331234"}));
            assert_eq!(Cep(Br::new()).fill("80010-000").await.unwrap(), found(&[("street", "Rua XV"), ("district", "Centro"), ("city", "Curitiba"), ("state", "PR")]));
            http.assert_sent_count(1);
            assert_eq!(Cep(Br::new()).fill("01001-000").await.unwrap(), found(&[("street", "Praça da Sé"), ("district", "Sé"), ("city", "São Paulo"), ("state", "SP")]));
            assert!(Cep(Br::new()).fill("99999-999").await.is_err());
            let company = Cnpj(Br::new()).fill("11.222.333/0001-81").await.unwrap();
            assert_eq!(company, found(&[("street", "RUA XV"), ("district", "CENTRO"), ("city", "CURITIBA"), ("state", "PR"), ("name", "ACME LTDA"), ("trade_name", "Acme"), ("number", "10"), ("complement", ""), ("zip", "80010000"), ("email", "oi@acme.com"), ("phone", "4133331234")]));
        }));
    }
}
