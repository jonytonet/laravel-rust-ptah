//! O documento HTML do ptah (os partials appearance-boot, theme-colors e o
//! errors/layout do ptah PHP), para o Laravel for Rust:
//!
//! - o middleware `share_document` (grupo `web`, depois da sessao) descobre a
//!   aparencia de quem pede a pagina — a salva em `user_preferences` para quem
//!   esta logado, senao o cookie `ptah_appearance` (o visitante na tela de
//!   login ve a ultima escolha) — e a divide com as views do pedido;
//! - as funcoes do MiniJinja que o `resources/views/app.html` (e as paginas de
//!   erro) chamam: `ptah_html_attributes()` no `<html>` e `ptah_head()` no
//!   `<head>`. O tema vem pintado no HTML: nada pisca antes do JS.
//!
//! So um documento (GET, sem `X-Inertia`, sem pedir JSON) paga a consulta: uma
//! visita do Inertia nao renderiza o `app.html`.

use laravel::cookie::Cookie;
use laravel::http::{Next, Request, Response, middleware};
use laravel::view::minijinja::{Environment, State, Value as View};
use serde_json::{Map, Value, json};

use crate::auth::appearance::{self, AXES};
use crate::auth::store::{self, UserRef};
use crate::lang::{self, Lang};
use crate::render::escape;
use crate::settings::{self, PtahConfig};

/// O cookie que espelha a aparencia para as telas sem login (o mesmo nome do ptah PHP).
pub const COOKIE: &str = "ptah_appearance";
/// O nome dos dados que o middleware divide com as views do pedido.
const SHARED: &str = "ptah_document";

/// O cookie com a aparencia ja conferida (1 ano no PHP; aqui `forever`, 400 dias), HttpOnly:
/// so o servidor le, para pintar a tela de login.
pub(crate) fn appearance_cookie(theme: &Map<String, Value>) -> Cookie {
    Cookie::new(COOKIE, cookie_value(theme)).forever()
}

/// O valor do cookie: o tema em JSON (o EncryptCookies do grupo `web` o cifra).
fn cookie_value(theme: &Map<String, Value>) -> String {
    Value::Object(theme.clone()).to_string()
}

/// A resposta com o cookie da aparencia salva do usuario, se ele salvou uma (o login a semeia).
pub(crate) async fn remember_appearance(response: Response, account: &UserRef) -> Response {
    match store::stored_theme(account).await {
        Ok(Some(theme)) => response.with_cookie(appearance_cookie(&theme)),
        _ => response,
    }
}

fn is_document(request: &Request) -> bool {
    matches!(request.method().as_str(), "GET" | "HEAD") && request.header("X-Inertia").is_none() && !request.wants_json()
}

/// A aparencia do pedido: a do banco (logado, com o modulo de auth), senao o cookie, senao o padrao.
async fn resolve(request: &Request) -> Map<String, Value> {
    if crate::auth::enabled() {
        if let Ok(Some(id)) = crate::shell::user_id(request).await {
            match store::stored_theme(&UserRef { id }).await {
                Ok(Some(theme)) => return theme,
                Ok(None) => {}
                // O banco fora do ar nao derruba a pagina (nem a de erro): vale o cookie.
                Err(error) => laravel::report(error),
            }
        }
    }
    // O cookie e do cliente: passa pela mesma lista fechada que o banco.
    let cookie = request.cookie(COOKIE).and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
    appearance::sanitize(cookie.as_ref())
}

/// O "Voltar" das paginas de erro: a pagina anterior deste site, se for outra.
fn previous(request: &Request) -> Option<String> {
    let referer = request.header("referer")?.to_owned();
    let origin = request.origin();
    let same_site = referer == origin || referer.starts_with(&format!("{origin}/"));
    (same_site && referer != request.full_url()).then_some(referer)
}

/// Divide a aparencia (e o "Voltar") com as views deste pedido.
#[middleware]
pub async fn share_document(request: Request, next: Next) -> Response {
    if is_document(&request) {
        let theme = resolve(&request).await;
        laravel::view::share(SHARED, json!({ "theme": theme, "back": previous(&request) }));
    }
    next.run(request).await
}

// ── O HTML ────────────────────────────────────────────────────────────────

/// Os atributos do `<html>`: o idioma, os seis `data-ptah-*` e, com o modo escuro salvo, a classe.
pub fn html_attributes(lang: Lang, theme: &Map<String, Value>) -> String {
    let mut out = format!("lang=\"{}\"", lang.html());
    for axis in AXES {
        let value = theme.get(axis).and_then(Value::as_str).unwrap_or_default();
        out.push_str(&format!(" data-ptah-{axis}=\"{}\"", escape(value)));
    }
    match theme.get("mode").and_then(Value::as_str) {
        Some("dark") => out.push_str(" data-ptah-mode=\"dark\" class=\"ptah-dark dark\" style=\"color-scheme: dark\""),
        Some("light") => out.push_str(" data-ptah-mode=\"light\""),
        _ => {}
    }
    out
}

/// O script que pinta claro/escuro antes do primeiro quadro (appearance-boot do PHP): o modo
/// do servidor vence e vai para o `localStorage`; sem ele, vale o que o navegador lembra.
pub fn boot_script(mode: Option<&str>, nonce: Option<&str>) -> String {
    let server = match mode {
        Some("dark") => "'dark'",
        Some("light") => "'light'",
        _ => "null",
    };
    let nonce = nonce.map(|n| format!(" nonce=\"{}\"", escape(n))).unwrap_or_default();
    format!(
        "<script{nonce}>(function(){{try{{var s={server},d;if(s==='dark'||s==='light'){{d=s==='dark';localStorage.setItem('ptah_dark_mode',d);}}\
         else{{d=localStorage.getItem('ptah_dark_mode')==='true';}}var h=document.documentElement;h.classList.toggle('ptah-dark',d);\
         h.classList.toggle('dark',d);h.style.colorScheme=d?'dark':'light';}}catch(e){{}}}})();</script>"
    )
}

/// Os tokens de aparencia (`/vendor/ptah/ptah-tokens.css`: o :root, o .ptah-dark e os presets
/// `html[data-ptah-*]` do ptah PHP) e as cores da marca (theme-colors do PHP), depois deles.
pub fn styles(cfg: &PtahConfig, tokens_url: &str, nonce: Option<&str>) -> String {
    let mut root = String::new();
    for (name, value) in cfg.theme_colors() {
        root.push_str(&format!("--color-{name}:{value};"));
        if name == "primary" {
            // Pela variavel: um preset de destaque que troca --color-primary leva os tons junto.
            root.push_str("--color-primary-light:color-mix(in srgb,var(--color-primary) 14%,#ffffff);");
            root.push_str("--color-primary-dark:color-mix(in srgb,var(--color-primary) 82%,#000000);");
        }
    }
    let nonce = nonce.map(|n| format!(" nonce=\"{}\"", escape(n))).unwrap_or_default();
    format!(
        "<link rel=\"stylesheet\" href=\"{}\"{nonce}><style id=\"ptah-theme-colors\"{nonce}>:root{{{root}}}</style>",
        escape(tokens_url)
    )
}

// ── As funcoes do MiniJinja ───────────────────────────────────────────────

/// A aparencia que o middleware dividiu; sem ela (uma view fora do grupo `web`), o padrao.
fn shared_theme(state: &State) -> Map<String, Value> {
    let raw = state.lookup(SHARED).and_then(|v| serde_json::to_value(&v).ok()).unwrap_or(Value::Null);
    appearance::sanitize(raw.get("theme"))
}

fn nonce() -> Option<String> {
    laravel::context::Context::current().and_then(|_| laravel::view::csp_nonce())
}

/// A folha dos tokens, servida pelo crate (`app.routing().assets("ptah", ...)`).
fn tokens_url() -> String {
    laravel::url::vendor_asset("ptah", "ptah-tokens.css")
}

fn home() -> String {
    crate::auth::options().home.clone()
}

/// `{{ ptah_html_attributes() }}`, `{{ ptah_head() }}`, `{{ ptah_styles() }}`,
/// `{{ ptah_t("chave") }}`, `{{ ptah_locale() }}`, `{{ ptah_home() }}` e `{{ ptah_back() }}`.
pub fn register(environment: &mut Environment<'static>) {
    environment.add_function("ptah_html_attributes", |state: &State| {
        View::from_safe_string(html_attributes(lang::current(), &shared_theme(state)))
    });
    environment.add_function("ptah_head", |state: &State| {
        let theme = shared_theme(state);
        let nonce = nonce();
        let mode = theme.get("mode").and_then(Value::as_str);
        View::from_safe_string(format!("{}{}", boot_script(mode, nonce.as_deref()), styles(&settings::current(), &tokens_url(), nonce.as_deref())))
    });
    environment.add_function("ptah_styles", || View::from_safe_string(styles(&settings::current(), &tokens_url(), nonce().as_deref())));
    environment.add_function("ptah_t", |key: &str| lang::t(key).to_owned());
    environment.add_function("ptah_locale", || lang::current().code());
    environment.add_function("ptah_home", home);
    environment.add_function("ptah_back", |state: &State| {
        state
            .lookup(SHARED)
            .and_then(|v| serde_json::to_value(&v).ok())
            .and_then(|v| v.get("back").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_else(home)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atributos_do_html() {
        let theme = appearance::sanitize(Some(&json!({ "mode": "dark", "accent": "verde", "density": "\"><script>" })));
        let attrs = html_attributes(Lang::PtBr, &theme);
        assert!(attrs.starts_with("lang=\"pt-BR\" data-ptah-light=\"puro\""));
        assert!(attrs.contains("data-ptah-accent=\"verde\"") && attrs.contains("data-ptah-density=\"confortavel\""));
        assert!(attrs.contains("class=\"ptah-dark dark\""));
        assert!(!attrs.contains("<script"));

        let light = html_attributes(Lang::En, &appearance::sanitize(None));
        assert!(light.starts_with("lang=\"en\"") && !light.contains("class=") && !light.contains("data-ptah-mode"));
    }

    #[test]
    fn script_e_estilos() {
        assert!(boot_script(Some("dark"), None).contains("var s='dark'"));
        assert!(boot_script(None, Some("abc")).starts_with("<script nonce=\"abc\">") && boot_script(None, None).contains("var s=null"));
        assert!(!boot_script(None, None).contains('"'), "aspas simples no script, como no PHP");

        let cfg = PtahConfig { color_primary: "#0d9488".into(), color_danger: "x;}</style>".into(), ..PtahConfig::defaults() };
        let css = styles(&cfg, "/vendor/ptah/ptah-tokens.css?id=1", None);
        assert!(css.starts_with("<link rel=\"stylesheet\" href=\"/vendor/ptah/ptah-tokens.css?id=1\">"));
        assert!(css.contains("--color-primary:#0d9488;"));
        assert!(!css.contains("x;}") && css.matches("</style>").count() == 1);
        // Os tokens que o @ptah-ui/kit le: o escuro e os presets de cada eixo.
        let tokens = include_str!("../public/ptah-tokens.css");
        assert!(tokens.contains(".ptah-dark {") && tokens.contains("--ptah-canvas"));
        for axis in AXES {
            for value in appearance::choices(axis, &PtahConfig::defaults()) {
                if axis == "density" || (axis == "fontsize" && *value == "normal") {
                    continue;
                }
                assert!(tokens.contains(&format!("[data-ptah-{axis}=\"{value}\"]")), "{axis}={value} sem CSS");
            }
        }
        assert!(tokens.contains("html[data-ptah-density=\"compacta\"]"));
    }

    #[test]
    fn cookie_da_aparencia() {
        let theme = appearance::sanitize(Some(&json!({ "mode": "dark" })));
        let back: Value = serde_json::from_str(&cookie_value(&theme)).unwrap();
        assert_eq!(appearance::sanitize(Some(&back)), theme);
    }
}
