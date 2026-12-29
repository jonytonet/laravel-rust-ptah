//! O `html` de cada celula, o estilo da linha, as acoes de linha e o link da
//! linha: o HasCrudRenderers do ptah PHP, com a mesma marcacao (as classes do
//! Tailwind que o @ptah-ui/kit pinta) e tudo o que vem do registro escapado.
//!
//! Renderers: badge, pill, boolean, money (moeda, casas, centavos), date,
//! datetime, link (SafeUrl), image, truncate, number, progress, rating, color,
//! code, filesize, duration, qrcode; os `colsHelper` legados; `colsCellStyle`
//! (com `{{coluna}}`), `colsCellClass`, `colsCellIcon`; `contitionStyles`.
//! `colsMetodoCustom`: a funcao registrada com `PtahServiceProvider::cell_method` (o modulo `cell_method`).

use serde_json::{Map, Value, json};

use crate::config::{Col, ScreenConfig, ptah_bool, scalar_text};
use crate::lang::{self, Lang, t};
use crate::php;

/// O caminho de uma pagina do app, com a barra; None para qualquer outro endereco.
pub(crate) fn local_page(target: &str) -> Option<String> {
    let path = target.trim().trim_matches('/');
    let plain = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    path.split('/').all(plain).then(|| format!("/{path}"))
}

/// O texto de uma relacao como link para o registro dela; so o texto quando nao ha chave, nem
/// texto, ou quando a celula ja tem um link.
pub(crate) fn relation_link(html: String, page: &str, key: &Value) -> String {
    let key = match key {
        Value::String(_) | Value::Number(_) => scalar_text(key),
        _ => String::new(),
    };
    let plain = !key.is_empty() && key != "0" && key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    let mut inside = false;
    let empty = !html.chars().any(|ch| {
        match ch {
            '<' => inside = true,
            '>' => inside = false,
            _ => return !inside && !ch.is_whitespace(),
        }
        false
    });
    if !plain || empty || html.to_ascii_lowercase().contains("<a ") {
        return html;
    }
    format!(r#"<a href="{page}?f[id]={key}" class="ptah-rel-link" onclick="event.stopPropagation()">{html}</a>"#)
}

/// O `html` de uma celula. `value` ja e o valor mostrado (o da relacao, quando ha uma).
pub fn cell(col: &Col, value: &Value, row: &Map<String, Value>) -> String {
    // Nunca o hash guardado, digam o que disserem as outras chaves (1.48.0).
    if col.kind == "password" {
        return "••••••".into();
    }
    // colsMetodoCustom tem a prioridade maxima: a funcao que o app registrou com esse nome
    // (`PtahServiceProvider::cell_method`), escapada salvo `colsMetodoRaw`. Sem funcao, o valor.
    let method = col.text("colsMetodoCustom");
    if !method.is_empty() {
        return match crate::cell_method::call(&method, row) {
            Some(text) if col.get("colsMetodoRaw").is_some_and(php_truthy) => text,
            Some(text) => escape(&text),
            None => escape(&php_string(value)),
        };
    }

    let renderer = col.renderer.as_deref().unwrap_or_default();
    let helper = col.text("colsHelper");
    // Um renderer que decide o proprio rotulo recebe o valor CRU (o mapa colsSelect depois).
    let owns_label = matches!(renderer, "boolean" | "badge" | "pill") || (renderer.is_empty() && helper == "yesOrNot");

    let mut shown = value.clone();
    if col.kind == "select" && !owns_label {
        if let Some(label) = select_label(col, value) {
            shown = Value::String(label);
        }
    }

    // A listagem mostra um texto formatado numa linha, so com negrito, italico e sublinhado
    // (1.74.0). Um renderer recebe o texto sem tag nenhuma.
    let mut inline = None;
    if col.kind == "richtext" && let Value::String(html) = &shown {
        if renderer.is_empty() && helper.is_empty() {
            inline = Some(crate::rich_text::inline(html, col.get("_wholeText").is_some()));
        }
        shown = Value::String(crate::rich_text::text(html));
    }

    if crate::repeater::is(col) {
        let text = crate::repeater::text(col, value);
        shown = Value::String(if col.get("_wholeText").is_some() { text } else { crate::repeater::excerpt(&text) });
    }

    let links = crate::links::is(col);
    if links {
        shown = Value::String(crate::links::text(value));
    }

    let formatted = inline.as_ref().is_some_and(|text| text.contains('<'));
    let rendered = if links && renderer.is_empty() && helper.is_empty() {
        crate::links::html(value, col.get("_wholeText").is_some())
    } else {
        inline.unwrap_or_else(|| apply(col, &shown, row, &helper))
    };

    let icon = col.text("colsCellIcon");
    let icon = if icon.is_empty() { String::new() } else { format!("<span class=\"{} mr-1\"></span>", escape(&icon_class(&icon))) };
    let style = col.text("colsCellStyle");
    let style = match (!style.is_empty()).then(|| style_template(&style, row)).flatten() {
        Some(resolved) if !resolved.is_empty() => format!(" style=\"{}\"", escape(&resolved)),
        _ => String::new(),
    };
    let class = col.text("colsCellClass");
    let class = if class.is_empty() { String::new() } else { format!(" {}", escape(&class)) };

    if !icon.is_empty() || !style.is_empty() || !class.is_empty() {
        // Dentro de uma caixa flex cada tag seria um item, sem os espacos entre elas.
        let rendered = if formatted { format!("<span>{rendered}</span>") } else { rendered };
        return format!("<span{style} class=\"inline-flex items-center{class}\">{icon}{rendered}</span>");
    }
    rendered
}

fn apply(col: &Col, value: &Value, row: &Map<String, Value>, helper: &str) -> String {
    let mut renderer = col.renderer.clone().unwrap_or_default();
    if renderer.is_empty() && !helper.is_empty() {
        renderer = match helper {
            "dateFormat" => "date",
            "dateTimeFormat" => "datetime",
            "currencyFormat" => "money",
            "yesOrNot" => "boolean",
            "flagChannel" => return flag_channel(value),
            _ => "",
        }
        .into();
    }
    match renderer.as_str() {
        "" => escape(&crate::plugin::shown(col, php_string(value))),
        "badge" => badge(col, value, "rounded-md px-2 py-0.5 text-xs font-medium"),
        "pill" => badge(col, value, "rounded-full px-2.5 py-0.5 text-xs font-semibold"),
        "boolean" => boolean(col, value),
        "money" => money_value(col, value),
        "date" => date(value, &col.text("colsRendererFormat"), "d/m/Y"),
        "datetime" => date(value, &col.text("colsRendererFormat"), "d/m/Y H:i"),
        "link" => link(col, value, row),
        "image" => image(col, value),
        "truncate" => truncate(col, value),
        "number" => number(col, value),
        "progress" => progress(col, value),
        "rating" => rating(col, value),
        "color" => color(value),
        "code" => code(value),
        "filesize" => filesize(value),
        "duration" => duration(col, value),
        "qrcode" => qrcode(col, value),
        _ => escape(&crate::plugin::shown(col, php_string(value))),
    }
}

// ── Renderers ───────────────────────────────────────────────────────────────

/// O rotulo `colsSelect` de um valor (o mapa e `{rotulo: valor}`).
fn select_label(col: &Col, value: &Value) -> Option<String> {
    let wanted = php_string(value);
    col.options.as_ref()?.iter().find(|(_, v)| *v == wanted).map(|(label, _)| label.clone())
}

fn badge(col: &Col, value: &Value, shape: &str) -> String {
    let text = select_label(col, value).unwrap_or_else(|| php_string(value));
    let Some(entry) = badge_entry(col, value) else {
        return format!("<span class=\"inline-flex items-center {shape} {}\">{}</span>", badge_colors("gray"), escape(&text));
    };
    let label = escape(&entry.get("label").map(scalar_text).unwrap_or(text));
    let color = entry.get("color").map(scalar_text).filter(|c| !c.is_empty()).unwrap_or_else(|| "gray".into());
    let icon = entry.get("icon").map(scalar_text).filter(|i| !i.is_empty());
    let icon = icon.map_or(String::new(), |i| format!("<span class=\"{} mr-1 text-[10px]\"></span>", escape(&i)));
    if color.starts_with('#') && is_css_color(&color) {
        let hex = escape(&color);
        return format!(
            "<span class=\"inline-flex items-center {shape} pc-hexbadge\" style=\"--pb:{hex}\">{icon}{label}</span>"
        );
    }
    format!("<span class=\"inline-flex items-center {shape} {}\">{icon}{label}</span>", badge_colors(&color))
}

/// A entrada de `colsRendererBadges` do valor: pelo valor cru, depois pelo rotulo do select.
fn badge_entry<'a>(col: &'a Col, value: &Value) -> Option<&'a Map<String, Value>> {
    let badges = col.get("colsRendererBadges")?.as_array()?;
    let mut candidates = vec![php_string(value).to_lowercase()];
    if let Some(label) = select_label(col, value) {
        candidates.push(label.to_lowercase());
    }
    candidates.iter().find_map(|candidate| {
        badges.iter().filter_map(Value::as_object).find(|b| b.get("value").map(scalar_text).unwrap_or_default().to_lowercase() == *candidate)
    })
}

pub fn badge_colors(color: &str) -> &'static str {
    match color.to_lowercase().as_str() {
        "green" | "success" => "bg-green-50 text-green-700 ring-1 ring-inset ring-green-600/20",
        "yellow" | "warning" => "bg-yellow-50 text-yellow-800 ring-1 ring-inset ring-yellow-600/20",
        "red" | "danger" => "bg-red-50 text-red-700 ring-1 ring-inset ring-red-600/10",
        "blue" | "info" => "bg-blue-50 text-blue-700 ring-1 ring-inset ring-blue-700/10",
        "indigo" | "primary" => "bg-indigo-50 text-indigo-700 ring-1 ring-inset ring-indigo-700/10",
        "purple" => "bg-purple-50 text-purple-700 ring-1 ring-inset ring-purple-700/10",
        "pink" => "bg-pink-50 text-pink-700 ring-1 ring-inset ring-pink-700/10",
        _ => "bg-gray-50 text-gray-600 ring-1 ring-inset ring-gray-500/10",
    }
}

fn boolean(col: &Col, value: &Value) -> String {
    // O in_array estrito do PHP: 1, '1', 'S', 's', 'true', true, 'Y', 'y'.
    let yes = match value {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64() == Some(1),
        Value::String(s) => matches!(s.as_str(), "1" | "S" | "s" | "true" | "Y" | "y"),
        _ => false,
    };
    let (key, custom, color) =
        if yes { ("bool_yes", "colsRendererBoolTrue", "green") } else { ("bool_no", "colsRendererBoolFalse", "gray") };
    let label = col.get(custom).map(scalar_text).unwrap_or_else(|| t(key).to_owned());
    format!("<span class=\"inline-flex items-center rounded-md px-2 py-0.5 text-xs font-medium {}\">{}</span>", badge_colors(color), escape(&label))
}

fn money_value(col: &Col, value: &Value) -> String {
    if value.is_null() || php_string(value).is_empty() {
        return String::new();
    }
    money(col, php::float_of(value))
}

/// `renderMoney`: a moeda (`colsRendererCurrency` BRL/USD/EUR), as casas e os centavos.
pub fn money(col: &Col, value: f64) -> String {
    let decimals = usize::try_from(col.get("colsRendererDecimals").map(php::float_of).unwrap_or(2.0) as i64).unwrap_or(2);
    let value = if col.flag("colsRendererCents") { value / 100.0 } else { value };
    match col.text("colsRendererCurrency").as_str() {
        "USD" => format!("$ {}", php::number_format(value, decimals, ".", ",")),
        "EUR" => format!("€ {}", php::number_format(value, decimals, ",", ".")),
        _ => format!("R$ {}", php::number_format(value, decimals, ",", ".")),
    }
}

fn date(value: &Value, format: &str, default: &str) -> String {
    if !php_truthy(value) {
        return String::new();
    }
    let raw = php_string(value);
    match php::parse_datetime(&raw) {
        Some(dt) => escape(&php::date_format(dt, if format.trim().is_empty() { default } else { format.trim() }, lang::current())),
        None => escape(&raw),
    }
}

fn link(col: &Col, value: &Value, row: &Map<String, Value>) -> String {
    let template = col.get("colsRendererLinkTemplate").map(scalar_text).unwrap_or_else(|| "#".into());
    let label_tpl = col.text("colsRendererLinkLabel");
    let label = if !label_tpl.is_empty() {
        placeholders(&label_tpl, value, row)
    } else if !col.text("colsMask").is_empty() {
        crate::mask::format(&col.text("colsMask"), &php_string(value))
    } else {
        php_string(value)
    };
    let new_tab = if col.get("colsRendererLinkNewTab").is_some_and(php_truthy) { " target=\"_blank\" rel=\"noopener noreferrer\"" } else { "" };
    let url = safe_url_or(&placeholders(&template, value, row), "#");
    format!("<a href=\"{}\"{new_tab} class=\"text-indigo-600 hover:text-indigo-800 hover:underline font-medium\">{}</a>", escape(&url), escape(&label))
}

/// `%value%` e `%coluna%` da linha, crus (nunca um atributo escondido).
fn placeholders(template: &str, value: &Value, row: &Map<String, Value>) -> String {
    let mut out = template.replace("%value%", &scalar_text(value));
    for (key, v) in row {
        if crate::config::HIDDEN.contains(&key.as_str()) {
            continue;
        }
        out = out.replace(&format!("%{key}%"), &scalar_text(v));
    }
    out
}

fn image(col: &Col, value: &Value) -> String {
    if !php_truthy(value) {
        return String::new();
    }
    let width = col.get("colsRendererImageWidth").map_or(40, |v| php::float_of(v) as i64);
    let height = col.get("colsRendererImageHeight").map_or(width, |v| php::float_of(v) as i64);
    let src = upload_url(&php_string(value));
    format!("<img src=\"{}\" width=\"{width}\" height=\"{height}\" class=\"rounded object-cover inline-block\" loading=\"lazy\" />", escape(&src))
}

/// `UploadDisk::url` sem disco configurado: uma URL absoluta como esta, senao `/storage/<caminho>`.
pub fn upload_url(value: &str) -> String {
    if value.is_empty() || value.starts_with("http://") || value.starts_with("https://") || value.starts_with("data:") || value.starts_with('/') {
        return value.to_owned();
    }
    format!("/storage/{}", value.trim_start_matches('/'))
}

fn truncate(col: &Col, value: &Value) -> String {
    let text = php_string(value);
    if value.is_null() || text.is_empty() {
        return String::new();
    }
    let max = col.get("colsRendererMaxChars").map_or(50, |v| php::float_of(v) as usize);
    if text.chars().count() <= max {
        return escape(&text);
    }
    let cut: String = text.chars().take(max).collect();
    format!("<span title=\"{}\" class=\"cursor-help\">{}</span>", escape(&text), escape(&format!("{cut}…")))
}

fn number(col: &Col, value: &Value) -> String {
    if value.is_null() || php_string(value).is_empty() {
        return String::new();
    }
    let decimals = col.get("colsRendererDecimals").map_or(2, |v| php::float_of(v) as usize);
    let locale = col.get("colsRendererLocale").map(scalar_text).unwrap_or_else(|| "pt-BR".into());
    if locale == "pt-BR" {
        php::number_format(php::float_of(value), decimals, ",", ".")
    } else {
        php::number_format(php::float_of(value), decimals, ".", ",")
    }
}

fn progress(col: &Col, value: &Value) -> String {
    if value.is_null() || php_string(value).is_empty() {
        return String::new();
    }
    let max = col.get("colsRendererMax").map_or(100.0, php::float_of);
    let pct = if max > 0.0 { (php::float_of(value) * 100.0 / max).round().min(100.0) } else { 0.0 };
    let pct = php::float_text(pct);
    let bar = match col.text("colsRendererColor").as_str() {
        "green" => "bg-green-500",
        "red" => "bg-red-500",
        "yellow" => "bg-yellow-500",
        "purple" => "bg-purple-500",
        "indigo" => "bg-indigo-500",
        _ => "bg-blue-600",
    };
    format!(
        "<div class=\"flex items-center gap-2\"><div class=\"flex-1 h-2 bg-gray-200 rounded-full overflow-hidden\"><div class=\"{bar} h-full rounded-full\" style=\"width:{pct}%\"></div></div><span class=\"text-xs text-gray-600 tabular-nums w-9 text-right\">{pct}%</span></div>"
    )
}

const STAR: &str = "M9.049 2.927c.3-.921 1.603-.921 1.902 0l1.07 3.292a1 1 0 00.95.69h3.462c.969 0 1.371 1.24.588 1.81l-2.8 2.034a1 1 0 00-.364 1.118l1.07 3.292c.3.921-.755 1.688-1.54 1.118l-2.8-2.034a1 1 0 00-1.175 0l-2.8 2.034c-.784.57-1.838-.197-1.539-1.118l1.07-3.292a1 1 0 00-.364-1.118L2.98 8.72c-.783-.57-.38-1.81.588-1.81h3.461a1 1 0 00.951-.69l1.07-3.292z";
const HALF_STAR: &str = "M9.049 2.927c.3-.921 1.603-.921 1.902 0l1.07 3.292a1 1 0 00.95.69h3.462c.969 0 1.371 1.24.588 1.81l-2.8 2.034a1 1 0 00-.364 1.118l1.07 3.292c.3.921-.755 1.688-1.54 1.118l-2.8-2.034a1 1 0 00-1.175 0L6.6 15.207c-.784.57-1.838-.197-1.539-1.118l1.07-3.292a1 1 0 00-.364-1.118L2.98 8.72c-.783-.57-.38-1.81.588-1.81h3.461a1 1 0 00.951-.69l1.07-3.292z";

fn rating(col: &Col, value: &Value) -> String {
    if value.is_null() || php_string(value).is_empty() {
        return String::new();
    }
    let max = col.get("colsRendererMax").map_or(5, |v| php::float_of(v) as i64);
    let score = php::float_of(value);
    let mut html = format!("<span class=\"inline-flex items-center gap-0.5\" aria-label=\"{} of {max}\">", escape(&php::float_text(score)));
    for i in 1..=max {
        let i = i as f64;
        if score >= i {
            html.push_str(&format!("<svg class=\"w-4 h-4 text-yellow-400\" fill=\"currentColor\" viewBox=\"0 0 20 20\"><path d=\"{STAR}\"/></svg>"));
        } else if score >= i - 0.5 {
            html.push_str(&format!(
                "<svg class=\"w-4 h-4 text-yellow-400\" fill=\"currentColor\" viewBox=\"0 0 20 20\"><path d=\"{HALF_STAR}\" clip-path=\"inset(0 50% 0 0)\"/></svg>"
            ));
        } else {
            html.push_str(&format!("<svg class=\"w-4 h-4 text-gray-300\" fill=\"currentColor\" viewBox=\"0 0 20 20\"><path d=\"{STAR}\"/></svg>"));
        }
    }
    html + "</span>"
}

fn color(value: &Value) -> String {
    if !php_truthy(value) {
        return String::new();
    }
    let raw = php_string(value);
    let hex = escape(&raw);
    // So uma cor entra no style; o resto sai so como texto (1.41.9).
    if !is_css_color(&raw) {
        return format!("<code class=\"text-xs font-mono text-gray-700\">{hex}</code>");
    }
    format!(
        "<span class=\"inline-flex items-center gap-1.5\"><span class=\"inline-block rounded border border-gray-300\" style=\"width:16px;height:16px;background:{hex};flex-shrink:0\"></span><code class=\"text-xs font-mono text-gray-700\">{hex}</code></span>"
    )
}

fn code(value: &Value) -> String {
    let text = php_string(value);
    if value.is_null() || text.is_empty() {
        return String::new();
    }
    format!("<code class=\"text-xs font-mono bg-gray-100 text-gray-800 px-1.5 py-0.5 rounded border border-gray-200\">{}</code>", escape(&text))
}

fn filesize(value: &Value) -> String {
    if value.is_null() || php_string(value).is_empty() {
        return String::new();
    }
    let bytes = php::float_of(value);
    if bytes < 1024.0 {
        format!("{} B", php::number_format(bytes, 0, ",", "."))
    } else if bytes < 1_048_576.0 {
        format!("{} KB", php::number_format(bytes / 1024.0, 1, ",", "."))
    } else if bytes < 1_073_741_824.0 {
        format!("{} MB", php::number_format(bytes / 1_048_576.0, 1, ",", "."))
    } else {
        format!("{} GB", php::number_format(bytes / 1_073_741_824.0, 2, ",", "."))
    }
}

fn duration(col: &Col, value: &Value) -> String {
    if value.is_null() || php_string(value).is_empty() {
        return String::new();
    }
    let unit = col.get("colsRendererDurationUnit").map(scalar_text).unwrap_or_else(|| "minutes".into());
    let n = php::float_of(value) as i64;
    let seconds = if unit == "seconds" { n } else { n * 60 };
    let (h, m, s) = (seconds / 3600, (seconds % 3600) / 60, seconds % 60);
    if h > 0 && unit != "seconds" {
        return format!("{h}h {m}min");
    }
    if h > 0 {
        return format!("{h}h {m}min {s}s");
    }
    if m > 0 {
        return format!("{m}min{}", if s > 0 { format!(" {s}s") } else { String::new() });
    }
    format!("{s}s")
}

fn qrcode(col: &Col, value: &Value) -> String {
    if !php_truthy(value) {
        return String::new();
    }
    let size = col.get("colsRendererQrSize").map_or(64, |v| php::float_of(v) as i64);
    let escaped = escape(&php_string(value));
    format!(
        "<span x-data x-init=\"$nextTick(() => {{ if(window.QRCode) new QRCode($el.querySelector('div'), {{text: $el.dataset.qr, width:{size}, height:{size}, colorDark:'#1a1a1a', colorLight:'#fff'}}); }})\" data-qr=\"{escaped}\"><div title=\"{escaped}\"></div></span>"
    )
}

fn flag_channel(value: &Value) -> String {
    match php_string(value).to_uppercase().as_str() {
        "G" => format!("<span class=\"badge\" style=\"background:#28a745\">{}</span>", t("flag_green")),
        "Y" => format!("<span class=\"badge\" style=\"background:#ffc107;color:#000\">{}</span>", t("flag_yellow")),
        "R" => format!("<span class=\"badge\" style=\"background:#dc3545\">{}</span>", t("flag_red")),
        _ => escape(&php_string(value)),
    }
}

// ── Linha: estilo, acoes, link ──────────────────────────────────────────────

/// `getRowStyle`: a primeira regra de `contitionStyles` (o nome com o erro e o contrato;
/// `conditionStyles` tambem vale) que casa, com os `{{coluna}}` resolvidos.
pub fn row_style(cfg: &ScreenConfig, row: &Map<String, Value>) -> Option<String> {
    let rules = cfg.key("contitionStyles").or_else(|| cfg.key("conditionStyles"))?.as_array()?;
    for rule in rules.iter().filter_map(Value::as_object) {
        let Some((field, condition, target, style)) = style_rule(rule) else { continue };
        let Some(row_value) = row.get(&field) else { continue };
        let matched = condition_matches(&condition, row_value, target.as_ref());
        if !matched {
            continue;
        }
        if let Some(resolved) = style_template(&style, row) {
            return (!resolved.is_empty()).then_some(resolved);
        }
    }
    None
}

/// A comparacao de uma condicao (`==`, `!=`, `>`, `<`, `>=`, `<=`, `*`, `in`, `not in`) ja
/// normalizada: texto para `==`/`!=`/`in`, numero para as demais. Outra condicao nunca casa.
fn condition_matches(condition: &str, row_value: &Value, target: Option<&Value>) -> bool {
    let left = php_string(row_value);
    let right = target.map(php_string).unwrap_or_default();
    match condition {
        "*" => true,
        "==" => loose_eq(&left, &right),
        "!=" => !loose_eq(&left, &right),
        ">" => php::float(&left) > php::float(&right),
        "<" => php::float(&left) < php::float(&right),
        ">=" => php::float(&left) >= php::float(&right),
        "<=" => php::float(&left) <= php::float(&right),
        "in" => in_list(target).contains(&left),
        "not in" => !in_list(target).contains(&left),
        _ => false,
    }
}

/// O `value` de `in`/`not in` como lista de textos: uma lista, ou um texto `"a,b"` separado por virgula.
fn in_list(target: Option<&Value>) -> Vec<String> {
    match target {
        Some(Value::Array(items)) => items.iter().map(php_string).collect(),
        Some(Value::String(text)) => text.split(',').map(|item| item.trim().to_owned()).collect(),
        Some(Value::Null) | None => Vec::new(),
        Some(other) => vec![php_string(other)],
    }
}

/// Os apelidos de condicao, como o `StyleRule` os normaliza (mais `not_in`/`nin` de `not in`).
fn condition_alias(condition: &str) -> &str {
    match condition {
        "eq" | "=" => "==",
        "ne" => "!=",
        "lt" => "<",
        "gt" => ">",
        "lte" => "<=",
        "gte" => ">=",
        "always" | "any" | "true" => "*",
        "not_in" | "nin" => "not in",
        other => other,
    }
}

/// `==` do PHP 8 entre dois textos: numericos comparam como numero.
fn loose_eq(a: &str, b: &str) -> bool {
    if php::is_numeric(a) && php::is_numeric(b) {
        return php::float(a) == php::float(b);
    }
    a == b
}

/// `StyleRule::normalize`: {field, condition, value, style}, com os nomes legados.
pub fn style_rule(rule: &Map<String, Value>) -> Option<(String, String, Option<Value>, String)> {
    let first = |keys: &[&str]| keys.iter().find_map(|k| rule.get(*k).filter(|v| php_truthy(v)).map(scalar_text));
    let field = first(&["field", "colsNomeFisico", "styleField"])?;
    let style = first(&["style", "colsCss"])?;
    let condition = ["condition", "colsOperator"].iter().find_map(|k| rule.get(*k)).map_or_else(|| "==".to_owned(), scalar_text);
    let condition = condition_alias(&condition).to_owned();
    if !["==", "!=", ">", "<", ">=", "<=", "*"].contains(&condition.as_str()) {
        return None;
    }
    let value = rule.get("value").or_else(|| rule.get("colsValue")).cloned();
    Some((field, condition, value, style))
}

/// `StyleTemplate::resolve`: `{{coluna}}` so vira uma cor hex ou uma palavra de 2 a 24
/// letras; qualquer outra coisa derruba o estilo inteiro (None).
pub fn style_template(style: &str, row: &Map<String, Value>) -> Option<String> {
    if !style.contains("{{") {
        return Some(style.to_owned());
    }
    let mut out = String::new();
    let mut rest = style;
    while let Some(start) = rest.find("{{") {
        let Some(end) = rest[start..].find("}}") else { break };
        let name = rest[start + 2..start + end].trim();
        let valid_name = !name.is_empty()
            && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid_name {
            out.push_str(&rest[..start + end + 2]);
            rest = &rest[start + end + 2..];
            continue;
        }
        let value = match row.get(name) {
            Some(Value::String(s)) => s.trim().to_owned(),
            Some(Value::Number(n)) if n.is_i64() => n.to_string(),
            _ => return None,
        };
        let hex = value.strip_prefix('#').is_some_and(|h| matches!(h.len(), 3 | 4 | 6 | 8) && h.chars().all(|c| c.is_ascii_hexdigit()));
        let keyword = (2..=24).contains(&value.len()) && value.chars().all(|c| c.is_ascii_alphabetic());
        if !(hex || keyword) {
            return None;
        }
        out.push_str(&rest[..start]);
        out.push_str(&value);
        rest = &rest[start + end + 2..];
    }
    out.push_str(rest);
    Some(out)
}

/// `actionVisibleWhen`: a acao aparece para esta linha? Chave ausente, nula, `""` ou lista vazia:
/// sempre. Uma lista de regras `{field, condition, value}` (todas precisam bater); um texto `@Nome`:
/// a funcao registrada (`PtahServiceProvider::action_visibility`). Falha fechada: campo ausente da
/// linha, condicao invalida, funcao nao registrada ou qualquer outro formato nega.
pub fn action_visible(action: &Map<String, Value>, row: &Map<String, Value>) -> bool {
    match action.get("actionVisibleWhen") {
        None | Some(Value::Null) => true,
        Some(Value::Array(rules)) => rules.iter().all(|rule| rule.as_object().is_some_and(|rule| visibility_rule(rule, row))),
        // Um objeto solto conta como uma lista de uma regra (como no PHP).
        Some(Value::Object(rule)) => visibility_rule(rule, row),
        Some(Value::String(text)) => {
            let text = text.trim();
            if text.is_empty() {
                true
            } else if text.starts_with('@') {
                crate::action_visibility::call(text, row)
            } else {
                false
            }
        }
        Some(_) => false,
    }
}

/// O campo e a condicao (ja normalizada) de uma regra de `actionVisibleWhen`; `None` quando a regra
/// nao tem campo ou a condicao e invalida.
fn visibility_parts(rule: &Map<String, Value>) -> Option<(String, String)> {
    let first = |keys: &[&str]| keys.iter().find_map(|k| rule.get(*k).filter(|v| php_truthy(v)).map(scalar_text));
    let field = first(&["field", "colsNomeFisico", "styleField"])?;
    let condition = ["condition", "colsOperator"].iter().find_map(|k| rule.get(*k)).map_or("==", |v| match v {
        Value::String(text) => text.as_str(),
        _ => "",
    });
    // Aparada e em minusculas, como o ActionVisibility do PHP (" IN " vale "in").
    let lowered = condition.trim().to_lowercase();
    let condition = condition_alias(&lowered).to_owned();
    ["==", "!=", ">", "<", ">=", "<=", "*", "in", "not in"].contains(&condition.as_str()).then_some((field, condition))
}

/// A regra tem campo e condicao validos? (o `ptah:check` avisa as que nunca casam)
pub(crate) fn visibility_rule_valid(rule: &Value) -> bool {
    rule.as_object().and_then(visibility_parts).is_some()
}

/// Uma regra de `actionVisibleWhen` (as chaves do estilo, sem o `style`).
fn visibility_rule(rule: &Map<String, Value>, row: &Map<String, Value>) -> bool {
    let Some((field, condition)) = visibility_parts(rule) else { return false };
    let Some(row_value) = row.get(&field) else { return false };
    condition_matches(&condition, row_value, rule.get("value").or_else(|| rule.get("colsValue")))
}

/// As acoes configuradas (`colsTipo: action`) de uma linha, ja permitidas a quem pede. Cada uma sai
/// com `disabled` e `reason`; a que `actionVisibleWhen` nega some, ou sai desabilitada e sem `value`
/// com `actionWhenHidden: "disable"`.
pub fn row_actions(actions: &[&Map<String, Value>], row: &Map<String, Value>) -> Vec<Value> {
    let id = row.get("id").map(scalar_text).unwrap_or_else(|| "0".into());
    let mut out = Vec::new();
    for action in actions {
        let text = |k: &str| action.get(k).map(scalar_text).unwrap_or_default();
        let kind = action.get("actionType").map_or_else(|| "javascript".to_owned(), scalar_text);
        let raw = action.get("actionValue").or_else(|| action.get("actionCall")).map(scalar_text).unwrap_or_default();
        let mut value = raw.replace("%id%", &id);
        if value.is_empty() {
            continue;
        }
        let visible = action_visible(action, row);
        if !visible && action.get("actionWhenHidden").map(scalar_text).as_deref() != Some("disable") {
            continue;
        }
        if kind == "link" {
            // %coluna% so num link, codificado; nunca um atributo escondido.
            value = fill_row_template(&value, row, false).unwrap_or_default();
            if !safe_url(&value) {
                value = "#".into();
            }
        }
        let reason = (!visible).then(|| {
            let reason = text("actionDisabledReason").trim().to_owned();
            if reason.is_empty() { t("row_action_unavailable").to_owned() } else { reason }
        });
        if !visible {
            // Nada executavel vai ao navegador.
            value = String::new();
        }
        let icon = [text("actionIcon"), text("actionIcone")].into_iter().find(|i| !i.is_empty()).map(|i| icon_class(&i)).filter(|i| !i.is_empty());
        out.push(json!({
            "label": text("colsNomeLogico"),
            "type": if kind == "livewire" { "action".to_owned() } else { kind },
            "value": value,
            "disabled": !visible,
            "reason": reason,
            "icon": icon,
            "color": action.get("actionColor").map_or_else(|| "primary".to_owned(), scalar_text),
            "confirm": action_confirm(action),
        }));
    }
    out
}

/// `rowActionConfirm`: o texto da confirmacao, ou null quando a acao roda direto.
fn action_confirm(action: &Map<String, Value>) -> Option<String> {
    let confirm = action.get("actionConfirm");
    let word = match confirm {
        Some(Value::Bool(_)) | None => String::new(),
        Some(other) => scalar_text(other).to_lowercase(),
    };
    if !(ptah_bool(confirm) || ["true", "yes", "sim"].contains(&word.as_str())) {
        return None;
    }
    let message = action.get("actionConfirmMessage").map(scalar_text).unwrap_or_default().trim().to_owned();
    Some(if message.is_empty() { t("row_action_confirm").to_owned() } else { message })
}

fn replace_fields(template: &str, mut value: impl FnMut(&str) -> String) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('%') {
        let after = &rest[start + 1..];
        let end = after.find('%');
        let name = end.map(|e| &after[..e]);
        match name {
            Some(n) if !n.is_empty() && n.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => {
                out.push_str(&rest[..start]);
                out.push_str(&value(n));
                rest = &after[n.len() + 1..];
            }
            _ => {
                out.push_str(&rest[..=start]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `rawurlencode`.
fn raw_url_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `%campo%` de um modelo de URL a partir da linha (o `RowTemplate` do PHP 1.70.1): o valor
/// codificado (`rawurlencode`; booleano `1`/`0`), vazio para uma coluna escondida ou ausente da
/// linha (as negadas ja sairam em `visible_row`). Com `null_on_empty`, um campo vazio da `None`.
pub fn fill_row_template(template: &str, row: &Map<String, Value>, null_on_empty: bool) -> Option<String> {
    let mut empty = false;
    let filled = replace_fields(template, |name| {
        let text = if crate::config::HIDDEN.contains(&name) {
            String::new()
        } else {
            match row.get(name) {
                Some(Value::Bool(b)) => if *b { "1".into() } else { "0".into() },
                Some(v @ (Value::String(_) | Value::Number(_))) => scalar_text(v),
                _ => String::new(),
            }
        };
        if text.is_empty() {
            empty = true;
        }
        raw_url_encode(&text)
    });
    (!(null_on_empty && empty)).then_some(filled)
}

/// O texto de um filtro do link (`?f[...]`) na faixa, como o `UrlFilterText` do PHP 1.70.1: cada
/// valor com o rotulo da opcao (`colsRendererBadges`, depois `colsSelect`; Sim/Nao numa coluna
/// booleana) e o operador por extenso (`exceto`, `contem`, `a – b`). Sem rotulo, o valor cru.
pub fn url_filter_text(col: Option<&Col>, op: &str, items: &[Value]) -> String {
    let labels: Vec<String> = items.iter().filter(|v| matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_))).map(|v| option_label(col, v)).collect();
    let list = labels.join(", ");
    match op.trim().to_uppercase().as_str() {
        "!=" | "<>" | "NOT IN" => format!("{} {list}", t("url_filter_except")),
        "LIKE" => format!("{} {list}", t("url_filter_contains")),
        "NOT LIKE" => format!("{} {list}", t("url_filter_not_contains")),
        op @ (">" | ">=" | "<" | "<=") => format!("{op} {list}"),
        "BETWEEN" => labels.join(" – "),
        _ => list,
    }
}

fn option_label(col: Option<&Col>, value: &Value) -> String {
    let text = match value {
        Value::Bool(b) => if *b { "1".into() } else { "0".into() },
        other => scalar_text(other),
    };
    let Some(col) = col else { return text };
    let boolean = col.renderer.as_deref() == Some("boolean") || col.text("colsHelper") == "yesOrNot" || col.kind == "boolean";
    if boolean {
        let yes = ["1", "true", "s", "yes", "sim"].contains(&text.to_lowercase().as_str());
        return t(if yes { "bool_yes" } else { "bool_no" }).to_owned();
    }
    if let Some(badges) = col.raw.get("colsRendererBadges").and_then(Value::as_array) {
        for badge in badges {
            let label = badge.get("label").map(scalar_text).unwrap_or_default();
            if badge.get("value").map(scalar_text).as_deref() == Some(text.as_str()) && !label.is_empty() {
                return label;
            }
        }
    }
    if let Some((label, _)) = col.options.iter().flatten().find(|(_, v)| *v == text) {
        return label.clone();
    }
    text
}

/// `configLinkLinha` (1.70.1 do PHP): `%campo%` como numa acao `link`; um campo vazio, ou a linha sem
/// id, deixa a linha sem link (nunca `/clients/`); um esquema que poderia rodar algo derruba o link.
pub fn row_link(cfg: &ScreenConfig, row: &Map<String, Value>) -> Option<String> {
    let template = cfg.key("configLinkLinha")?.as_str()?;
    let id = row.get("id").map(scalar_text).unwrap_or_default();
    if template.trim().is_empty() || id.is_empty() || id == "0" {
        return None;
    }
    let link = fill_row_template(template, row, true)?;
    (safe_url(&link) && !link.is_empty()).then_some(link)
}

/// `urlFiltersTitle` (1.71.0 do PHP): o titulo da faixa "Filtros do link" desta tela, aparado; vazio
/// ou nao texto: `None`, e o cliente usa o padrao.
pub fn url_filters_title(cfg: &ScreenConfig) -> Option<String> {
    let title = cfg.key("urlFiltersTitle")?.as_str()?.trim();
    (!title.is_empty()).then(|| title.to_owned())
}

// ── Totais ──────────────────────────────────────────────────────────────────

/// Um total ou subtotal como o rodape do PHP escreve (`totalText`).
pub fn total_text(col: Option<&Col>, value: &Value, as_money: bool, subtotal: bool) -> String {
    if as_money {
        if let Some(col) = col.filter(|c| c.renderer.as_deref() == Some("money")) {
            return money(col, php::float_of(value));
        }
        if col.is_some_and(|c| c.text("colsHelper") == "currencyFormat") {
            return format!("{}{}", t("currency_prefix"), php::number_format(php::float_of(value), 2, t("number_dec_point"), t("number_thousands")));
        }
    }
    if subtotal {
        let dec = t("number_dec_point");
        let text = php::number_format(php::float_of(value), 2, dec, t("number_thousands"));
        return text.trim_end_matches('0').trim_end_matches(dec).to_owned();
    }
    match value {
        Value::Number(n) if n.is_f64() => php::float_text(n.as_f64().unwrap_or(0.0)),
        other => php_string(other),
    }
}

// ── Utilitarios ─────────────────────────────────────────────────────────────

/// `(string) $value` do PHP: null e false viram "", true vira "1".
pub fn php_string(value: &Value) -> String {
    match value {
        Value::Null | Value::Bool(false) => String::new(),
        Value::Bool(true) => "1".into(),
        Value::String(s) => s.clone(),
        Value::Number(n) if n.is_f64() => php::float_text(n.as_f64().unwrap_or(0.0)),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// O "verdadeiro" do PHP (`if ($value)`): nem null, false, 0, "", "0", [].
pub fn php_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty() && s != "0",
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `IconClass::normalize`: um nome do Boxicons ganha o `bx` que o faz aparecer.
pub fn icon_class(class: &str) -> String {
    let class = class.trim();
    let words: Vec<&str> = class.split_whitespace().collect();
    if class.is_empty() || words.contains(&"bx") {
        return class.to_owned();
    }
    let boxicon = words.iter().any(|w| ["bx-", "bxs-", "bxl-"].iter().any(|p| w.starts_with(p) && w.len() > p.len()));
    if boxicon { format!("bx {class}") } else { class.to_owned() }
}

/// Uma cor CSS e nada mais: hex, rgb()/hsl() com numeros, ou um nome.
pub fn is_css_color(value: &str) -> bool {
    let v = value.trim();
    if let Some(hex) = v.strip_prefix('#') {
        return matches!(hex.len(), 3 | 4 | 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit());
    }
    let lower = v.to_ascii_lowercase();
    for func in ["rgba(", "rgb(", "hsla(", "hsl("] {
        if let Some(inner) = lower.strip_prefix(func).and_then(|r| r.strip_suffix(')')) {
            let parts: Vec<&str> = inner.split([',', '/', ' ']).map(str::trim).filter(|p| !p.is_empty()).collect();
            return (3..=4).contains(&parts.len()) && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '%'));
        }
    }
    (3..=20).contains(&v.len()) && v.chars().all(|c| c.is_ascii_alphabetic())
}

/// `SafeUrl::isSafe`: sem esquema, ou http, https, mailto, tel — lido como o navegador le
/// (TAB e quebra de linha somem de qualquer posicao).
pub fn safe_url(url: &str) -> bool {
    let normal: String = url.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let normal = normal.trim_matches(|c: char| c <= ' ');
    let Some(colon) = normal.find(':') else { return true };
    let scheme = &normal[..colon];
    let is_scheme = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
    !is_scheme || ["http", "https", "mailto", "tel"].contains(&scheme.to_ascii_lowercase().as_str())
}

fn safe_url_or(url: &str, fallback: &str) -> String {
    if url.is_empty() || !safe_url(url) { fallback.to_owned() } else { url.to_owned() }
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(ch),
        }
    }
    out
}

#[allow(dead_code)]
fn lang_of() -> Lang {
    lang::current()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::Screen;

    fn col(json: Value) -> Col {
        let cfg = crate::config::build(
            &Screen::new("t", "t"),
            &[("v".into(), "text".into(), "YES".into()), ("color".into(), "text".into(), "YES".into())],
            json!({ "cols": [json] }),
        );
        cfg.cols[0].clone()
    }

    fn row(pairs: Value) -> Map<String, Value> {
        pairs.as_object().unwrap().clone()
    }

    #[test]
    fn badge_pelo_valor_cru_e_pelo_rotulo() {
        let c = col(json!({"colsNomeFisico": "v", "colsTipo": "select", "colsRenderer": "badge",
            "colsSelect": {"Pago": "paid", "Aberto": "open"},
            "colsRendererBadges": [{"value": "paid", "label": "Pago", "color": "green", "icon": "bx bx-check"}, {"value": "Aberto", "label": "Em aberto", "color": "#f59e0b"}]}));
        let paid = cell(&c, &json!("paid"), &Map::new());
        assert!(paid.contains("bg-green-50") && paid.contains(">Pago</span>") && paid.contains("bx bx-check"), "{paid}");
        // A entrada pelo rotulo do select (o legado) e a cor em hex.
        let open = cell(&c, &json!("open"), &Map::new());
        // 1.68.0: o hex vai em --pb e o .pc-hexbadge deriva a tinta legivel (o hex cru era 1,8:1).
        assert!(open.contains("pc-hexbadge\" style=\"--pb:#f59e0b\"") && !open.contains("color:#f59e0b") && open.contains("Em aberto"), "{open}");
        // Um "hex" com mais coisa nao e cor: paleta nomeada (cinza), nada do valor no style.
        let evil = col(json!({"colsNomeFisico": "v", "colsRenderer": "badge", "colsRendererBadges": [{"value": "x", "color": "#fff;background:url(x)"}]}));
        let evil = cell(&evil, &json!("x"), &Map::new());
        assert!(!evil.contains("--pb:") && !evil.contains("url(x)") && evil.contains("bg-gray-50"), "{evil}");
        // Sem entrada: cinza, com o rotulo do select, escapado.
        let other = cell(&c, &json!("<x>"), &Map::new());
        assert!(other.contains("bg-gray-50") && other.contains("&lt;x&gt;"), "{other}");
    }

    #[test]
    fn dinheiro_booleano_numero_e_datas() {
        let cents = col(json!({"colsNomeFisico": "v", "colsRenderer": "money", "colsRendererCents": true}));
        assert_eq!(cell(&cents, &json!(216050), &Map::new()), "R$ 2.160,50");
        let usd = col(json!({"colsNomeFisico": "v", "colsRenderer": "money", "colsRendererCurrency": "USD", "colsRendererDecimals": 0}));
        assert_eq!(cell(&usd, &json!("1234.5"), &Map::new()), "$ 1,235");
        let b = col(json!({"colsNomeFisico": "v", "colsRenderer": "boolean", "colsRendererBoolTrue": "Ativo"}));
        assert!(cell(&b, &json!(true), &Map::new()).contains(">Ativo</span>"));
        assert!(cell(&b, &json!("N"), &Map::new()).contains(">Não</span>") || cell(&b, &json!("N"), &Map::new()).contains(">No</span>"));
        let n = col(json!({"colsNomeFisico": "v", "colsRenderer": "number", "colsRendererDecimals": 1}));
        assert_eq!(cell(&n, &json!("1234.56"), &Map::new()), "1.234,6");
        let d = col(json!({"colsNomeFisico": "v", "colsRenderer": "date"}));
        assert_eq!(cell(&d, &json!("2026-12-02"), &Map::new()), "02/12/2026");
        let dt = col(json!({"colsNomeFisico": "v", "colsRenderer": "datetime", "colsRendererFormat": "Y-m-d H\\h"}));
        assert_eq!(cell(&dt, &json!("2026-12-02T10:30:00Z"), &Map::new()), "2026-12-02 10h");
        // Um texto que nao e data volta escapado, nao como HTML.
        assert_eq!(cell(&d, &json!("<img src=x>"), &Map::new()), "&lt;img src=x&gt;");
        // Sem renderer, um booleano e o (string) do PHP.
        let plain = col(json!({"colsNomeFisico": "v"}));
        assert_eq!(cell(&plain, &json!(true), &Map::new()), "1");
        assert_eq!(cell(&plain, &json!(false), &Map::new()), "");
    }

    #[test]
    fn link_imagem_truncate_e_outros() {
        let l = col(json!({"colsNomeFisico": "v", "colsRenderer": "link", "colsRendererLinkTemplate": "/clientes/%id%?q=%v%", "colsRendererLinkNewTab": true}));
        let html = cell(&l, &json!("a\"b"), &row(json!({"id": 7, "v": "a\"b", "password": "segredo"})));
        assert_eq!(html, "<a href=\"/clientes/7?q=a&quot;b\" target=\"_blank\" rel=\"noopener noreferrer\" class=\"text-indigo-600 hover:text-indigo-800 hover:underline font-medium\">a&quot;b</a>");
        let js = col(json!({"colsNomeFisico": "v", "colsRenderer": "link", "colsRendererLinkTemplate": "java\tscript:alert(1)"}));
        assert!(cell(&js, &json!("x"), &Map::new()).starts_with("<a href=\"#\""));
        let img = col(json!({"colsNomeFisico": "v", "colsRenderer": "image"}));
        assert!(cell(&img, &json!("fotos/a.png"), &Map::new()).contains("src=\"/storage/fotos/a.png\" width=\"40\" height=\"40\""));
        let tr = col(json!({"colsNomeFisico": "v", "colsRenderer": "truncate", "colsRendererMaxChars": 3}));
        assert_eq!(cell(&tr, &json!("abcdef"), &Map::new()), "<span title=\"abcdef\" class=\"cursor-help\">abc…</span>");
        let p = col(json!({"colsNomeFisico": "v", "colsRenderer": "progress", "colsRendererMax": 200}));
        assert!(cell(&p, &json!(50), &Map::new()).contains("width:25%"));
        let fs = col(json!({"colsNomeFisico": "v", "colsRenderer": "filesize"}));
        assert_eq!(cell(&fs, &json!(1536000), &Map::new()), "1,5 MB");
        let du = col(json!({"colsNomeFisico": "v", "colsRenderer": "duration"}));
        assert_eq!(cell(&du, &json!(95), &Map::new()), "1h 35min");
        let co = col(json!({"colsNomeFisico": "v", "colsRenderer": "color"}));
        assert!(cell(&co, &json!("#000;position:fixed"), &Map::new()).starts_with("<code"));
        assert!(cell(&co, &json!("#ff5733"), &Map::new()).contains("background:#ff5733"));
        let r = col(json!({"colsNomeFisico": "v", "colsRenderer": "rating", "colsRendererMax": 3}));
        let stars = cell(&r, &json!(2.5), &Map::new());
        assert_eq!(stars.matches("<svg").count(), 3);
        assert!(stars.contains("aria-label=\"2.5 of 3\"") && stars.contains("inset(0 50% 0 0)"));
        let sel = col(json!({"colsNomeFisico": "v", "colsTipo": "select", "colsSelect": {"Ativo": "active"}}));
        assert_eq!(cell(&sel, &json!("active"), &Map::new()), "Ativo");
        let wrap = col(json!({"colsNomeFisico": "v", "colsCellIcon": "bx-user", "colsCellClass": "font-bold", "colsCellStyle": "color: {{color}}"}));
        assert_eq!(
            cell(&wrap, &json!("x"), &row(json!({"color": "teal"}))),
            "<span style=\"color: teal\" class=\"inline-flex items-center font-bold\"><span class=\"bx bx-user mr-1\"></span>x</span>"
        );
        // Um valor que nao e cor derruba o estilo da celula (o icone e a classe ficam).
        assert!(!cell(&wrap, &json!("x"), &row(json!({"color": "red;x:url(y)"}))).contains("style="));
        let pw = col(json!({"colsNomeFisico": "v", "colsTipo": "password"}));
        assert_eq!(cell(&pw, &json!("hash"), &Map::new()), "••••••");
    }

    #[test]
    fn texto_da_faixa_de_filtros_do_link() {
        let cfg = crate::config::build(
            &Screen::new("t", "t"),
            &[("id".into(), "bigint".into(), "NO".into()), ("status".into(), "text".into(), "NO".into()), ("kind".into(), "text".into(), "NO".into()), ("active".into(), "boolean".into(), "NO".into())],
            json!({"cols": [
                {"colsNomeFisico": "status", "colsTipo": "select", "colsRenderer": "badge", "colsRendererBadges": [
                    {"value": "pending", "label": "Pendente"}, {"value": "partial", "label": "Parcial"}, {"value": "done", "label": "Aplicada"}]},
                {"colsNomeFisico": "kind", "colsTipo": "select", "colsSelect": {"Ativo": "A", "Inativo": "I"}},
                {"colsNomeFisico": "active", "colsRenderer": "boolean"}
            ]}),
        );
        let status = cfg.find("status");
        assert_eq!(url_filter_text(status, "IN", &[json!("pending"), json!("partial"), json!("overdue")]), "Pendente, Parcial, overdue");
        assert_eq!(url_filter_text(status, "NOT IN", &[json!("done")]), format!("{} Aplicada", t("url_filter_except")));
        assert_eq!(url_filter_text(status, "!=", &[json!("pending")]), format!("{} Pendente", t("url_filter_except")));
        assert_eq!(url_filter_text(cfg.find("kind"), "=", &[json!("I")]), "Inativo");
        assert_eq!(url_filter_text(cfg.find("active"), "=", &[json!("1")]), t("bool_yes"));
        assert_eq!(url_filter_text(cfg.find("active"), "=", &[json!(0)]), t("bool_no"));
        assert_eq!(url_filter_text(None, "BETWEEN", &[json!("10"), json!("50")]), "10 – 50");
        assert_eq!(url_filter_text(None, "LIKE", &[json!("acme")]), format!("{} acme", t("url_filter_contains")));
        assert_eq!(url_filter_text(None, ">=", &[json!(3)]), ">= 3");
    }

    #[test]
    fn estilo_da_linha_acoes_e_link() {
        let cfg = crate::config::build(
            &Screen::new("t", "t"),
            &[("id".into(), "bigint".into(), "NO".into()), ("status".into(), "text".into(), "NO".into()), ("total".into(), "numeric".into(), "NO".into())],
            json!({
                "cols": [{"colsNomeFisico": "id"}],
                "contitionStyles": [
                    {"field": "status", "condition": "==", "value": "late", "style": "background:#fee2e2"},
                    {"colsNomeFisico": "total", "colsOperator": "gte", "colsValue": 1000, "colsCss": "font-weight:600"},
                    {"field": "status", "condition": "LIKE", "value": "x", "style": "color:red"}
                ],
                "configLinkLinha": "/orders/%id%"
            }),
        );
        assert_eq!(row_style(&cfg, &row(json!({"status": "late", "total": "5"}))).as_deref(), Some("background:#fee2e2"));
        assert_eq!(row_style(&cfg, &row(json!({"status": "ok", "total": "1000.00"}))).as_deref(), Some("font-weight:600"));
        assert_eq!(row_style(&cfg, &row(json!({"status": "ok", "total": "1"}))), None);
        assert_eq!(row_link(&cfg, &row(json!({"id": 3}))).as_deref(), Some("/orders/3"));
        // %campo% no link da linha; campo vazio, nulo ou ausente: sem link (PHP 1.70.1).
        let pets = crate::config::build(&Screen::new("t", "t"), &[("id".into(), "bigint".into(), "NO".into())], json!({"cols": [{"colsNomeFisico": "id"}], "configLinkLinha": "/pets/%pet_id%?n=%name%"}));
        assert_eq!(row_link(&pets, &row(json!({"id": 1, "pet_id": 42, "name": "V8 & raiva"}))).as_deref(), Some("/pets/42?n=V8%20%26%20raiva"));
        assert_eq!(row_link(&pets, &row(json!({"id": 1, "pet_id": null, "name": "x"}))), None);
        assert_eq!(row_link(&pets, &row(json!({"id": 1, "name": "x"}))), None);
        assert_eq!(row_link(&pets, &row(json!({"id": 1, "pet_id": "", "name": "x"}))), None);
        assert_eq!(fill_row_template("/f/%f%", &row(json!({"f": false})), true).as_deref(), Some("/f/0"));
        assert_eq!(fill_row_template("/s/%password%", &row(json!({"password": "x"})), true), None, "nunca um atributo escondido");

        // urlFiltersTitle (PHP 1.71.0): aparado; vazio ou nao texto, o padrao do cliente.
        let titled = |v: Value| crate::config::build(&Screen::new("t", "t"), &[("id".into(), "bigint".into(), "NO".into())], json!({"cols": [{"colsNomeFisico": "id"}], "urlFiltersTitle": v}));
        assert_eq!(url_filters_title(&titled(json!("  Títulos em aberto "))).as_deref(), Some("Títulos em aberto"));
        assert_eq!(url_filters_title(&titled(json!("   "))), None);
        assert_eq!(url_filters_title(&titled(json!(["x"]))), None);
        assert_eq!(url_filters_title(&pets), None);

        let a1 = json!({"colsNomeLogico": "Ver", "actionType": "link", "actionValue": "/x/%id%?n=%name%&p=%password%", "actionIcon": "bx-show", "actionConfirm": "sim"});
        let a2 = json!({"colsNomeLogico": "JS", "actionType": "link", "actionValue": "javascript:alert(%id%)"});
        let a3 = json!({"colsNomeLogico": "Faturar", "actionType": "livewire", "actionValue": "faturar", "actionColor": "success", "actionConfirm": true, "actionConfirmMessage": "Faturar?"});
        let actions = [a1.as_object().unwrap(), a2.as_object().unwrap(), a3.as_object().unwrap()];
        let out = row_actions(&actions, &row(json!({"id": 9, "name": "a b", "password": "x"})));
        assert_eq!(out[0]["value"], json!("/x/9?n=a%20b&p="));
        assert_eq!(out[0]["icon"], json!("bx bx-show"));
        assert!(out[0]["confirm"].is_string());
        assert_eq!(out[1]["value"], json!("#"));
        assert_eq!(out[2]["type"], json!("action"));
        assert_eq!(out[2]["confirm"], json!("Faturar?"));
        assert_eq!(out[2]["color"], json!("success"));
    }

    fn visible(when: Value, row_value: Value) -> bool {
        let action = json!({"actionVisibleWhen": when});
        action_visible(action.as_object().unwrap(), &row(row_value))
    }

    #[test]
    fn visibilidade_condicoes_e_falha_fechada() {
        let r = json!({"status": "open", "total": "10", "flag": true, "nada": null});
        // Sem regra: sempre.
        assert!(action_visible(json!({}).as_object().unwrap(), &row(r.clone())));
        assert!(visible(json!(null), r.clone()) && visible(json!([]), r.clone()) && visible(json!(""), r.clone()));
        let rule = |condition: &str, value: Value| visible(json!([{"field": "status", "condition": condition, "value": value}]), r.clone());
        assert!(rule("==", json!("open")) && !rule("==", json!("paid")) && rule("eq", json!("open")) && rule("=", json!("open")));
        assert!(rule("!=", json!("paid")) && !rule("!=", json!("open")) && rule("ne", json!("paid")));
        assert!(rule("*", json!(null)) && rule("always", json!(null)) && rule("any", json!(null)) && rule("true", json!(null)));
        let num = |condition: &str, value: Value| visible(json!([{"field": "total", "condition": condition, "value": value}]), r.clone());
        assert!(num(">", json!(9)) && !num(">", json!(10)) && num(">=", json!(10)) && num("gte", json!("10")) && num("gt", json!(9)));
        assert!(num("<", json!(11)) && !num("<", json!(10)) && num("<=", json!(10)) && num("lte", json!(10)) && num("lt", json!(11)));
        // in / not in: lista, texto separado por virgula, apelidos.
        assert!(rule("in", json!(["open", "late"])) && !rule("in", json!(["paid"])) && rule("in", json!("paid, open")) && !rule("in", json!("paid,late")));
        assert!(rule("not in", json!(["paid"])) && !rule("not in", json!(["open"])) && rule("not_in", json!("paid,late")) && !rule("nin", json!("open")));
        assert!(!rule("in", json!(null)) && rule("not in", json!(null)));
        assert!(visible(json!([{"field": "flag", "condition": "in", "value": ["1"]}]), r.clone()), "booleano e \"1\" como no PHP");
        assert!(visible(json!([{"field": "total", "condition": "in", "value": [10]}]), r.clone()));
        // Chaves legadas e a condicao padrao (==).
        assert!(visible(json!([{"colsNomeFisico": "status", "colsOperator": "in", "colsValue": ["open"]}]), r.clone()));
        assert!(visible(json!([{"styleField": "status", "value": "open"}]), r.clone()));
        // E entre regras.
        let both = |b: &str| json!([{"field": "status", "condition": "==", "value": "open"}, {"field": "total", "condition": ">", "value": b}]);
        assert!(visible(both("5"), r.clone()) && !visible(both("50"), r.clone()));
        // Falha fechada: campo ausente, condicao invalida, regra sem campo, formato estranho.
        assert!(!visible(json!([{"field": "ausente", "condition": "*"}]), r.clone()));
        assert!(!visible(json!([{"field": "status", "condition": "LIKE", "value": "o"}]), r.clone()));
        assert!(!visible(json!([{"condition": "*"}]), r.clone()) && !visible(json!(["x"]), r.clone()));
        assert!(!visible(json!("status == open"), r.clone()) && !visible(json!(5), r.clone()));
        // Um objeto solto conta como lista; a condicao e aparada e em minusculas (como no PHP).
        assert!(visible(json!({"field": "status", "value": "open"}), r.clone()) && !visible(json!({"field": "status", "value": "paid"}), r.clone()));
        assert!(rule(" IN ", json!(["open"])) && rule("Not In", json!(["paid"])));
        // Um campo nulo existe na linha (compara como "").
        assert!(visible(json!([{"field": "nada", "condition": "==", "value": ""}]), r.clone()));
    }

    #[test]
    fn visibilidade_por_funcao_registrada() {
        crate::action_visibility::install_for_tests();
        let when = json!("@\\App\\CrudActions\\Financial\\CanPay");
        assert!(visible(when.clone(), json!({"status": "open"})));
        assert!(!visible(when, json!({"status": "paid"})));
        assert!(!visible(json!("@App\\Nope"), json!({"status": "open"})), "nao registrada: escondida");
    }

    #[test]
    fn acoes_desabilitadas_e_json() {
        let r = row(json!({"id": 4, "status": "paid"}));
        let rule = json!([{"field": "status", "condition": "==", "value": "open"}]);
        let plain = json!({"colsNomeLogico": "Ver", "actionType": "link", "actionValue": "/x/%id%"});
        let hide = json!({"colsNomeLogico": "Baixar", "actionType": "livewire", "actionValue": "baixar", "actionVisibleWhen": rule});
        let disable = json!({"colsNomeLogico": "Baixar2", "actionType": "livewire", "actionValue": "baixar", "actionVisibleWhen": rule, "actionWhenHidden": "disable", "actionConfirm": true});
        let reasoned = json!({"colsNomeLogico": "Baixar3", "actionType": "link", "actionValue": "/b/%id%", "actionVisibleWhen": rule, "actionWhenHidden": "disable", "actionDisabledReason": "Ja pago"});
        let actions = [plain.as_object().unwrap(), hide.as_object().unwrap(), disable.as_object().unwrap(), reasoned.as_object().unwrap()];
        let out = row_actions(&actions, &r);
        assert_eq!(out.len(), 3, "hide some da lista");
        assert_eq!(out[0]["disabled"], json!(false));
        assert_eq!(out[0]["reason"], Value::Null);
        assert_eq!(out[0]["value"], json!("/x/4"));
        assert_eq!(out[1]["label"], json!("Baixar2"));
        assert_eq!(out[1]["disabled"], json!(true));
        assert_eq!(out[1]["value"], json!(""));
        assert_eq!(out[1]["type"], json!("action"));
        assert!(out[1]["confirm"].is_string());
        assert_eq!(out[1]["reason"], json!(t("row_action_unavailable")));
        assert_eq!(out[2]["reason"], json!("Ja pago"));
        assert_eq!(out[2]["value"], json!(""));
        // Visivel para a linha que casa.
        let open = row_actions(&actions, &row(json!({"id": 5, "status": "open"})));
        assert_eq!(open.len(), 4);
        assert!(open.iter().all(|a| a["disabled"] == json!(false) && a["reason"].is_null()));
        assert_eq!(open[3]["value"], json!("/b/5"));
        // Campo da regra fora da linha: falha fechada.
        assert_eq!(row_actions(&actions, &row(json!({"id": 5}))).len(), 3);
    }

    #[test]
    fn totais_como_o_rodape() {
        let money = col(json!({"colsNomeFisico": "v", "colsRenderer": "money", "colsRendererCents": true}));
        assert_eq!(total_text(Some(&money), &json!("123456"), true, false), "R$ 1.234,56");
        // Um count nunca e dinheiro.
        assert_eq!(total_text(Some(&money), &json!(12), false, false), "12");
        let plain = col(json!({"colsNomeFisico": "v"}));
        assert_eq!(total_text(Some(&plain), &json!(12.5), true, false), "12.5");
        // Subtotal: duas casas sem os zeros do fim.
        let sub = total_text(Some(&plain), &json!(10.5), true, true);
        assert!(sub == "10,5" || sub == "10.5", "{sub}");
        assert!(safe_url("/a") && safe_url("https://x") && safe_url("mailto:a@b") && !safe_url(" JavaScript:x") && !safe_url("data:text/html,x"));
        assert_eq!(icon_class("bx-check"), "bx bx-check");
        assert_eq!(icon_class("fas fa-tag"), "fas fa-tag");
    }

    #[test]
    fn cols_metodo_custom_calls_the_registered_function() {
        crate::cell_method::install_for_tests();
        let r = row(json!({ "id": 7, "v": "a<b", "secret": null }));
        // Escapado por padrao; o prefixo App\Services\ e o `/` nao mudam o nome.
        let c = col(json!({ "colsNomeFisico": "v", "colsMetodoCustom": r"Fmt\upper(%v%, 'x', 2)" }));
        assert_eq!(cell(&c, &json!("a<b"), &r), "A&lt;B|X|2");
        let c = col(json!({ "colsNomeFisico": "v", "colsMetodoCustom": r"App/Services/Fmt\tag(%v%)" }));
        assert_eq!(cell(&c, &json!("a<b"), &r), "&lt;b&gt;a&lt;b&lt;/b&gt;#7");
        // colsMetodoRaw: o HTML como a funcao devolveu (opt-in).
        let c = col(json!({ "colsNomeFisico": "v", "colsMetodoCustom": r"Fmt\tag(%v%)", "colsMetodoRaw": true }));
        assert_eq!(cell(&c, &json!("a<b"), &r), "<b>a<b</b>#7");
        // Coluna negada: a linha chega sem ela (strip_denied), e o argumento e "".
        let mut denied = r.clone();
        crate::permission::strip_denied(&mut denied, &["v".to_owned()]);
        let c = col(json!({ "colsNomeFisico": "v", "colsMetodoCustom": r"Fmt\upper(%v%, %secret%)" }));
        assert_eq!(cell(&c, &json!("a<b"), &denied), "|");
        // Nao registrada, sintaxe invalida ou panico: o valor, escapado (como antes).
        for pattern in [r"Fmt\nope(%v%)", "sem-barra(%v%)", r"Fmt\boom(%v%)"] {
            let c = col(json!({ "colsNomeFisico": "v", "colsMetodoCustom": pattern, "colsMetodoRaw": true }));
            assert_eq!(cell(&c, &json!("a<b"), &r), "a&lt;b", "{pattern}");
        }
        assert!(crate::cell_method::unregistered(r"Fmt\nope(%v%)"));
        assert!(!crate::cell_method::unregistered(r"app\services\FMT\Upper()"));
    }

    #[test]
    fn relacao_como_link() {
        assert_eq!(local_page(" /admin/clients/ ").as_deref(), Some("/admin/clients"));
        for bad in ["", " ", "javascript:alert(1)", "https://evil.test", "a//b", "x\" onclick=\"y"] {
            assert_eq!(local_page(bad), None, "{bad}");
        }
        let link = |html: &str, key: Value| relation_link(html.to_owned(), "/clients", &key);
        assert_eq!(link("Ana", json!(5)), r#"<a href="/clients?f[id]=5" class="ptah-rel-link" onclick="event.stopPropagation()">Ana</a>"#);
        for (html, key) in [("Ana", json!(null)), ("Ana", json!(0)), ("Ana", json!("1 or 1=1")), ("<span> </span>", json!(5)), ("<a href=\"/x\">Ana</a>", json!(5))] {
            assert_eq!(link(html, key), html);
        }
    }
}
