//! A aparencia do perfil (Support/AppearancePresets do ptah PHP): seis eixos,
//! cada um com a sua lista fechada. Um valor fora da lista nunca e gravado
//! nem devolvido — no frontend ele viraria um `data-ptah-*` sem CSS.
//!
//! O destaque `marca` (a cor `PTAH_COLOR_PRIMARY` do host) so existe quando o
//! host escolheu uma cor: ai ele e o padrao, como no PHP.

use serde_json::{Map, Value, json};

use crate::lang::{self, Lang};
use crate::settings::{self, PtahConfig};

pub const LIGHT: &[&str] = &["puro", "papel", "nevoa"];
pub const DARK: &[&str] = &["carvao", "grafite", "meianoite"];
pub const ACCENT: &[&str] = &["azul", "violeta", "ciano", "verde", "teal", "ambar", "vermelho", "rosa", "cinza"];
/// As escolhas de destaque com a cor da marca do host na frente.
const ACCENT_WITH_BRAND: &[&str] = &["marca", "azul", "violeta", "ciano", "verde", "teal", "ambar", "vermelho", "rosa", "cinza"];
pub const BRAND_ACCENT: &str = "marca";
pub const TEXT: &[&str] = &["suave", "neutra", "forte"];
pub const DENSITY: &[&str] = &["compacta", "confortavel", "espacosa"];
pub const FONTSIZE: &[&str] = &["pequena", "normal", "grande"];
const MODE: &[&str] = &["light", "dark"];

pub const AXES: [&str; 6] = ["light", "dark", "accent", "text", "density", "fontsize"];

/// O `--color-primary` de cada preset de destaque (os blocos `html[data-ptah-accent]` do PHP).
pub const ACCENT_HEX: [(&str, &str); 9] = [
    ("azul", "#1d4ed8"),
    ("violeta", "#6d28d9"),
    ("ciano", "#0e7490"),
    ("verde", "#047857"),
    ("teal", "#0f766e"),
    ("ambar", "#92400e"),
    ("vermelho", "#b91c1c"),
    ("rosa", "#be185d"),
    ("cinza", "#475569"),
];

/// A lista fechada de um eixo, com a config do host (a `marca` no destaque).
pub fn choices(axis: &str, cfg: &PtahConfig) -> &'static [&'static str] {
    match axis {
        "light" => LIGHT,
        "dark" => DARK,
        "accent" if cfg.brand_is_custom() => ACCENT_WITH_BRAND,
        "accent" => ACCENT,
        "text" => TEXT,
        "density" => DENSITY,
        "fontsize" => FONTSIZE,
        _ => &[],
    }
}

/// A lista de um eixo com a config atual.
pub fn whitelist(axis: &str) -> &'static [&'static str] {
    choices(axis, &settings::current())
}

fn default_of(axis: &str, cfg: &PtahConfig) -> &'static str {
    match axis {
        "light" => "puro",
        "dark" => "grafite",
        "accent" if cfg.brand_is_custom() => BRAND_ACCENT,
        "accent" => "azul",
        "text" => "neutra",
        "density" => "confortavel",
        _ => "normal",
    }
}

/// O tema salvo, com cada eixo conferido na sua lista (o padrao quando falta
/// ou nao vale). `mode` sem padrao: null e "o servidor nao opina".
pub fn sanitize(raw: Option<&Value>) -> Map<String, Value> {
    sanitize_with(raw, &settings::current())
}

pub fn sanitize_with(raw: Option<&Value>, cfg: &PtahConfig) -> Map<String, Value> {
    let get = |key: &str| raw.and_then(|r| r.get(key)).and_then(Value::as_str);
    let mut theme = Map::new();
    theme.insert("mode".into(), get("mode").filter(|m| MODE.contains(m)).map_or(Value::Null, |m| json!(m)));
    for axis in AXES {
        let value = get(axis).filter(|v| choices(axis, cfg).contains(v)).unwrap_or(default_of(axis, cfg));
        theme.insert(axis.into(), json!(value));
    }
    theme
}

/// O tema de volta aos padroes, mantendo `mode` (o "Voltar ao original" do perfil).
pub fn reset(theme: &mut Map<String, Value>) {
    let cfg = settings::current();
    for axis in AXES {
        theme.insert(axis.into(), json!(default_of(axis, &cfg)));
    }
}

/// O bloco `appearance` do perfil (types.ts: Appearance), com os rotulos no idioma.
pub fn payload(theme: &Map<String, Value>) -> Value {
    payload_with(theme, &settings::current(), lang::current())
}

pub fn payload_with(theme: &Map<String, Value>, cfg: &PtahConfig, language: Lang) -> Value {
    let mut out = theme.clone();
    let mut all = Map::new();
    let mut labels = Map::new();
    let mut titles = Map::new();
    for axis in AXES {
        let list = choices(axis, cfg);
        all.insert(axis.into(), json!(list));
        titles.insert(axis.into(), json!(lang::text(language, &format!("profile_appearance_{axis}_label"))));
        let names: Map<String, Value> =
            list.iter().map(|o| ((*o).to_owned(), json!(lang::text(language, &format!("profile_appearance_{axis}_{o}"))))).collect();
        labels.insert(axis.into(), Value::Object(names));
    }
    labels.insert("_axis".into(), Value::Object(titles));
    let mut swatches: Map<String, Value> = ACCENT_HEX.iter().map(|(k, v)| ((*k).to_owned(), json!(v))).collect();
    if cfg.brand_is_custom() {
        swatches.insert(BRAND_ACCENT.into(), json!(cfg.color_primary.trim()));
    }
    out.insert("choices".into(), Value::Object(all));
    out.insert("labels".into(), Value::Object(labels));
    out.insert("swatches".into(), Value::Object(swatches));
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valor_fora_da_lista_volta_ao_padrao() {
        let theme = sanitize(Some(&json!({ "light": "papel", "dark": "rosa", "accent": "<script>", "mode": "dark" })));
        assert_eq!(theme["light"], "papel");
        assert_eq!(theme["dark"], "grafite");
        assert_eq!(theme["accent"], "azul");
        assert_eq!(theme["mode"], "dark");
        assert_eq!(sanitize(None)["mode"], Value::Null);
        // Sem cor de marca, `marca` nao vale.
        assert_eq!(sanitize(Some(&json!({ "accent": "marca" })))["accent"], "azul");
    }

    #[test]
    fn marca_quando_o_host_tem_cor() {
        let cfg = PtahConfig { color_primary: "#0d9488".into(), ..PtahConfig::defaults() };
        assert_eq!(sanitize_with(None, &cfg)["accent"], "marca");
        assert_eq!(sanitize_with(Some(&json!({ "accent": "rosa" })), &cfg)["accent"], "rosa");
        let p = payload_with(&sanitize_with(None, &cfg), &cfg, Lang::En);
        assert_eq!(p["choices"]["accent"][0], "marca");
        assert_eq!(p["swatches"]["marca"], "#0d9488");
        assert_eq!(p["labels"]["accent"]["marca"], "Brand");
    }

    #[test]
    fn payload_tem_escolhas_rotulos_e_cores() {
        let mut theme = sanitize(Some(&json!({ "text": "forte", "mode": "light" })));
        let p = payload(&theme);
        assert_eq!(p["choices"]["density"], json!(["compacta", "confortavel", "espacosa"]));
        assert_eq!(p["labels"]["_axis"]["accent"], "Cor de destaque");
        assert_eq!(p["labels"]["light"]["nevoa"], "Névoa");
        assert_eq!(p["swatches"]["azul"], "#1d4ed8");
        let en = payload_with(&theme, &PtahConfig::defaults(), Lang::En);
        assert_eq!(en["labels"]["_axis"]["fontsize"], "Font size");
        assert_eq!(en["labels"]["light"]["nevoa"], "Mist");
        reset(&mut theme);
        assert_eq!(theme["text"], "neutra");
        assert_eq!(theme["mode"], "light");
    }
}
