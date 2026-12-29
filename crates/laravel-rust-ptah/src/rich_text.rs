//! O texto formatado de uma coluna `colsTipo: richtext` (o `RichText` do PHP 1.73.0).
//!
//! `clean` nao filtra o HTML que recebe: escreve outro. O texto sai escapado e so as tags da lista
//! saem, sem os atributos com que vieram. Nada fora da lista passa, seja qual for o truque da
//! origem. Os portes em PHP e Go seguem os mesmos passos.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::config::ScreenConfig;

const MAX_DEPTH: usize = 100;
const EXCERPT: usize = 120;
const SPACE: [char; 5] = [' ', '\t', '\n', '\r', '\x0C'];

/// Estas saem com o que tem dentro.
const DROPPED: [&str; 14] =
    ["script", "style", "template", "iframe", "noscript", "object", "svg", "math", "title", "textarea", "select", "xmp", "noembed", "noframes"];

const BLOCKS: [&str; 7] = ["p", "h2", "h3", "ul", "ol", "li", "blockquote"];

#[allow(clippy::unwrap_used)]
static ENTITY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"&(?:(#[0-9]{1,7}|#[xX][0-9a-fA-F]{1,6}|[A-Za-z][A-Za-z0-9]{1,31});)?").unwrap());
#[allow(clippy::unwrap_used)]
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:https?://|mailto:|tel:|/|#)").unwrap());
#[allow(clippy::unwrap_used)]
static BREAKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<(?:br|/?(?:p|h2|h3|ul|ol|li|blockquote))>").unwrap());
#[allow(clippy::unwrap_used)]
static ANY_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").unwrap());

/// O que entra e o que sai.
fn tag_for(name: &str) -> Option<&'static str> {
    Some(match name {
        "p" | "div" => "p",
        "br" => "br",
        "strong" | "b" => "strong",
        "em" | "i" => "em",
        "u" => "u",
        "s" | "strike" | "del" => "s",
        "h1" | "h2" => "h2",
        "h3" | "h4" | "h5" | "h6" => "h3",
        "ul" => "ul",
        "ol" => "ol",
        "li" => "li",
        "blockquote" => "blockquote",
        "a" => "a",
        _ => return None,
    })
}

fn close_to(out: &mut String, stack: &mut Vec<&'static str>, tag: &str) {
    while let Some(open) = stack.pop() {
        out.push_str("</");
        out.push_str(open);
        out.push('>');
        if open == tag {
            return;
        }
    }
}

/// O mesmo texto so com as tags permitidas; vazio quando nao ha texto nele.
pub(crate) fn clean(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut stack: Vec<&'static str> = Vec::new();
    let mut closes = true;
    let mut i = 0;
    while i < html.len() {
        let here = &html[i..];
        if !here.starts_with('<') {
            let next = here.find('<').unwrap_or(here.len());
            out.push_str(&escape(&here[..next]));
            i += next;
            continue;
        }
        if here.starts_with("<!--") {
            let Some(end) = here[4..].find("-->") else { break };
            i += end + 7;
            continue;
        }
        let closing = here[1..].starts_with('/');
        let start = i + 1 + usize::from(closing);
        let first = html[start..].chars().next().unwrap_or(' ');
        let is_tag = first.is_ascii_alphabetic();
        let mut end = None;
        if is_tag || first == '!' || first == '?' {
            if closes {
                end = tag_end(html, start);
            }
            closes = end.is_some();
        }
        let Some(end) = end else {
            out.push_str("&lt;");
            i += 1;
            continue;
        };
        i = end + 1;
        if !is_tag {
            continue;
        }

        let inside = &html[start..end];
        let size = inside.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(inside.len());
        let name = inside[..size].to_ascii_lowercase();
        if DROPPED.contains(&name.as_str()) {
            if !closing {
                i = closes_at(html, i, &name);
            }
            continue;
        }
        let Some(mut tag) = tag_for(&name) else { continue };
        if closing {
            if stack.contains(&tag) {
                close_to(&mut out, &mut stack, tag);
            }
            continue;
        }
        if tag == "br" {
            out.push_str("<br>");
            continue;
        }
        if stack.len() >= MAX_DEPTH {
            continue;
        }

        let mut attributes = String::new();
        if tag == "a" {
            let Some(href) = href(&inside[size..]) else { continue };
            attributes = format!(r#" href="{href}" target="_blank" rel="noopener noreferrer""#);
            if stack.contains(&"a") {
                close_to(&mut out, &mut stack, "a");
            }
        } else if tag == "li" && !stack.contains(&"ul") && !stack.contains(&"ol") {
            tag = "p";
        }
        if BLOCKS.contains(&tag) {
            // Um bloco encerra o paragrafo anterior, e um item encerra o item anterior.
            for open in stack.clone().into_iter().rev() {
                if tag == "li" && open == "li" {
                    close_to(&mut out, &mut stack, open);
                    break;
                }
                if matches!(open, "p" | "h2" | "h3") {
                    close_to(&mut out, &mut stack, open);
                    if tag != "li" {
                        break;
                    }
                } else if BLOCKS.contains(&open) {
                    break;
                }
            }
        }
        stack.push(tag);
        out.push('<');
        out.push_str(tag);
        out.push_str(&attributes);
        out.push('>');
    }
    close_to(&mut out, &mut stack, "");
    if plain(&out).is_empty() { String::new() } else { out }
}

/// O texto numa linha, sem tag nenhuma: o que a celula, a exportacao e o historico mostram.
pub(crate) fn text(html: &str) -> String {
    plain(&clean(html))
}

/// O comeco do texto, para uma celula.
pub(crate) fn excerpt(html: &str) -> String {
    let text = text(html);
    if text.chars().count() <= EXCERPT {
        return text;
    }
    let start: String = text.chars().take(EXCERPT).collect();
    format!("{}…", start.trim_end())
}

fn plain(clean: &str) -> String {
    let text = BREAKS.replace_all(clean, " ");
    let text = ANY_TAG.replace_all(&text, "");
    let text = ENTITY.replace_all(&text, |found: &regex::Captures<'_>| found.get(1).and_then(|name| entity(name.as_str())).map_or_else(|| found[0].to_owned(), String::from));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Onde a tag termina: um `>` entre aspas nao a termina, salvo quando as aspas nunca fecham.
fn tag_end(html: &str, from: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b'>' => return Some(i),
            quote @ (b'"' | b'\'') => match html[i + 1..].find(quote as char) {
                Some(n) => i += n + 1,
                None => break,
            },
            _ => {}
        }
        i += 1;
    }
    html[from..].find('>').map(|n| from + n)
}

/// Onde comeca a tag que fecha `name`, ou o fim do texto.
fn closes_at(html: &str, from: usize, name: &str) -> usize {
    let mut i = from;
    while let Some(n) = html[i..].find("</") {
        i += n;
        if html.as_bytes().get(i + 2..i + 2 + name.len()).is_some_and(|found| found.eq_ignore_ascii_case(name.as_bytes())) {
            return i;
        }
        i += 2;
    }
    html.len()
}

/// O endereco escapado de um link; `None` quando nao e um que este texto possa ter.
fn href(attributes: &str) -> Option<String> {
    let blank = |c: char| SPACE.contains(&c);
    let mut rest = attributes;
    loop {
        rest = rest.trim_start_matches(|c| blank(c) || c == '/');
        let first = rest.chars().next()?;
        let size = rest.find(|c| blank(c) || c == '/' || c == '=').unwrap_or(rest.len()).max(first.len_utf8());
        let name = rest[..size].to_ascii_lowercase();
        rest = &rest[size..];
        let Some(value) = rest.trim_start_matches(blank).strip_prefix('=') else { continue };
        let value = value.trim_start_matches(blank);
        let found;
        if let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            (found, rest) = value[1..].split_once(quote).unwrap_or((&value[1..], ""));
        } else {
            (found, rest) = value.split_at(value.find(blank).unwrap_or(value.len()));
        }
        if name != "href" {
            continue;
        }
        let found: String = found.chars().filter(|c| !c.is_ascii_control()).collect();
        let found = found.trim_matches(' ');
        return ADDRESS.is_match(found).then(|| escape(found).replace('"', "&quot;"));
    }
}

/// Escapa um texto e mantem as entidades que ele ja tem.
fn escape(text: &str) -> String {
    let text: String = text.chars().filter(|c| !c.is_ascii_control() || matches!(c, '\t' | '\n' | '\r')).collect();
    let text = ENTITY.replace_all(&text, |found: &regex::Captures<'_>| if &found[0] == "&" { "&amp;".to_owned() } else { found[0].to_owned() });
    text.replace('<', "&lt;").replace('>', "&gt;")
}

/// O caractere de uma entidade: as do Latin-1 e a pontuacao que os editores de texto gravam.
fn entity(name: &str) -> Option<char> {
    /// U+00A0 a U+00FF, na ordem.
    const LATIN: &str = "nbsp iexcl cent pound curren yen brvbar sect uml copy ordf laquo not shy reg macr deg plusmn sup2 sup3 acute micro para middot cedil sup1 ordm raquo frac14 frac12 frac34 iquest \
        Agrave Aacute Acirc Atilde Auml Aring AElig Ccedil Egrave Eacute Ecirc Euml Igrave Iacute Icirc Iuml ETH Ntilde Ograve Oacute Ocirc Otilde Ouml times Oslash Ugrave Uacute Ucirc Uuml Yacute THORN szlig \
        agrave aacute acirc atilde auml aring aelig ccedil egrave eacute ecirc euml igrave iacute icirc iuml eth ntilde ograve oacute ocirc otilde ouml divide oslash ugrave uacute ucirc uuml yacute thorn yuml";
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
        };
        return code.ok().filter(|c| *c != 0).and_then(char::from_u32);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "ndash" => '–',
        "mdash" => '—',
        "lsquo" => '‘',
        "rsquo" => '’',
        "sbquo" => '‚',
        "ldquo" => '“',
        "rdquo" => '”',
        "bdquo" => '„',
        "bull" => '•',
        "hellip" => '…',
        "euro" => '€',
        "trade" => '™',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "minus" => '−',
        "larr" => '←',
        "rarr" => '→',
        "le" => '≤',
        "ge" => '≥',
        "ne" => '≠',
        _ => {
            let at = LATIN.split_whitespace().position(|known| known == name)?;
            char::from_u32(0xA0 + u32::try_from(at).ok()?)?
        }
    })
}

/// Escreve de novo os textos formatados de um formulario: ao abrir, porque outra pessoa ou uma
/// importacao gravou o registro, e ao gravar, porque o navegador escreveu o campo.
pub(crate) fn clean_fields(cfg: &ScreenConfig, data: &mut Map<String, Value>) {
    for c in cfg.form().filter(|c| c.kind == "richtext") {
        if let Some(Value::String(text)) = data.get_mut(&c.field) {
            *text = clean(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{clean, excerpt, text};

    /// Os mesmos pares rodam nos portes em PHP e Go.
    #[test]
    fn so_as_tags_permitidas_passam() {
        let a = r#"target="_blank" rel="noopener noreferrer""#;
        let link = |href: &str, body: &str| format!(r#"<a href="{href}" {a}>{body}</a>"#);
        let cases: Vec<(&str, String)> = vec![
            ("<div>a <b>b</b> <i>c</i></div>", "<p>a <strong>b</strong> <em>c</em></p>".into()),
            (r#"<p class="x" onclick='go(">")' style=color:red>a</p>"#, "<p>a</p>".into()),
            (r#"a<script>alert("</p>")</script >b<SCRIPT>x"#, "ab".into()),
            ("<img src=x onerror=alert(1)>a<svg onload=alert(1)><b>x</b></svg>", "a".into()),
            ("a<!-- <b> -->b<!--", "ab".into()),
            ("1 < 2 & 3 > 2 <b", "1 &lt; 2 &amp; 3 &gt; 2 &lt;b".into()),
            ("&lt;b&gt; &amp;amp; &#60;i&#62; &x", "&lt;b&gt; &amp;amp; &#60;i&#62; &amp;x".into()),
            ("<ul><li>a<li><b>b</ul>c</i>", "<ul><li>a</li><li><strong>b</strong></li></ul>c".into()),
            ("<li>a</li>", "<p>a</p>".into()),
            ("<p>a<p>b<h1>c</h1>", "<p>a</p><p>b</p><h2>c</h2>".into()),
            ("<b>a<i>b</b>c</i>", "<strong>a<em>b</em></strong>c".into()),
            (r#"<a data-href="/no" HREF = "https://x.io/?a=1&b=2" onclick=go()>x</a>"#, link("https://x.io/?a=1&amp;b=2", "x")),
            ("<a href=/x>x</a>", link("/x", "x")),
            (r#"<a href="javascript:alert(1)">x</a>"#, "x".into()),
            ("<a href=\"java&#115;cript:alert(1)\">x</a><a href=\" java\tscript:alert(1)\">y</a>", "xy".into()),
            (r#"<a href='/"><script>x'>x</a>"#, link("/&quot;&gt;&lt;script&gt;x", "x")),
            (r#"<a href="/a">a<a href="/b">b"#, link("/a", "a") + &link("/b", "b")),
            (r#"<p title="a>b"#, "<p>b</p>".into()),
            ("<p><br></p><p>&nbsp;</p>", String::new()),
        ];
        for (from, to) in cases {
            assert_eq!(clean(from), to, "{from}");
            assert_eq!(clean(&to), to, "limpar duas vezes nao muda nada");
        }
        assert_eq!(text("<h2>Ol&aacute;, voc&ecirc;</h2><ul><li>a</li><li><b>b</b></li></ul>1 &lt; 2"), "Olá, você a b 1 < 2");
        assert_eq!(text("&nbsp;&yuml;&Agrave;&times;&#233;&hellip;"), "ÿÀ×é…");
        assert_eq!(excerpt(&"á".repeat(130)), "á".repeat(120) + "…");
        assert_eq!(clean("é<ç>ã<p é>ó"), "é&lt;ç&gt;ã<p>ó</p>");
    }
}
