//! `colsMetodoCustom`: o valor da celula calculado por uma funcao do app (o `resolveCustomMethod`
//! do `HasCrudRenderers` do ptah PHP).
//!
//! No PHP a config nomeia uma classe de `App\Services` e o metodo:
//! `"CellFormatter\dateTime(%created_at%, 'd/m/Y H:i')"`. No Rust nao ha classe para chamar pelo
//! nome: o app registra uma funcao no provider com o MESMO nome, e a config importada do PHP
//! funciona sem mudar.
//!
//! ```ignore
//! PtahServiceProvider::new().cell_method("CellFormatter\\dateTime", |args, _row| {
//!     args.first().map(ptah::cell_arg_text).unwrap_or_default()
//! })
//! ```
//!
//! O nome aceita o prefixo `App\Services\` ou nao, `/` ou `\`, e e comparado sem diferenciar
//! maiusculas (como as classes e os metodos do PHP). Os argumentos sao os do PHP, lidos do mesmo
//! jeito (o `str_getcsv` e as regras de cada token): `%campo%` e o valor da linha (`""` quando nulo,
//! ausente ou de uma coluna negada), `'texto'` e `"texto"` sao literais, um numero vira numero e o
//! resto vai como o texto do token. O que a funcao devolve e escapado, salvo `colsMetodoRaw: true`.

use std::sync::{Arc, OnceLock};

use serde_json::{Map, Value};

/// A funcao de um `colsMetodoCustom`: os argumentos da config ja resolvidos e a linha inteira.
pub type CellMethod = Arc<dyn Fn(&[Value], &Map<String, Value>) -> String + Send + Sync>;

type Registry = Vec<(String, CellMethod)>;

static METHODS: OnceLock<Registry> = OnceLock::new();

pub(crate) fn set(methods: Registry) {
    let _ = METHODS.set(methods);
}

/// O nome como o registro compara: `/` vira `\`, sem `\` na ponta, sem o `App\Services\`, em minusculas.
pub(crate) fn normalize(name: &str) -> String {
    let name = name.trim().replace('/', "\\");
    let name = name.trim_matches('\\').to_lowercase();
    name.strip_prefix("app\\services\\").map_or(name.clone(), str::to_owned)
}

/// A chamada que a config descreve: `Caminho\Classe\metodo(args)`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Call {
    /// O caminho da classe com `\` (o `str_replace('/', '\\', ...)` do PHP).
    pub class: String,
    pub method: String,
    pub args: Vec<Arg>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Arg {
    /// `%campo%`: o valor da linha.
    Field(String),
    Value(Value),
}

impl Call {
    /// O nome registrado que atende esta chamada.
    pub(crate) fn key(&self) -> String {
        normalize(&format!("{}\\{}", self.class, self.method))
    }
}

/// O `preg_match('/^(.+)\\\\(\w+)\((.*)\)$/')` do PHP: o ULTIMO `\metodo(` antes do `)` final.
pub(crate) fn parse(pattern: &str) -> Option<Call> {
    // Sem /s nem /D: o `.` nao casa quebra de linha e o `$` aceita uma no fim.
    let pattern = pattern.strip_suffix('\n').unwrap_or(pattern);
    if pattern.contains('\n') {
        return None;
    }
    let inner = pattern.strip_suffix(')')?;
    let bytes = inner.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    // O `(.+)` guloso: tenta da direita para a esquerda o `\` que comeca um `\w+(`.
    for i in (1..bytes.len()).rev() {
        if bytes[i] != b'\\' {
            continue;
        }
        let mut j = i + 1;
        while j < bytes.len() && is_word(bytes[j]) {
            j += 1;
        }
        if j == i + 1 || j >= bytes.len() || bytes[j] != b'(' {
            continue;
        }
        let class = inner[..i].replace('/', "\\");
        let method = inner[i + 1..j].to_owned();
        let params = php_trim(&inner[j + 1..]);
        let args = if params.is_empty() { Vec::new() } else { str_getcsv(params).into_iter().map(|t| token(&t)).collect() };
        return Some(Call { class, method, args });
    }
    None
}

/// O `trim()` do PHP (espaco, \t, \n, \r, \0, \x0B).
fn php_trim(s: &str) -> &str {
    s.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0B'])
}

/// Um token do `str_getcsv`, como o PHP o le.
fn token(raw: &str) -> Arg {
    let t = php_trim(raw);
    if let Some(field) = t.strip_prefix('%').and_then(|r| r.strip_suffix('%'))
        && !field.is_empty()
        && field.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
    {
        return Arg::Field(field.to_owned());
    }
    for quote in ['\'', '"'] {
        if t.len() >= 2 && t.starts_with(quote) && t.ends_with(quote) {
            return Arg::Value(Value::String(t[1..t.len() - 1].to_owned()));
        }
    }
    if let Some(n) = php_number(t) {
        return Arg::Value(n);
    }
    Arg::Value(Value::String(t.to_owned()))
}

/// `is_numeric($t) ? $t + 0 : null`: inteiro quando cabe e nao tem `.`/expoente, senao float.
fn php_number(t: &str) -> Option<Value> {
    let b = t.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - int_start;
    let mut frac_digits = 0;
    let mut float = false;
    if i < b.len() && b[i] == b'.' {
        float = true;
        i += 1;
        let s = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        frac_digits = i - s;
    }
    if int_digits + frac_digits == 0 {
        return None;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut k = i + 1;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
            k += 1;
        }
        let s = k;
        while k < b.len() && b[k].is_ascii_digit() {
            k += 1;
        }
        if k == s {
            return None;
        }
        float = true;
        i = k;
    }
    if i != b.len() {
        return None;
    }
    if !float
        && let Ok(n) = t.parse::<i64>()
    {
        return Some(Value::from(n));
    }
    t.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number)
}

/// O `str_getcsv($s)` do PHP 8 (delimitador `,`, aspas `"`, escape `\`).
pub(crate) fn str_getcsv(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len();
    let mut out = Vec::new();
    let mut p = 0;
    loop {
        // Espaco antes das aspas e pulado; sem aspas, fica (o trim do token o tira).
        let mut q = p;
        while q < n && chars[q] != ',' && chars[q].is_ascii_whitespace() {
            q += 1;
        }
        if q < n && chars[q] == '"' {
            p = q + 1;
            let mut field = String::new();
            // Dentro das aspas: `""` e uma aspa; `\` leva o proximo caractere junto, como esta.
            loop {
                if p >= n {
                    break;
                }
                let c = chars[p];
                if c == '\\' {
                    field.push(c);
                    if p + 1 < n {
                        field.push(chars[p + 1]);
                    }
                    p += 2;
                } else if c == '"' {
                    if p + 1 < n && chars[p + 1] == '"' {
                        field.push('"');
                        p += 2;
                    } else {
                        p += 1;
                        break;
                    }
                } else {
                    field.push(c);
                    p += 1;
                }
            }
            // O que vem depois das aspas, ate a virgula, entra como esta.
            while p < n && chars[p] != ',' {
                field.push(chars[p]);
                p += 1;
            }
            out.push(field);
        } else {
            let start = p;
            while p < n && chars[p] != ',' {
                p += 1;
            }
            out.push(chars[start..p].iter().collect());
        }
        if p < n && chars[p] == ',' {
            p += 1;
            continue;
        }
        break;
    }
    out
}

/// `data_get($row, 'a.b')`: o campo inteiro primeiro, depois o caminho em objetos e listas.
fn field_value(row: &Map<String, Value>, field: &str) -> Value {
    let direct = row.get(field).filter(|v| !v.is_null()).cloned();
    let nested = || {
        let mut parts = field.split('.');
        let mut current = row.get(parts.next()?)?;
        for part in parts {
            current = match current {
                Value::Object(o) => o.get(part)?,
                Value::Array(a) => a.get(part.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        (!current.is_null()).then(|| current.clone())
    };
    direct.or_else(|| if field.contains('.') { nested() } else { None }).unwrap_or_else(|| Value::String(String::new()))
}

/// Os argumentos de uma chamada, resolvidos contra a linha.
pub(crate) fn resolve_args(call: &Call, row: &Map<String, Value>) -> Vec<Value> {
    call.args
        .iter()
        .map(|a| match a {
            Arg::Field(f) => field_value(row, f),
            Arg::Value(v) => v.clone(),
        })
        .collect()
}

/// A funcao registrada para esse nome.
pub(crate) fn find(key: &str) -> Option<CellMethod> {
    let key = normalize(key);
    METHODS.get()?.iter().find(|(n, _)| *n == key).map(|(_, f)| f.clone())
}

/// Os `colsMetodoCustom` da config que nenhuma funcao registrada atende (o `ptah:check` e o `ptah:screen`).
pub(crate) fn unregistered(pattern: &str) -> bool {
    match parse(pattern) {
        Some(call) => find(&call.key()).is_none(),
        None => true,
    }
}

/// O texto da celula (ainda nao escapado) e se a funcao rodou. `None`: nao ha chamada valida nem
/// funcao registrada (ou ela entrou em panico) — a celula mostra o valor, como antes.
pub(crate) fn call(pattern: &str, row: &Map<String, Value>) -> Option<String> {
    let call = parse(pattern)?;
    let method = find(&call.key())?;
    let args = resolve_args(&call, row);
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| method(&args, row))) {
        Ok(text) => Some(text),
        Err(_) => {
            tracing::warn!(pattern, "ptah: colsMetodoCustom panicked; the cell shows the value");
            None
        }
    }
}

/// As funcoes dos testes (o registro e um so por processo).
#[cfg(test)]
pub(crate) fn install_for_tests() {
    let upper: CellMethod = Arc::new(|args: &[Value], _: &Map<String, Value>| args.iter().map(arg_text).collect::<Vec<_>>().join("|").to_uppercase());
    let tag: CellMethod = Arc::new(|args: &[Value], row: &Map<String, Value>| {
        format!("<b>{}</b>#{}", args.first().map(arg_text).unwrap_or_default(), row.get("id").map(arg_text).unwrap_or_default())
    });
    let boom: CellMethod = Arc::new(|_: &[Value], _: &Map<String, Value>| panic!("boom"));
    let _ = METHODS.set(vec![(normalize(r"App\Services\Fmt\upper"), upper), (normalize("Fmt/tag"), tag), (normalize(r"Fmt\boom"), boom)]);
}

/// O texto de um argumento como o `(string)` do PHP (null/false → "", true → "1").
pub fn arg_text(value: &Value) -> String {
    crate::render::php_string(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row() -> Map<String, Value> {
        json!({ "a": "A", "b": 2, "n": null, "z": 0, "f": false }).as_object().unwrap().clone()
    }

    fn parsed(pattern: &str) -> Option<(String, String, Value)> {
        parse(pattern).map(|c| {
            let args = resolve_args(&c, &row());
            (c.class, c.method, Value::Array(args))
        })
    }

    /// Os vetores gerados pelo PHP 8.3 (o parser do `resolveCustomMethod` rodado sobre a mesma linha).
    #[test]
    fn parser_matches_php() {
        type Case<'a> = (&'a str, Option<(&'a str, &'a str, Value)>);
        let cases: Vec<Case<'_>> = vec![
            ("F\\m(%a%, %b%)", Some(("F", "m", json!(["A", 2])))),
            ("F\\m()", Some(("F", "m", json!([])))),
            ("F\\m(   )", Some(("F", "m", json!([])))),
            ("F\\m(%a%, 'lit', 3)", Some(("F", "m", json!(["A", "lit", 3])))),
            ("F\\m(%n%, %z%, %f%, %missing%)", Some(("F", "m", json!(["", 0, false, ""])))),
            ("F\\m('a, b')", Some(("F", "m", json!(["'a", "b'"])))),
            ("F\\m(\"a, b\", c)", Some(("F", "m", json!(["a, b", "c"])))),
            ("F\\m(\"a\"\"b\")", Some(("F", "m", json!(["a\"b"])))),
            ("F\\m(\"a\\\"b\")", Some(("F", "m", json!(["a\\\"b"])))),
            ("F\\m(\"ab\"cd, e)", Some(("F", "m", json!(["abcd", "e"])))),
            ("F\\m(\"abc)", Some(("F", "m", json!(["abc"])))),
            ("F\\m(a,)", Some(("F", "m", json!(["a", ""])))),
            ("F\\m(\"5\", '5', 5, -2.5, 1e3, +7, 007, .5, 1., 0x1A)", Some(("F", "m", json!([5, "5", 5, -2.5, 1000.0, 7, 7, 0.5, 1.0, "0x1A"])))),
            ("F\\m(x  ,  \"q\"z)", Some(("F", "m", json!(["x", "qz"])))),
            ("F\\m(\"\"\"a\"\"\")", Some(("F", "m", json!(["a"])))),
            ("F\\m('')", Some(("F", "m", json!([""])))),
            ("F\\m(')", Some(("F", "m", json!(["'"])))),
            ("A/B\\m(%a%)", Some(("A\\B", "m", json!(["A"])))),
            ("App\\Services\\Fmt\\dateTime(%a%)", Some(("App\\Services\\Fmt", "dateTime", json!(["A"])))),
            ("Fmt\\json(%a%, 'x\\y(z)')", Some(("Fmt\\json(%a%, 'x", "y", json!(["z)'"])))),
            ("noBackslash(%a%)", None),
            ("F\\m(%a%", None),
            ("\\m(%a%)", None),
            ("F\\m-x(%a%)", None),
            ("F\\m(%a.b%)", Some(("F", "m", json!([""])))),
            ("F\\m(% a %)", Some(("F", "m", json!(["% a %"])))),
            ("F\\m(%a%)\n", Some(("F", "m", json!(["A"])))),
        ];
        for (pattern, want) in cases {
            let want = want.map(|(c, m, a)| (c.to_owned(), m.to_owned(), a));
            assert_eq!(parsed(pattern), want, "{pattern:?}");
        }
    }

    #[test]
    fn numbers_keep_php_types() {
        assert_eq!(php_number("007"), Some(json!(7)));
        assert_eq!(php_number("1e3"), Some(json!(1000.0)));
        assert_eq!(php_number("99999999999999999999"), Some(json!(1e20)));
        assert_eq!(php_number("."), None);
        assert_eq!(php_number("1e"), None);
        assert_eq!(php_number("-"), None);
    }

    #[test]
    fn dotted_field_reads_nested_json() {
        let r = json!({ "meta": { "city": "Recife" }, "x.y": "flat" }).as_object().unwrap().clone();
        let c = parse("F\\m(%meta.city%, %x.y%, %meta.none%)").unwrap();
        assert_eq!(resolve_args(&c, &r), vec![json!("Recife"), json!("flat"), json!("")]);
    }

    #[test]
    fn names_normalize_like_php_classes() {
        assert_eq!(normalize("App\\Services\\CellFormatter\\dateTime"), "cellformatter\\datetime");
        assert_eq!(normalize("CellFormatter/dateTime"), "cellformatter\\datetime");
        assert_eq!(normalize("\\App/Services/Fmt\\json"), "fmt\\json");
        assert_eq!(parse("CellFormatter/sub\\dateTime(%a%)").unwrap().key(), "cellformatter\\sub\\datetime");
    }
}
