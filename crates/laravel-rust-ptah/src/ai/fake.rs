//! O provedor `fake` (extensao do Rust; o PHP testa com o `Prism::fake()`): responde sem chave e
//! sem rede, de forma deterministica, para testar o chat inteiro — streaming, ferramentas,
//! confirmacao, anexos e os erros do provedor.
//!
//! - pede `getCurrentDateTime` quando a mensagem fala de data/hora/hoje;
//! - pede `find_menu` com "onde fica X" / "where is X" / "menu";
//! - pede `getSystemInfo` com "sistema"/"system";
//! - `use a ferramenta NOME {"arg": 1}` (ou `tool NOME`) chama qualquer ferramenta oferecida;
//! - `fake:erro:401` (ou 404, 429, 500) simula a falha do provedor; `fake:vazio`, uma resposta vazia;
//! - o resto e um eco em Markdown (com a lista dos anexos recebidos).
//!
//! Depois de uma ferramenta, redige a resposta a partir do resultado.

use std::time::Duration;

use serde_json::{Value, json};

use super::failure::ProviderError;
use super::providers::{Ask, Msg, Part, StepOut, ToolCall};
use super::turn::Emitter;

fn words(text: &str) -> usize {
    text.split_whitespace().count().max(1)
}

/// A decisao do fake para um pedido (pura: testada sem rede).
pub fn decide(ask: &Ask<'_>) -> Result<StepOut, ProviderError> {
    let last_user = ask.messages.iter().rposition(|m| matches!(m, Msg::User { .. }));
    let (text, parts) = match last_user.map(|i| &ask.messages[i]) {
        Some(Msg::User { text, parts }) => (text.clone(), parts.clone()),
        _ => (String::new(), Vec::new()),
    };
    let lower = crate::menu::fold(&text);
    let pt = crate::lang::current() == crate::lang::Lang::PtBr;
    let input_tokens = ask.messages.iter().map(|m| match m {
        Msg::User { text, .. } | Msg::Assistant { text, .. } => words(text),
        Msg::Tool { output, .. } => words(output),
    }).sum::<usize>() as u64;
    let answer = |t: String| Ok(StepOut { output_tokens: words(&t) as u64, text: t, calls: Vec::new(), input_tokens });

    if let Some(code) = lower.split("fake:erro:").nth(1).and_then(|r| r.get(..3)).and_then(|c| c.parse::<u16>().ok()) {
        let body = match code {
            401 => "{\"error\":{\"message\":\"Invalid API key (fake)\",\"type\":\"invalid_request_error\"}}",
            404 => "{\"error\":{\"message\":\"The model `fake-x` does not exist\"}}",
            429 => "{\"error\":{\"message\":\"Rate limit reached (fake)\"}}",
            _ => "{\"error\":{\"message\":\"Upstream failure (fake)\"}}",
        };
        return Err(ProviderError::status(code, body));
    }
    if lower.contains("fake:vazio") {
        return answer(String::new());
    }

    // O pedido de redacao depois das ferramentas (`composeFromToolResults`).
    if text.starts_with("The tools below already ran in this turn") {
        let json_part = text.split_once("\n\n").map(|(_, j)| j).unwrap_or("[]");
        let results: Value = serde_json::from_str(json_part).unwrap_or(Value::Null);
        return answer(compose(&results, pt));
    }

    // Ferramentas ja rodaram depois da ultima pergunta: a resposta sai do resultado.
    if let Some(i) = last_user {
        let outputs: Vec<(String, String)> = ask.messages[i + 1..].iter().filter_map(|m| if let Msg::Tool { name, output, .. } = m { Some((name.clone(), output.clone())) } else { None }).collect();
        if !outputs.is_empty() {
            let results: Vec<Value> = outputs.iter().map(|(n, o)| json!({ "tool": n, "result": serde_json::from_str::<Value>(o).unwrap_or(Value::String(o.clone())) })).collect();
            return answer(compose(&Value::Array(results), pt));
        }
    }

    let offered = |name: &str| ask.tools.iter().any(|t| t.name == name);
    let call = |name: &str, arguments: Value| Ok(StepOut { text: String::new(), calls: vec![ToolCall { id: format!("fake_{name}"), name: name.to_owned(), arguments }], input_tokens, output_tokens: 1 });

    // `use a ferramenta NOME {...}` / `tool NOME`.
    for marker in ["use a ferramenta ", "ferramenta ", "use the tool ", "tool "] {
        if let Some(rest) = text.find(marker).map(|at| &text[at + marker.len()..]) {
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-').collect();
            if offered(&name) {
                let arguments = rest.find('{').and_then(|at| serde_json::from_str::<Value>(&rest[at..]).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
                return call(&name, arguments);
            }
        }
    }
    if offered("find_menu") && ["onde fica", "onde esta", "where is", "menu", "como chego"].iter().any(|k| lower.contains(k)) {
        let query = ["onde fica ", "onde esta ", "where is ", "como chego em ", "como chego na ", "como chego no "]
            .iter()
            .find_map(|k| lower.split_once(k).map(|(_, q)| q.to_owned()))
            .unwrap_or_default()
            .replace(['?', '!', '.'], "");
        let query = query.split_whitespace().filter(|w| !matches!(*w, "a" | "o" | "as" | "os" | "tela" | "de" | "do" | "da" | "the" | "screen")).collect::<Vec<_>>().join(" ");
        return call("find_menu", json!({ "query": query }));
    }
    if offered("getCurrentDateTime") && ["data", "hora", "hoje", "dia da semana", "date", "time", "today"].iter().any(|k| lower.split(|c: char| !c.is_alphanumeric()).any(|w| w == *k) || lower.contains(&format!(" {k}"))) {
        return call("getCurrentDateTime", json!({}));
    }
    if offered("getSystemInfo") && ["sistema", "system"].iter().any(|k| lower.contains(k)) {
        return call("getSystemInfo", json!({}));
    }

    // O eco.
    let attached: Vec<String> = parts.iter().filter_map(|p| if let Part::Text(t) = p { t.lines().next().map(str::to_owned) } else { None }).filter(|l| l.contains("anexou") || l.contains("attached")).collect();
    let mut out = if pt {
        format!("**Assistente de teste (fake)** — você escreveu:\n\n> {}\n\nPosso:\n- dizer a **data e hora** (pergunte \"que dia é hoje?\");\n- achar uma tela no menu (\"onde fica clientes?\");\n- chamar uma ferramenta (`use a ferramenta nome`).", text.replace('\n', "\n> "))
    } else {
        format!("**Test assistant (fake)** — you wrote:\n\n> {}\n\nI can:\n- tell the **date and time** (ask \"what day is today?\");\n- find a screen in the menu (\"where is customers?\");\n- call a tool (`use the tool name`).", text.replace('\n', "\n> "))
    };
    if let Some(first) = attached.first() {
        out.push_str(&format!("\n\n{first}"));
    }
    answer(out)
}

/// A resposta a partir dos resultados das ferramentas, em Markdown.
fn compose(results: &Value, pt: bool) -> String {
    let mut out = String::new();
    for item in results.as_array().into_iter().flatten() {
        let tool = item["tool"].as_str().unwrap_or("?");
        let result = &item["result"];
        out.push_str(&format!("{} `{tool}`:\n\n", if pt { "Resultado de" } else { "Result of" }));
        if result["status"] == "awaiting_confirmation" {
            out.push_str(if pt { "Preparei a prévia acima. **Nada foi gravado**: clique em Confirmar para executar." } else { "I prepared the preview above. **Nothing was written**: click Confirm to run it." });
        } else if let Some(list) = result["results"].as_array() {
            for r in list {
                out.push_str(&format!("- **{}**: {} ({})\n", r["screen"].as_str().unwrap_or_default(), r["path"].as_str().unwrap_or_default(), r["url"].as_str().unwrap_or_default()));
            }
        } else if result["found"] == json!(0) {
            out.push_str(if pt { "Não achei essa tela no menu." } else { "I could not find that screen in the menu." });
        } else if let Some(map) = result.as_object() {
            out.push_str(if pt { "| Campo | Valor |\n|---|---|\n" } else { "| Field | Value |\n|---|---|\n" });
            for (k, v) in map {
                let v = if let Value::String(s) = v { s.clone() } else { v.to_string() };
                out.push_str(&format!("| {k} | {} |\n", v.replace('|', "\\|")));
            }
        } else {
            out.push_str(&result.to_string());
        }
        out.push('\n');
    }
    out.trim_end().to_owned()
}

/// Um passo: no streaming, o texto sai em pedacos de tres palavras (para ver chegando).
pub async fn step(ask: &Ask<'_>, stream: bool, emitter: &Emitter) -> Result<StepOut, ProviderError> {
    let out = decide(ask)?;
    if out.text.is_empty() {
        return Ok(out);
    }
    if !stream {
        emitter.push(&out.text).await;
        return Ok(out);
    }
    let pieces: Vec<&str> = out.text.split_inclusive(' ').collect();
    for chunk in pieces.chunks(3) {
        emitter.push(&chunk.concat()).await;
        laravel::task::sleep(Duration::from_millis(40)).await;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::providers::ToolSpec;

    fn spec(name: &str) -> ToolSpec {
        ToolSpec { name: name.into(), description: String::new(), parameters: json!({}) }
    }

    #[test]
    fn o_fake_decide_ferramenta_eco_e_erro() {
        let tools = vec![spec("getCurrentDateTime"), spec("find_menu"), spec("getSystemInfo"), spec("criar_lembrete")];
        let ask = |msgs: &[Msg]| decide(&Ask { system: "", messages: msgs, tools: &tools });
        assert_eq!(ask(&[Msg::user("Que dia é hoje?")]).unwrap().calls[0].name, "getCurrentDateTime");
        let menu = ask(&[Msg::user("Onde fica a tela de clientes?")]).unwrap();
        assert_eq!((menu.calls[0].name.as_str(), menu.calls[0].arguments.clone()), ("find_menu", json!({ "query": "clientes" })));
        let tool = ask(&[Msg::user("use a ferramenta criar_lembrete {\"texto\": \"x\"}")]).unwrap();
        assert_eq!(tool.calls[0].arguments, json!({ "texto": "x" }));
        let echo = ask(&[Msg::user("olá")]).unwrap();
        assert!(echo.calls.is_empty() && echo.text.contains("> olá"));
        assert_eq!(ask(&[Msg::user("fake:erro:401")]).unwrap_err().reason(), "auth");
        assert!(ask(&[Msg::user("fake:vazio")]).unwrap().text.is_empty());
        // Depois da ferramenta, a resposta sai do resultado.
        let after = ask(&[
            Msg::user("Onde fica clientes?"),
            Msg::Assistant { text: String::new(), calls: vec![] },
            Msg::Tool { call_id: "x".into(), name: "find_menu".into(), output: "{\"found\":1,\"results\":[{\"screen\":\"Clientes\",\"path\":\"Cadastros > Clientes\",\"url\":\"/customers\"}]}".into() },
        ])
        .unwrap();
        assert!(after.text.contains("**Clientes**: Cadastros > Clientes (/customers)"), "{}", after.text);
        // Sem a ferramenta oferecida (sem permissao), nao a pede.
        let none = decide(&Ask { system: "", messages: &[Msg::user("que dia é hoje")], tools: &[] }).unwrap();
        assert!(none.calls.is_empty());
    }
}
