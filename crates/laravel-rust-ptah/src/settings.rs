//! As chaves gerais do ptah PHP (`config/ptah.php`): o idioma (`locale`), a
//! marca (`brand.logo`, `brand.logo_dark`) e as cores (`theme.colors.*`), com
//! os mesmos nomes de variavel de ambiente.
//!
//! O app muda no `with_config`: `config.section_mut::<ptah::PtahConfig>().locale = "en".into()`.

use laravel::config::Section;

/// A cor primaria padrao do pacote: com ela, o host nao escolheu uma cor de marca.
pub(crate) const PACKAGE_PRIMARY: &str = "#5b21b6";

#[derive(Debug, Clone, Section)]
pub struct PtahConfig {
    /// O idioma dos textos do servidor e das telas: `pt_BR` ou `en` (outro valor: `en`, como o
    /// fallback do PHP). O Laravel for Rust nao tem `APP_LOCALE`: esta e a unica fonte.
    #[env("PTAH_LOCALE", default = "pt_BR")]
    pub locale: String,
    /// O logo da marca (login, sidebar, barra do topo): uma URL (`https://...`, `/img/logo.svg`)
    /// ou um caminho em `public/` (`img/logo.svg`). Sem ele, a inicial do APP_NAME.
    #[env("PTAH_BRAND_LOGO")]
    pub logo: Option<String>,
    /// A variante do logo para o tema escuro (opcional).
    #[env("PTAH_BRAND_LOGO_DARK")]
    pub logo_dark: Option<String>,
    /// As cores da marca, como variaveis CSS (`--color-primary`...) no `<head>`.
    #[env("PTAH_COLOR_PRIMARY", default = "#5b21b6")]
    pub color_primary: String,
    #[env("PTAH_COLOR_SUCCESS", default = "#10b981")]
    pub color_success: String,
    #[env("PTAH_COLOR_DANGER", default = "#ef4444")]
    pub color_danger: String,
    #[env("PTAH_COLOR_WARN", default = "#f59e0b")]
    pub color_warn: String,
    #[env("PTAH_COLOR_DARK", default = "#1e293b")]
    pub color_dark: String,
    /// `ptah.crud.responsive_cards`: o modo `auto` vira cartoes numa tela estreita.
    #[env("PTAH_CRUD_RESPONSIVE_CARDS", default = true)]
    pub responsive_cards: bool,
    /// `ptah.crud.filter_panel`: `accordion` (padrao) ou `modal` (os filtros num dialogo).
    #[env("PTAH_CRUD_FILTER_PANEL", default = "accordion")]
    pub filter_panel: String,
    /// `ptah.crud.row_actions`: `merged` (padrao, as acoes na coluna fixa) ou `columns`.
    #[env("PTAH_CRUD_ROW_ACTIONS", default = "merged")]
    pub row_actions: String,
    /// Os presets de mascara ligados (`config/ptah-masks.php` → `presets`): `br`. Vazio: so as embutidas.
    #[env("PTAH_MASK_PRESETS", default = "")]
    pub mask_presets: String,
    /// `ptah.export.disk`: o disco dos arquivos da exportacao em fila.
    #[env("PTAH_EXPORT_DISK", default = "local")]
    pub export_disk: String,
    /// `ptah.export.path`: a pasta deles no disco.
    #[env("PTAH_EXPORT_PATH", default = "ptah-exports")]
    pub export_path: String,
    /// `ptah.export.ttl_hours`: quanto tempo um arquivo pronto fica para baixar (e a idade de
    /// um pedido que nunca terminou, para o `ptah:export-prune`).
    #[env("PTAH_EXPORT_TTL_HOURS", default = 48)]
    pub export_ttl_hours: i64,
    /// `ptah.export.async_max_rows`: o teto de linhas da exportacao em fila (0 = sem teto).
    #[env("PTAH_EXPORT_ASYNC_MAX_ROWS", default = 0)]
    pub export_async_max_rows: u64,
    /// `ptah.crud.form_draft`: o rascunho do formulario nas telas sem `formDraft.enabled` (desligado,
    /// como no PHP).
    #[env("PTAH_CRUD_FORM_DRAFT", default = false)]
    pub form_draft: bool,
    /// `ptah.crud.conflict_check`: duas pessoas no mesmo registro, nas telas sem
    /// `conflictCheck.enabled` (ligado, como no PHP).
    #[env("PTAH_CRUD_CONFLICT_CHECK", default = true)]
    pub conflict_check: bool,
    /// `ptah.crud.compare`: comparar os registros selecionados, nas telas sem `compare.enabled`
    /// (desligado, como no PHP).
    #[env("PTAH_CRUD_COMPARE", default = false)]
    pub compare: bool,
    /// `ptah.attachments.disk`: o disco dos anexos — mantenha PRIVADO (o `local` e).
    #[env("PTAH_ATTACHMENTS_DISK", default = "local")]
    pub attachments_disk: String,
    /// `ptah.attachments.max_kb`: o tamanho maximo de cada anexo.
    #[env("PTAH_ATTACHMENTS_MAX_KB", default = 10240)]
    pub attachments_max_kb: u64,
    /// `ptah.attachments.mimes` (no PHP, a lista do arquivo de config): as extensoes aceitas, por virgula.
    #[env("PTAH_ATTACHMENTS_MIMES", default = "pdf,jpg,jpeg,png,webp,txt,csv,xlsx,xls,doc,docx,zip")]
    pub attachments_mimes: String,
}

impl PtahConfig {
    /// Os padroes do ptah (para os testes e para fora de uma requisicao).
    pub fn defaults() -> Self {
        Self {
            locale: "pt_BR".into(),
            logo: None,
            logo_dark: None,
            color_primary: PACKAGE_PRIMARY.into(),
            color_success: "#10b981".into(),
            color_danger: "#ef4444".into(),
            color_warn: "#f59e0b".into(),
            color_dark: "#1e293b".into(),
            responsive_cards: true,
            filter_panel: "accordion".into(),
            row_actions: "merged".into(),
            mask_presets: String::new(),
            export_disk: "local".into(),
            export_path: "ptah-exports".into(),
            export_ttl_hours: 48,
            export_async_max_rows: 0,
            form_draft: false,
            conflict_check: true,
            compare: false,
            attachments_disk: "local".into(),
            attachments_max_kb: 10240,
            attachments_mimes: crate::attachments::DEFAULT_MIMES.into(),
        }
    }

    /// O logo e a variante escura, como URL (`asset()` do PHP: um caminho relativo vira `/caminho`).
    pub fn brand_logos(&self) -> (Option<String>, Option<String>) {
        let logo = self.logo.as_deref().and_then(asset);
        // A variante escura sozinha nao vale: sem o logo claro a tela mostra a inicial.
        let dark = logo.as_ref().and(self.logo_dark.as_deref().and_then(asset));
        (logo, dark)
    }

    /// As cores validas, na ordem do PHP (`CssFramework::themeColors`). Um valor com algo que
    /// nao e de cor CSS (`;`, `{`, `<`...) fica de fora: ele iria cru para um `<style>`.
    pub fn theme_colors(&self) -> Vec<(&'static str, &str)> {
        [
            ("primary", self.color_primary.as_str()),
            ("success", self.color_success.as_str()),
            ("danger", self.color_danger.as_str()),
            ("warn", self.color_warn.as_str()),
            ("dark", self.color_dark.as_str()),
        ]
        .into_iter()
        .map(|(name, value)| (name, value.trim()))
        .filter(|(_, value)| is_css_color(value))
        .collect()
    }

    /// O host escolheu uma cor de marca (`AppearancePresets::brandIsCustom`): o destaque padrao
    /// vira `marca`, senao o `azul` do preset esconderia a cor dele.
    pub fn brand_is_custom(&self) -> bool {
        let primary = self.color_primary.trim().to_ascii_lowercase();
        !primary.is_empty() && primary != PACKAGE_PRIMARY && is_css_color(&primary)
    }
}

/// A config atual; fora de uma requisicao (testes), os padroes.
pub(crate) fn current() -> PtahConfig {
    if laravel::context::Context::current().is_none() {
        return PtahConfig::defaults();
    }
    laravel::config().section::<PtahConfig>().clone()
}

fn asset(raw: &str) -> Option<String> {
    let path = raw.trim();
    if path.is_empty() || path.contains(['"', '<', '>', ' ']) || path.to_ascii_lowercase().starts_with("javascript:") {
        return None;
    }
    if path.starts_with("http://") || path.starts_with("https://") || path.starts_with('/') {
        return Some(path.to_owned());
    }
    Some(format!("/{path}"))
}

/// Hex, `rgb(...)`, `hsl(...)`, `oklch(...)` ou um nome: so letras, numeros e `#(),.%/ -`.
fn is_css_color(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.chars().all(|c| c.is_ascii_alphanumeric() || "#(),.%/ -".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_vira_url() {
        let mut cfg = PtahConfig::defaults();
        assert_eq!(cfg.brand_logos(), (None, None));
        cfg.logo_dark = Some("img/escuro.svg".into());
        assert_eq!(cfg.brand_logos(), (None, None), "a escura sozinha nao vale");
        cfg.logo = Some("img/logo.svg".into());
        assert_eq!(cfg.brand_logos(), (Some("/img/logo.svg".into()), Some("/img/escuro.svg".into())));
        cfg.logo = Some("https://cdn.test/l.png".into());
        assert_eq!(cfg.brand_logos().0.as_deref(), Some("https://cdn.test/l.png"));
        cfg.logo = Some("javascript:alert(1)".into());
        assert_eq!(cfg.brand_logos(), (None, None));
    }

    #[test]
    fn cores_so_as_validas() {
        let mut cfg = PtahConfig::defaults();
        assert!(!cfg.brand_is_custom());
        cfg.color_primary = "#0d9488".into();
        cfg.color_danger = "red;}body{display:none".into();
        assert!(cfg.brand_is_custom());
        let colors = cfg.theme_colors();
        assert_eq!(colors[0], ("primary", "#0d9488"));
        assert!(!colors.iter().any(|(name, _)| *name == "danger"));
        cfg.color_primary = "oklch(0.6 0.2 250)".into();
        assert_eq!(cfg.theme_colors()[0].1, "oklch(0.6 0.2 250)");
        // O padrao do env e o mesmo do PHP.
        assert!(include_str!("settings.rs").contains("#[env(\"PTAH_COLOR_PRIMARY\", default = \"#5b21b6\")]"));
    }
}
