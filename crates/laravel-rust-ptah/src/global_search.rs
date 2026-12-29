//! A busca da barra do topo (Ctrl+K; `Support/GlobalSearch` do ptah PHP 1.73.0). O navegador ja tem
//! as telas do menu; aqui saem os registros das telas com `.global_search()`. Cada tela responde
//! pelo proprio motor: o gate, a empresa e a busca dela.

use laravel::prelude::*;
use serde_json::{Value, json};

use crate::runtime::Runtime;
use crate::{menu, screens};

pub(crate) const URL: &str = "/ptah/search";
const MIN: usize = 2;
const LONGEST: usize = 100;
pub(crate) const LIMIT: u64 = 5;

/// `GET /ptah/search?q=`: 404 desligada.
pub async fn index(request: Request) -> laravel::Result<Json<Value>> {
    if !menu::settings().global_search {
        laravel::abort!(404);
    }
    let input = crate::listing::query(&request);
    let term: String = input.get("q").and_then(Value::as_str).unwrap_or_default().trim().chars().take(LONGEST).collect();
    let mut groups = Vec::new();
    if term.chars().count() >= MIN {
        for screen in screens::all().into_iter().filter(|s| s.global_search) {
            let Some(page) = screen.page.as_deref() else { continue };
            match group(&screen.key, page, &term, &request).await {
                Ok(found) => groups.extend(found),
                Err(error) if (400..500).contains(&error.status().as_u16()) => {}
                // Uma tela quebrada nao leva as outras junto.
                Err(error) => tracing::error!(screen = %screen.key, %error, "ptah: the global search failed"),
            }
        }
    }
    Ok(Json(json!({ "data": groups })))
}

async fn group(key: &str, page: &str, term: &str, request: &Request) -> laravel::Result<Option<Value>> {
    let mut crud = Runtime::new(key, request, false).await?;
    let hits = crud.search_hits(term, LIMIT).await?;
    let items: Vec<Value> = hits
        .into_iter()
        .map(|(id, title, detail)| {
            let url = format!("{page}?f[id]={}", crate::config::scalar_text(&id));
            json!({ "id": id, "title": title, "detail": detail, "url": url })
        })
        .collect();
    Ok((!items.is_empty()).then(|| json!({ "screen": key, "title": crud.cfg.title, "url": page, "items": items })))
}

/// O texto de uma celula, sem as marcas.
pub(crate) fn cell_text(html: &str) -> String {
    // Negrito, italico e sublinhado podem estar no meio de uma palavra.
    let html = ["strong", "em", "u"].iter().fold(html.to_owned(), |text, tag| text.replace(&format!("<{tag}>"), "").replace(&format!("</{tag}>"), ""));
    let mut plain = String::with_capacity(html.len());
    let mut inside = false;
    for ch in html.chars() {
        match ch {
            '<' => {
                inside = true;
                plain.push(' ');
            }
            '>' if inside => inside = false,
            _ if inside => {}
            _ => plain.push(ch),
        }
    }
    let plain = plain.replace("&nbsp;", " ").replace("&quot;", "\"").replace("&#039;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
    plain.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect()
}

#[cfg(test)]
mod tests {
    use super::cell_text;

    #[test]
    fn o_texto_da_celula() {
        assert_eq!(cell_text("<span class=\"x\">Porca &lt;M8&gt; &amp;amp;</span><b>2</b>\n "), "Porca <M8> &amp; 2");
        assert_eq!(cell_text(&"é".repeat(200)).chars().count(), 120);
        assert_eq!(cell_text("<img src=\"a\">"), "");
    }
}
