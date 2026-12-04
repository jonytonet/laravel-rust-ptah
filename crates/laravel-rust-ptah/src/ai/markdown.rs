//! A resposta do assistente em HTML (o `ChatMarkdown` do PHP).
//!
//! O texto veio de um modelo remoto, influenciado pelo que a pessoa digitou e pelo que uma
//! ferramenta devolveu: e nao confiavel. Por isso:
//!
//! 1. HTML cru e ESCAPADO, nao executado (nem removido: a pessoa ve o que o modelo disse);
//! 2. links e imagens `javascript:`, `data:` e `vbscript:` sao recusados — o escape do HTML nao
//!    fecha isso, o esquema mora dentro do valor do atributo;
//! 3. uma quebra de linha simples vira `<br />` (o `soft_break` do PHP, o antigo `nl2br`).
//!
//! A bolha da pessoa NAO passa por aqui: o que ela digitou nunca vira HTML.

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, TagEnd, html};

/// O HTML de `text` (vazio para um texto so de espacos).
pub fn render(text: &str) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    // Quantos links/imagens inseguros estao abertos: os eventos de fechamento deles tambem somem.
    let mut dropped: Vec<bool> = Vec::new();
    let events = Parser::new_ext(text, options).filter_map(|event| match event {
        // HTML cru vira texto (o renderizador escapa).
        Event::Html(raw) | Event::InlineHtml(raw) => Some(Event::Text(raw)),
        Event::SoftBreak => Some(Event::HardBreak),
        Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
            let unsafe_link = unsafe_url(&dest_url);
            dropped.push(unsafe_link);
            (!unsafe_link).then_some(Event::Start(Tag::Link { link_type, dest_url, title, id }))
        }
        Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
            let unsafe_link = unsafe_url(&dest_url);
            dropped.push(unsafe_link);
            (!unsafe_link).then_some(Event::Start(Tag::Image { link_type, dest_url, title, id }))
        }
        Event::End(TagEnd::Link) => (!dropped.pop().unwrap_or(false)).then_some(Event::End(TagEnd::Link)),
        Event::End(TagEnd::Image) => (!dropped.pop().unwrap_or(false)).then_some(Event::End(TagEnd::Image)),
        other => Some(other),
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}

/// `javascript:`, `data:` e `vbscript:` (sem caixa, com espacos e controles antes ignorados, como
/// o navegador faz).
fn unsafe_url(url: &CowStr<'_>) -> bool {
    let cleaned: String = url.chars().filter(|c| !c.is_whitespace() && !c.is_control()).collect::<String>().to_ascii_lowercase();
    ["javascript:", "data:", "vbscript:"].iter().any(|scheme| cleaned.starts_with(scheme))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_com_html_escapado_e_links_inseguros_recusados() {
        // ChatMarkdownTest
        assert_eq!(render("   "), "");
        let table = render("| Cliente | Total |\n|---|---|\n| Ana | 10 |");
        assert!(table.contains("<table>") && table.contains("<th>Cliente</th>") && table.contains("<td>Ana</td>"), "{table}");
        let html = render("oi <script>alert(1)</script> **negrito**");
        assert!(html.contains("&lt;script&gt;") && !html.contains("<script>") && html.contains("<strong>negrito</strong>"), "{html}");
        let block = render("<div onclick=\"x()\">a</div>");
        assert!(!block.contains("<div") && block.contains("&lt;div"), "{block}");
        let js = render("[clique](javascript:alert(1)) e [ok](https://ptah.dev)");
        assert!(!js.contains("javascript:") && js.contains("clique") && js.contains("href=\"https://ptah.dev\""), "{js}");
        assert!(!render("[x]( JaVaScRiPt:alert(1))").contains("href"));
        assert!(!render("![img](data:image/svg+xml;base64,AAAA)").contains("<img"));
        assert!(!render("[v](vbscript:msgbox)").contains("href"));
        // Uma quebra simples e um <br /> (o nl2br de antes).
        assert!(render("linha 1\nlinha 2").contains("linha 1<br />"), "{}", render("linha 1\nlinha 2"));
        // Cerca de codigo sem fechar (o meio de um streaming) nao quebra.
        assert!(render("```rust\nfn x() {").contains("<code"));
    }
}
