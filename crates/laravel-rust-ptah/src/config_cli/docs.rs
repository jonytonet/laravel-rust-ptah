//! `ptah:docs <topico>` (o DocsCommand + CliReference + DocsSearch do ptah PHP): o vocabulario do
//! `ptah:config` em poucas linhas, tirado das listas que o proprio parser usa; `--search` procura
//! nos READMEs embutidos no crate, por secao.

use laravel::console::{Console, command};
use serde_json::{Map, Value, json};

use super::parsers;
use crate::crud_store;

pub(crate) const TOPICS: [&str; 6] = ["column", "filter", "style", "action", "join", "mask"];

/// Os documentos embutidos (o `docs/*.md` do PHP).
/// As skills de agente e o bloco do `AGENTS.md` (F5-A) entram na busca, como os `docs/*.md`.
/// So arquivos de dentro do crate: o pacote publicado nao tem o README da raiz do repositorio
/// (o do crate e uma copia dele; `readme_do_crate_igual_ao_da_raiz` confere).
const DOCS: [(&str, &str); 5] = [
    ("README.md", include_str!("../../README.md")),
    ("AGENTS.md (ptah block)", crate::devtools::skills::AGENTS_BLOCK),
    (".agents/skills/ptah-development/SKILL.md", crate::devtools::skills::SKILLS[0].1),
    (".agents/skills/ptah-scaffold/SKILL.md", crate::devtools::skills::SKILLS[1].1),
    (".agents/skills/ptah-config/SKILL.md", crate::devtools::skills::SKILLS[2].1),
];

fn pairs(items: &[(&str, &str)]) -> Value {
    Value::Object(items.iter().map(|(k, v)| ((*k).to_owned(), json!(v))).collect())
}

/// Um topico (None: desconhecido).
pub(crate) fn topic_of(name: &str) -> Option<Value> {
    let masks: Vec<&str> = ["money_brl", "money_usd", "percent", "cpf", "cnpj", "rg", "pis", "ncm", "ean13", "phone", "cep", "plate", "credit_card", "date", "datetime", "time", "integer", "uppercase", "digits", "decimal"].to_vec();
    Some(match name {
        "column" => json!({
            "flag": "--column",
            "format": "field:type[:modifier...][:key=value...]",
            "types": crud_store::COLUMN_TYPES,
            "modifiers": parsers::MODIFIERS,
            "options": Value::Object(parsers::key_map().map(|(k, v)| (k.to_owned(), json!(v))).collect::<Map<_, _>>()),
            "structured": pairs(&[
                ("validation", "rule|rule — e.g. required|email"),
                ("options", "value:Label,value:Label — a select's choices"),
                ("badges", "value|color|label,... — a select with only badges derives its options"),
                ("sd_array_search", "col,col"),
            ]),
            "renderers": crud_store::RENDERERS,
            "notes": [
                "Modifiers are BARE: `:sortable`, never `sortable=true` (that stores a key nothing reads).",
                "Search covers every text column automatically — there is no searchable option.",
                "A full config key (`colsMinWidth=120px`) is accepted as-is.",
                "An unknown option is stored AND warned about; the warning names the likely intent.",
            ],
            "example": "status:select:label=Status:renderer=badge:badges=active|green|Ativo,inactive|red|Inativo",
        }),
        "filter" => json!({
            "flag": "--filter",
            "format": "field:type[:key=value...]",
            "types": ["text", "number", "date", "select"],
            "options": pairs(&[
                ("label", "shown in the panel"),
                ("operator", "default operator (see operators)"),
                ("options", "value:Label,... for a select filter"),
                ("whereHas", "relation to filter through"),
                ("field_relation", "column on the related model"),
                ("aggregate", "sum|count|… for a HAVING filter"),
            ]),
            "operators": ["=", "!=", ">", "<", ">=", "<=", "LIKE"],
            "example": "status:select:label=Status:operator==:options=active:Ativo,inactive:Inativo",
        }),
        "style" => json!({
            "flag": "--style",
            "format": "field:condition:value:css",
            "conditions": crud_store::STYLE_CONDITIONS,
            "notes": [
                "The css segment is last and may contain `:` and `;`.",
                "The css may use `{{column}}` placeholders — only a safe value (hex colour, keyword) is substituted.",
                "`*` as the condition applies to every row.",
            ],
            "example": "is_active:==:0:background:#FEF2F2;color:#B91C1C;",
        }),
        "action" => json!({
            "flag": "--action",
            "format": "name:type:value[:key=value...]",
            "types": crud_store::ACTION_TYPES,
            "colors": ["primary", "success", "danger", "warning", "info", "secondary"],
            "options": pairs(&[("icon", "Boxicons class, e.g. bx-check"), ("color", "see colors"), ("permission", "gate or ptah permission that shows the action")]),
            "example": "approve:livewire:approve(%id%):icon=bx-check:color=success",
        }),
        "join" => json!({
            "flag": "--join",
            "format": "type:table:first=second[:distinct][:select=...]",
            "types": ["left", "inner"],
            "options": pairs(&[("select", "col:alias,col2:alias2 or `col as alias`"), ("distinct", "bare `distinct`, or distinct=true|false")]),
            "example": "left:suppliers:products.supplier_id=suppliers.id:select=suppliers.name:supplier_name",
        }),
        "mask" => json!({
            "flag": "--column",
            "format": "field:type:mask=<name>",
            "masks": masks,
            "transforms": ["money_to_float", "digits_only", "plate_clean", "date_br_to_iso", "date_iso_to_br", "uppercase", "lowercase", "trim"],
            "notes": ["Register an app mask with PtahServiceProvider::mask(name, patterns, store), or turn on the `br` preset (mask_preset(\"br\") / PTAH_MASK_PRESETS=br)."],
            "example": "document:text:mask=digits",
        }),
        _ => return None,
    })
}

/// `CliReference::render`: o topico em texto compacto.
pub(crate) fn render(name: &str, topic: &Value) -> String {
    let s = |k: &str| topic.get(k).map(crate::config::scalar_text).unwrap_or_default();
    let mut out = vec![format!("{name} — {}=\"{}\"", s("flag"), s("format"))];
    for (key, value) in topic.as_object().into_iter().flatten() {
        if ["flag", "format", "example", "notes"].contains(&key.as_str()) {
            continue;
        }
        match value {
            Value::Object(map) => out.push(format!("{key}: {}", map.iter().map(|(k, v)| format!("{k}→{}", crate::config::scalar_text(v))).collect::<Vec<_>>().join(", "))),
            Value::Array(list) => out.push(format!("{key}: {}", list.iter().map(crate::config::scalar_text).collect::<Vec<_>>().join(", "))),
            other => out.push(format!("{key}: {}", crate::config::scalar_text(other))),
        }
    }
    for note in topic.get("notes").and_then(Value::as_array).into_iter().flatten() {
        out.push(format!("• {}", crate::config::scalar_text(note)));
    }
    out.push(format!("example: {}=\"{}\"", s("flag"), s("example")));
    out.join("\n")
}

const STOPWORDS: [&str; 28] = [
    "and", "the", "for", "with", "how", "what", "from", "that", "this", "into", "not", "are", "can", "does", "por", "para", "com", "que", "uma", "como", "dos", "das", "nos",
    "nas", "sem", "mais", "qual", "quando",
];

fn terms(query: &str) -> Vec<String> {
    let folded = crate::menu::fold(query);
    let mut out: Vec<String> = Vec::new();
    for w in folded.split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | ':' | '-'))) {
        if w.len() >= 3 && !STOPWORDS.contains(&w) && !out.iter().any(|o| o == w) {
            out.push(w.to_owned());
        }
    }
    out
}

fn sections(markdown: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut heading = String::new();
    let mut body: Vec<&str> = Vec::new();
    let mut fence = false;
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            fence = !fence;
        }
        let hashes = line.chars().take_while(|c| *c == '#').count();
        if !fence && (1..=4).contains(&hashes) && line[hashes..].starts_with(char::is_whitespace) && !line[hashes..].trim().is_empty() {
            if !heading.is_empty() || !body.join("\n").trim().is_empty() {
                out.push((heading.clone(), body.join("\n")));
            }
            heading = line[hashes..].trim().to_owned();
            body.clear();
            continue;
        }
        body.push(line);
    }
    out.push((heading, body.join("\n")));
    out
}

fn count_word_starts(text: &str, term: &str) -> usize {
    let bytes = text.as_bytes();
    text.match_indices(term).filter(|(i, _)| *i == 0 || !(bytes[i - 1].is_ascii_lowercase() || bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'_')).count()
}

/// `DocsSearch::search`: as secoes que mais casam (o titulo pesa 15).
pub(crate) fn search(query: &str, limit: usize) -> Vec<Value> {
    let terms = terms(query);
    if terms.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(usize, String, String, String)> = Vec::new();
    for (file, markdown) in DOCS {
        for (heading, body) in sections(markdown) {
            let (h, b) = (crate::menu::fold(&heading), crate::menu::fold(&body));
            let (mut score, mut matched) = (0usize, 0usize);
            for term in &terms {
                let in_heading = count_word_starts(&h, term);
                let in_body = count_word_starts(&b, term).min(6);
                if in_heading + in_body > 0 {
                    matched += 1;
                }
                score += in_heading * 15 + in_body;
            }
            if matched > 0 && score > 0 {
                let lines: Vec<&str> = body.trim().lines().collect();
                let trimmed = if lines.len() <= 40 { lines.join("\n") } else { format!("{}\n…", lines[..40].join("\n")) };
                hits.push((score * matched, file.to_owned(), heading, trimmed));
            }
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    hits.into_iter().take(limit.max(1)).map(|(score, file, heading, body)| json!({"file": file, "heading": heading, "score": score, "body": body})).collect()
}

/// The reference of the `ptah:config` options by topic, taken from the parser itself.
#[command("ptah:docs")]
pub async fn docs(
    /// column, filter, style, action, join or mask.
    topic: Option<String>,
    /// Searches the READMEs and shows the best sections.
    #[arg(long)]
    search: Option<String>,
    /// How many sections --search shows.
    #[arg(long, default_value_t = 3)]
    limit: usize,
    /// JSON output.
    #[arg(long)]
    json: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let query = search.unwrap_or_default().trim().to_owned();
    if !query.is_empty() {
        let hits = search_hits(&query, limit);
        if json {
            console.line(Value::Array(hits).to_string());
            return Ok(0);
        }
        if hits.is_empty() {
            console.line(format!("No section of the docs matches '{query}'. Try fewer or other words (accents and case are ignored)."));
            return Ok(0);
        }
        for hit in hits {
            console.line(format!("── {} § {}", crate::config::scalar_text(&hit["file"]), crate::config::scalar_text(&hit["heading"])));
            console.line(crate::config::scalar_text(&hit["body"]));
            console.new_line();
        }
        return Ok(0);
    }
    let Some(name) = topic else {
        console.line(format!("topics: {}", TOPICS.join(", ")));
        console.line("usage: ptah:docs <topic> [--json]");
        return Ok(0);
    };
    let Some(found) = topic_of(&name) else {
        console.error(format!("Unknown topic '{name}'. Topics: {}", TOPICS.join(", ")));
        return Ok(1);
    };
    if json {
        console.line(found.to_string());
    } else {
        console.line(render(&name, &found));
    }
    Ok(0)
}

fn search_hits(query: &str, limit: usize) -> Vec<Value> {
    search(query, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_exemplo_passa_pelo_parser_de_verdade() {
        for name in TOPICS {
            let t = topic_of(name).unwrap();
            let example = t["example"].as_str().unwrap();
            match name {
                "column" | "mask" => assert!(parsers::parse_column(example).unknown.is_empty(), "{name}"),
                "filter" => assert!(parsers::discarded_filter_tokens(example).is_empty()),
                "style" => assert!(parsers::parse_style(example).is_ok()),
                "action" => assert!(parsers::parse_action(example).is_ok()),
                "join" => assert!(parsers::parse_join(example).is_ok()),
                _ => unreachable!(),
            }
            let text = render(name, &t);
            assert!(text.starts_with(&format!("{name} — ")) && text.contains("example: "));
        }
        assert!(topic_of("nope").is_none());
        assert!(render("column", &topic_of("column").unwrap()).contains("min_width→colsMinWidth"));
    }

    #[test]
    fn busca_nas_docs() {
        assert!(!search("ptah:forge", 3).is_empty());
        assert!(search("zzzz qqqq", 3).is_empty());
        assert!(terms("Como a permissão por coluna").contains(&"permissao".to_owned()));
    }

    /// O README do crate (o do crates.io e o que o `--search` embute) e uma copia do da raiz do
    /// repositorio. Fora do repositorio (o pacote publicado), nao ha o que comparar.
    #[test]
    fn readme_do_crate_igual_ao_da_raiz() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../README.md");
        let Ok(text) = std::fs::read_to_string(&root) else { return };
        let same = text.replace("\r\n", "\n") == include_str!("../../README.md").replace("\r\n", "\n");
        assert!(same, "copie o README.md da raiz para crates/laravel-rust-ptah/README.md");
    }
}
