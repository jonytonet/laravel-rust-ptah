//! `laravel ptah:install` — prepara o app para o ptah. Cada passo so age se
//! ainda nao estiver feito: rodar de novo nao estraga nada.
//!
//! Antes dele, uma linha no src/app.rs (os comandos de um pacote so existem
//! com o provider registrado):
//!
//! ```ignore
//! .with_providers(|providers| { providers.add(ptah::PtahServiceProvider::new()); })
//! ```

use std::fs;
use std::path::Path;
use std::process::Command;

use laravel::console::{Console, command};

use crate::forge::{CRUD_PAGE, CRUD_PAGE_V1, CRUD_PAGE_V2, CRUD_PAGE_V3, LAYOUT_FILE, LAYOUT_FILE_V1, SCREENS_FILE, append_once, write};

/// Prepara o app: provider ligado as telas e ao login do ptah, ptah_screens.rs, CSRF no layout, o layout do ptah, paginas Ptah/* (React ou Vue) e o @ptah-ui/kit.
#[command("ptah:install")]
pub async fn install(
    /// Nao roda o npm (instale o @ptah-ui/kit voce mesmo).
    #[arg(long)]
    skip_npm: bool,
    /// Sem o modulo de auth do ptah (login, 2FA, perfil): o app tem o seu.
    #[arg(long)]
    no_auth: bool,
    /// Instala o @ptah-ui/kit de um checkout local em vez do npm (ex.: ../ptah-ui).
    #[arg(long)]
    ui_path: Option<String>,
    /// O frontend: `react` (o do esqueleto) ou `vue` (troca a entrada para Inertia + Vue).
    #[arg(long)]
    stack: Option<String>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let root = std::env::current_dir()?;
    if !root.join("Cargo.toml").exists() || !root.join("src").join("app.rs").exists() {
        console.error("Rode o comando na raiz do app (onde ficam o Cargo.toml e o src/app.rs).");
        return Ok(1);
    }
    let vue = match stack.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None => crate::install_vue::is_vue(&root),
        Some("vue") => true,
        Some("react") => false,
        Some(other) => {
            console.error(format!("Stack desconhecida: `{other}`. Use react ou vue."));
            return Ok(1);
        }
    };
    if vue {
        console.info("Stack Vue: as paginas sao .vue, com o @ptah-ui/kit/vue.");
    }

    // 1. As telas.
    let screens = root.join("src").join("ptah_screens.rs");
    if screens.exists() {
        console.info("src/ptah_screens.rs ja existe.");
    } else {
        write(&screens, SCREENS_FILE)?;
        console.success("Criado: src/ptah_screens.rs");
    }
    append_once(&root.join("src").join("lib.rs"), "pub mod ptah_screens;\n", "mod ptah_screens;")?;

    // 2. O provider ligado as telas.
    match wire_provider(&root.join("src").join("app.rs"))? {
        Wire::Done => console.success("src/app.rs: PtahServiceProvider com as telas de src/ptah_screens.rs."),
        Wire::Already => console.info("src/app.rs ja registra as telas do ptah."),
        Wire::Manual => {
            console.warn("Nao achei onde registrar o provider no src/app.rs. Acrescente na cadeia do Application::configure():");
            console.line("    .with_providers(|providers| { providers.add(ptah::PtahServiceProvider::new().screens(crate::ptah_screens::screens())); })");
        }
    }

    // 2b. O modulo de auth: o provider com o usuario do app e as paginas
    // marcadas do ptah (login, redefinir senha) no with_auth.
    let app_rs = root.join("src").join("app.rs");
    if no_auth {
        console.info("Sem o modulo de auth (--no-auth).");
    } else if !root.join("src").join("models").join("user.rs").exists() {
        console.warn("Sem src/models/user.rs: o modulo de auth do ptah precisa do model User (ligue com .auth::<SeuUser>()).");
    } else {
        match wire_auth(&app_rs)? {
            Wire::Done => console.success("src/app.rs: PtahServiceProvider com .auth::<crate::models::User>()."),
            Wire::Already => console.info("src/app.rs ja liga o auth do ptah."),
            Wire::Manual => {
                console.warn("Nao achei o PtahServiceProvider no src/app.rs. Ligue o auth assim:");
                console.line("    ptah::PtahServiceProvider::new().auth::<crate::models::User>()");
            }
        }
        match wire_discover(&app_rs)? {
            Wire::Done => console.success("src/app.rs: auth.discover(\"ptah\") no with_auth (a pagina de login do ptah)."),
            Wire::Already => console.info("src/app.rs ja descobre as paginas do ptah."),
            Wire::Manual => {
                console.warn("Nao achei o .with_auth(...) no src/app.rs. Acrescente nele:");
                console.line("    auth.discover(\"ptah\");");
            }
        }
        let pages = root.join("resources").join("js").join("pages").join("Ptah");
        if !vue {
            for (name, content) in AUTH_PAGES {
                report(console, &format!("resources/js/pages/Ptah/{name}.tsx"), place(&pages.join(format!("{name}.tsx")), content, older_auth_page(name))?);
            }
        }
    }

    // 3. CSRF no layout: o frontend manda o token por este meta (HTTP sem TLS
    // nao tem Sec-Fetch-Site, e sem ele toda escrita da 419).
    let layout = root.join("resources").join("views").join("app.html");
    match add_csrf_meta(&layout)? {
        Some(true) => console.success("resources/views/app.html: <meta name=\"csrf-token\">."),
        Some(false) => console.info("resources/views/app.html ja tem o csrf-token."),
        None => console.warn("Sem resources/views/app.html: ponha <meta name=\"csrf-token\" content=\"{{ csrf_token() }}\"> no <head> do layout."),
    }
    // Os icones do menu (Boxicons, o mesmo conjunto do layout do ptah PHP).
    match add_head_line(&layout, "boxicons", BOXICONS)? {
        Some(true) => console.success("resources/views/app.html: os icones do menu (Boxicons)."),
        Some(false) => console.info("resources/views/app.html ja carrega os icones do menu."),
        None => console.warn(format!("Sem resources/views/app.html: ponha {BOXICONS} no <head> do layout.")),
    }

    // 3b. O tema salvo pintado no primeiro quadro: os atributos do <html> e o <head> do ptah.
    match add_html_attributes(&layout)? {
        Some(true) => console.success("resources/views/app.html: <html {{ ptah_html_attributes() }}> (idioma e aparencia salva)."),
        Some(false) => console.info("resources/views/app.html ja tem os atributos do ptah no <html>."),
        None => console.warn("Sem <html> em resources/views/app.html: ponha {{ ptah_html_attributes() }} na tag <html>."),
    }
    match add_head_line(&layout, "ptah_head(", PTAH_HEAD)? {
        Some(true) => console.success("resources/views/app.html: {{ ptah_head() }} (claro/escuro antes do JS, cores da marca)."),
        Some(false) => console.info("resources/views/app.html ja tem o {{ ptah_head() }}."),
        None => console.warn(format!("Sem resources/views/app.html: ponha {PTAH_HEAD} no fim do <head>.")),
    }

    // 3c. As paginas de erro (403, 404, 419, 429, 500, 503) com o tema de quem as ve.
    let errors = root.join("resources").join("views").join("errors");
    for status in ERROR_PAGES {
        let name = format!("resources/views/errors/{status}.html");
        report(console, &name, place(&errors.join(format!("{status}.html")), &error_page(status), &[])?);
    }
    let inertia = root.join("src").join("http").join("middleware").join("handle_inertia_requests.rs");
    match use_error_views(&inertia)? {
        Wire::Done => console.success("src/http/middleware/handle_inertia_requests.rs: error_page() -> None (os erros usam as views de resources/views/errors)."),
        Wire::Already => console.info("O HandleInertiaRequests ja deixa os erros com as views."),
        Wire::Manual => console.warn("O HandleInertiaRequests tem um error_page() proprio: as views de resources/views/errors so valem com ele devolvendo None."),
    }

    // 4. O layout (sidebar, barra do topo, menu pessoal) e a pagina de toda tela dentro dele.
    if vue {
        // A stack Vue: a entrada do frontend (app.ts, app.html, vite.config.ts) e as paginas .vue.
        crate::install_vue::convert_frontend(&root, console, skip_npm)?;
        crate::install_vue::place_pages(&root, console, !no_auth && root.join("src").join("models").join("user.rs").exists())?;
    }
    let layout = root.join("resources").join("js").join("ptah").join("layout.tsx");
    if !vue {
        report(console, "resources/js/ptah/layout.tsx", place(&layout, LAYOUT_FILE, &[LAYOUT_FILE_V1])?);
        let page = root.join("resources").join("js").join("pages").join("Ptah").join("Crud.tsx");
        report(console, "resources/js/pages/Ptah/Crud.tsx", place(&page, CRUD_PAGE, &[CRUD_PAGE_V3, CRUD_PAGE_V2, CRUD_PAGE_V1])?);
        // O painel de exportacoes (a exportacao em fila), em /ptah/exports.
        let exports = root.join("resources").join("js").join("pages").join("Ptah").join("Exports.tsx");
        report(console, "resources/js/pages/Ptah/Exports.tsx", place(&exports, EXPORTS_PAGE, &[])?);
        // As telas de administracao dos modulos de empresas e permissoes (so respondem com eles ligados).
        let admin = root.join("resources").join("js").join("pages").join("Ptah").join("Admin");
        for (name, component, extra) in ADMIN_PAGES {
            report(console, &format!("resources/js/pages/Ptah/Admin/{name}.tsx"), place(&admin.join(format!("{name}.tsx")), &admin_page(name, component, extra), &[&admin_page_v1(name, component, extra)])?);
        }
    }

    // 4b. O canal privado do sino (`ptah.notifications.{userId}`, so com
    // PTAH_NOTIFICATIONS_BROADCAST=true) no src/routes/channels.rs do app.
    let channels = root.join("src").join("routes").join("channels.rs");
    match wire_channels(&channels)? {
        Wire::Done => console.success("src/routes/channels.rs: ptah::notification_channels(channel) (o tempo real do sino)."),
        Wire::Already => console.info("src/routes/channels.rs ja registra o canal do sino."),
        Wire::Manual => console.info("Sem src/routes/channels.rs: com PTAH_NOTIFICATIONS_BROADCAST, chame ptah::notification_channels(channel) no routing.channels(...)."),
    }

    // 5. O frontend (@ptah-ui/kit).
    let package = fs::read_to_string(root.join("package.json")).unwrap_or_default();
    if package.contains(&format!("\"{OLD_UI_PACKAGE}\"")) {
        console.warn(format!("package.json ainda tem o {OLD_UI_PACKAGE} (o nome antigo do frontend): o pacote agora e o {UI_PACKAGE}. Depois do install, `npm uninstall {OLD_UI_PACKAGE}`."));
    }
    let stale = old_ui_imports(&root);
    if !stale.is_empty() {
        console.warn(format!("Importam o {OLD_UI_PACKAGE} (troque por {UI_PACKAGE}, mesmos subcaminhos): {}", stale.join(", ")));
    }
    if package.contains("\"@ptah-ui/kit\"") {
        console.info("package.json ja tem o @ptah-ui/kit.");
    } else if skip_npm {
        console.warn("Falta o frontend: npm install @ptah-ui/kit");
    } else {
        let spec = ui_path.clone().unwrap_or_else(|| "@ptah-ui/kit".to_owned());
        console.info(format!("npm install {spec} ..."));
        let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
        let status = Command::new(npm).args(["install", "--no-audit", "--no-fund", &spec]).current_dir(&root).status();
        match status {
            Ok(s) if s.success() => console.success(format!("@ptah-ui/kit instalado ({spec}).")),
            _ => console.warn(format!("O npm falhou: rode `npm install {spec}` voce mesmo.")),
        }
    }
    if let Some(path) = &ui_path {
        console.line(format!(
            "Checkout local: o Vite precisa ler fora do app. No vite.config.ts: server: {{ fs: {{ allow: ['.', '{path}'] }} }} e resolve: {{ dedupe: [{}] }}. O pacote e o build do checkout (dist/): rode `npm run build` nele antes e depois de cada mudanca.", if vue { "'vue'" } else { "'react', 'react-dom'" }
        ));
    }

    console.line("");
    console.line("Pronto. Agora:");
    console.line("  laravel migrate                                   (a tabela crud_configs)");
    console.line("  laravel ptah:forge Product --fields=\"name:string,price:decimal(10,2)\"");
    console.line("  laravel migrate && npm run build                  e abra /products");
    if no_auth {
        console.line("As telas exigem login (middleware Authenticate): o app precisa de uma pagina de login.");
    } else {
        console.line("Login do ptah em /login, perfil em /profile (laravel migrate cria as colunas do 2FA e user_preferences).");
    }

    Ok(0)
}

/// Os arquivos que o `ptah:install` escreve e atualiza (caminho relativo, arquivo, conteudo desta
/// versao, versoes anteriores): o `ptah:upgrade-check` os confere sem escrever nada.
pub(crate) fn generated_files(root: &Path) -> Vec<(String, std::path::PathBuf, String, Vec<String>)> {
    let mut out: Vec<(String, std::path::PathBuf, String, Vec<String>)> = Vec::new();
    let pages = root.join("resources").join("js").join("pages").join("Ptah");
    if root.join("src").join("models").join("user.rs").exists() {
        for (name, content) in AUTH_PAGES {
            out.push((format!("resources/js/pages/Ptah/{name}.tsx"), pages.join(format!("{name}.tsx")), content.to_owned(), older_auth_page(name).iter().map(|s| (*s).to_owned()).collect()));
        }
    }
    let errors = root.join("resources").join("views").join("errors");
    for status in ERROR_PAGES {
        out.push((format!("resources/views/errors/{status}.html"), errors.join(format!("{status}.html")), error_page(status), Vec::new()));
    }
    out.push(("resources/js/ptah/layout.tsx".into(), root.join("resources").join("js").join("ptah").join("layout.tsx"), LAYOUT_FILE.to_owned(), vec![LAYOUT_FILE_V1.to_owned()]));
    out.push(("resources/js/pages/Ptah/Crud.tsx".into(), pages.join("Crud.tsx"), CRUD_PAGE.to_owned(), vec![CRUD_PAGE_V3.to_owned(), CRUD_PAGE_V2.to_owned(), CRUD_PAGE_V1.to_owned()]));
    out.push(("resources/js/pages/Ptah/Exports.tsx".into(), pages.join("Exports.tsx"), EXPORTS_PAGE.to_owned(), Vec::new()));
    for (name, component, extra) in ADMIN_PAGES {
        out.push((format!("resources/js/pages/Ptah/Admin/{name}.tsx"), pages.join("Admin").join(format!("{name}.tsx")), admin_page(name, component, extra), vec![admin_page_v1(name, component, extra)]));
    }
    out
}

/// Como um arquivo gerado esta: None (nao existe), Some(Placed::Current|Upgraded|Edited) — o
/// `Upgraded` aqui quer dizer "e uma versao anterior, o install o atualizaria".
pub(crate) fn generated_state(path: &Path, content: &str, older: &[String]) -> Option<&'static str> {
    let raw = fs::read_to_string(path).ok()?;
    let current = normalized(&raw);
    Some(if current == normalized(content) && raw.contains(OLD_UI_PACKAGE) {
        "older"
    } else if current == normalized(content) {
        "current"
    } else if older.iter().any(|o| normalized(o) == current) {
        "older"
    } else {
        "edited"
    })
}

/// O que aconteceu com um arquivo do frontend.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Placed {
    Created,
    /// Era o de uma versao anterior, sem edicao: trocado pelo novo.
    Upgraded,
    Current,
    /// Ja existe e foi editado: fica como esta.
    Edited,
}

/// O pacote npm do frontend compartilhado (ptah-ui).
pub(crate) const UI_PACKAGE: &str = "@ptah-ui/kit";
/// O nome antigo (local, nunca publicado): uma pagina gerada com ele e uma versao anterior.
pub(crate) const OLD_UI_PACKAGE: &str = "@ptah/ui";

/// Para comparar com o que o ptah gerou: sem CRLF e com o nome antigo do pacote trocado pelo novo
/// (uma pagina nao editada que ainda importa o `@ptah/ui` conta como a versao gerada).
fn normalized(text: &str) -> String {
    text.replace("\r\n", "\n").replace(OLD_UI_PACKAGE, UI_PACKAGE)
}

/// Os arquivos de resources/js (fora node_modules) que ainda importam o pacote pelo nome antigo.
pub(crate) fn old_ui_imports(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if entry.file_name() != "node_modules" {
                    walk(&path, root, out);
                }
            } else if matches!(path.extension().and_then(|e| e.to_str()), Some("ts" | "tsx" | "js" | "jsx" | "vue"))
                && fs::read_to_string(&path).is_ok_and(|code| code.contains(&format!("'{OLD_UI_PACKAGE}")) || code.contains(&format!("\"{OLD_UI_PACKAGE}")))
            {
                out.push(path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(&root.join("resources").join("js"), root, &mut out);
    out.sort();
    out
}

/// Escreve `content` se o arquivo falta ou ainda e um dos `older` (nao editado).
pub(crate) fn place(path: &Path, content: &str, older: &[&str]) -> std::io::Result<Placed> {
    let Ok(raw) = fs::read_to_string(path) else {
        write(path, content)?;
        return Ok(Placed::Created);
    };
    let current = normalized(&raw);
    if current == normalized(content) {
        if raw.contains(OLD_UI_PACKAGE) {
            // A versao atual, so com o nome antigo do pacote: troca.
            write(path, content)?;
            return Ok(Placed::Upgraded);
        }
        return Ok(Placed::Current);
    }
    if older.iter().any(|old| normalized(old) == current) {
        write(path, content)?;
        return Ok(Placed::Upgraded);
    }
    Ok(Placed::Edited)
}

pub(crate) fn report(console: &mut Console, name: &str, placed: Placed) {
    match placed {
        Placed::Created => console.success(format!("Criado: {name}")),
        Placed::Upgraded => console.success(format!("Atualizado: {name} (a versao nova do ptah)")),
        Placed::Current => console.info(format!("{name} ja existe.")),
        Placed::Edited => {
            if name.starts_with("resources/js/pages/") && !name.ends_with("Login.tsx") {
                console.warn(format!("{name} foi editado: ficou como esta. Para o layout do ptah: `Pagina.layout = ptahLayout` (de resources/js/ptah/layout.tsx)."));
            } else {
                console.info(format!("{name} ja existe (editado)."));
            }
        }
    }
}

enum Wire {
    Done,
    Already,
    Manual,
}

fn wire_provider(app_rs: &Path) -> std::io::Result<Wire> {
    let code = fs::read_to_string(app_rs)?;
    if code.contains("ptah_screens::screens()") {
        return Ok(Wire::Already);
    }
    let with_screens = "ptah::PtahServiceProvider::new().screens(crate::ptah_screens::screens())";

    // A linha do README ja esta la: so liga as telas.
    if let Some(at) = code.find("ptah::PtahServiceProvider::new()") {
        let end = at + "ptah::PtahServiceProvider::new()".len();
        return write_back(app_rs, format!("{}{with_screens}{}", &code[..at], &code[end..]));
    }
    // Um with_providers do app: o ptah entra nele.
    if let Some(at) = code.find(".with_providers(|providers| {") {
        let end = at + ".with_providers(|providers| {".len();
        return write_back(app_rs, format!("{}\n            providers.add({with_screens});{}", &code[..end], &code[end..]));
    }
    // Senao, logo apos Application::configure().
    if let Some(at) = code.find("Application::configure()") {
        let end = at + "Application::configure()".len();
        let block = format!("\n        .with_providers(|providers| {{\n            providers.add({with_screens});\n        }})");
        return write_back(app_rs, format!("{}{block}{}", &code[..end], &code[end..]));
    }
    Ok(Wire::Manual)
}

/// `.auth::<crate::models::User>()` no PtahServiceProvider do app.
fn wire_auth(app_rs: &Path) -> std::io::Result<Wire> {
    let code = fs::read_to_string(app_rs)?;
    if code.contains(".auth::<") || code.contains(".auth_with::<") {
        return Ok(Wire::Already);
    }
    let new = "ptah::PtahServiceProvider::new()";
    let Some(at) = code.find(new) else { return Ok(Wire::Manual) };
    let end = at + new.len();
    write_back(app_rs, format!("{}.auth::<crate::models::User>(){}", &code[..end], &code[end..]))
}

/// `auth.discover("ptah")` no `with_auth` do app: um pacote nao marca as
/// paginas de login sozinho (so o app registra o guard e as paginas).
fn wire_discover(app_rs: &Path) -> std::io::Result<Wire> {
    let code = fs::read_to_string(app_rs)?;
    if code.contains(".discover(\"ptah\")") {
        return Ok(Wire::Already);
    }
    let Some(at) = code.find(".with_auth(|") else { return Ok(Wire::Manual) };
    let params = at + ".with_auth(|".len();
    let name: String = code[params..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    let Some(open) = code[params..].find('{').map(|i| params + i + 1) else { return Ok(Wire::Manual) };
    if name.is_empty() || name == "_" {
        return Ok(Wire::Manual);
    }
    write_back(app_rs, format!("{}
            {name}.discover(\"ptah\");{}", &code[..open], &code[open..]))
}

/// `ptah::notification_channels(channel);` no `routes(channel)` do `src/routes/channels.rs` (um
/// pacote nao registra canais sozinho: o `POST /broadcasting/auth` e um so, o do app).
fn wire_channels(path: &Path) -> std::io::Result<Wire> {
    let Ok(code) = fs::read_to_string(path) else { return Ok(Wire::Manual) };
    if code.contains("notification_channels(") {
        return Ok(Wire::Already);
    }
    let Some(at) = code.find("pub fn routes(") else { return Ok(Wire::Manual) };
    let params = at + "pub fn routes(".len();
    let name: String = code[params..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    let Some(open) = code[params..].find('{').map(|i| params + i + 1) else { return Ok(Wire::Manual) };
    if name.is_empty() || name == "_" {
        return Ok(Wire::Manual);
    }
    write_back(path, format!("{}
    // O sino do ptah em tempo real (PTAH_NOTIFICATIONS_BROADCAST=true): so o proprio usuario assina.
    ptah::notification_channels({name});{}", &code[..open], &code[open..]))
}

/// `.settings(crate::ptah_settings::settings())` no PtahServiceProvider do app.
fn wire_settings(app_rs: &Path) -> std::io::Result<Wire> {
    let code = fs::read_to_string(app_rs)?;
    if code.contains("ptah_settings::settings()") {
        return Ok(Wire::Already);
    }
    let new = "ptah::PtahServiceProvider::new()";
    let Some(at) = code.find(new) else { return Ok(Wire::Manual) };
    let end = at + new.len();
    write_back(app_rs, format!("{}.settings(crate::ptah_settings::settings()){}", &code[..end], &code[end..]))
}

/// `laravel ptah:settings:install`: a migration de `ptah_settings` no app (so se ainda nao tem
/// uma) e o `src/ptah_settings.rs` onde as configuracoes sao declaradas, ligado ao provider.
#[command("ptah:settings:install")]
pub async fn settings_install(console: &mut Console) -> laravel::Result<u8> {
    let root = std::env::current_dir()?;
    if !root.join("Cargo.toml").exists() || !root.join("src").join("app.rs").exists() {
        console.error("Rode o comando na raiz do app (onde ficam o Cargo.toml e o src/app.rs).");
        return Ok(1);
    }
    let dir = root.join("database").join("migrations");
    let existing = fs::read_dir(&dir).ok().and_then(|entries| {
        entries.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n.ends_with("_create_ptah_settings_table.rs"))
    });
    match existing {
        Some(name) => console.info(format!("Ja instalado: database/migrations/{name}")),
        None => {
            let name = format!("{}_create_ptah_settings_table.rs", crate::forge::next_migration_stamp(&dir));
            write(&dir.join(&name), crate::system_settings::MIGRATION)?;
            console.success(format!("Criado: database/migrations/{name}"));
        }
    }
    let defs = root.join("src").join("ptah_settings.rs");
    if defs.exists() {
        console.info("src/ptah_settings.rs ja existe.");
    } else {
        write(&defs, crate::system_settings::DEFINITIONS_FILE)?;
        console.success("Criado: src/ptah_settings.rs");
    }
    append_once(&root.join("src").join("lib.rs"), "pub mod ptah_settings;
", "mod ptah_settings;")?;
    match wire_settings(&root.join("src").join("app.rs"))? {
        Wire::Done => console.success("src/app.rs: PtahServiceProvider com .settings(crate::ptah_settings::settings())."),
        Wire::Already => console.info("src/app.rs ja liga as configuracoes de src/ptah_settings.rs."),
        Wire::Manual => {
            console.warn("Nao achei o PtahServiceProvider no src/app.rs. Ligue as configuracoes assim:");
            console.line("    ptah::PtahServiceProvider::new().settings(crate::ptah_settings::settings())");
        }
    }
    let page = root.join("resources").join("js").join("pages").join("Ptah").join("Admin").join("Settings.tsx");
    report(console, "resources/js/pages/Ptah/Admin/Settings.tsx", place(&page, &admin_page("Settings", "PtahSettings", ""), &[])?);
    console.line("");
    console.line("Agora:");
    console.line("  1. laravel migrate                         (a tabela ptah_settings)");
    console.line("  2. declare as configuracoes em src/ptah_settings.rs");
    console.line("  3. edite em /ptah-settings; leia com ptah::setting(&request, \"chave\")");
    Ok(0)
}

/// Escreve uma migration opt-in no app (so se ainda nao tem uma com o mesmo fim de nome): o
/// `ptah:history:install` / `ptah:attachments:install` do PHP (as migrations do pacote rodariam no
/// `migrate` de quem nao pediu; esta fica no app, revisada e rodada quando ele decidir).
fn install_migration(console: &mut Console, suffix: &str, code: &str) -> laravel::Result<bool> {
    let root = std::env::current_dir()?;
    if !root.join("Cargo.toml").exists() || !root.join("src").join("app.rs").exists() {
        console.error("Rode o comando na raiz do app (onde ficam o Cargo.toml e o src/app.rs).");
        return Ok(false);
    }
    let dir = root.join("database").join("migrations");
    let existing = fs::read_dir(&dir).ok().and_then(|entries| entries.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n.ends_with(suffix)));
    match existing {
        Some(name) => console.info(format!("Ja instalado: database/migrations/{name}")),
        None => {
            let name = format!("{}{suffix}", crate::forge::next_migration_stamp(&dir));
            write(&dir.join(&name), code)?;
            console.success(format!("Criado: database/migrations/{name}"));
        }
    }
    Ok(true)
}

/// `laravel ptah:history:install`: a migration de `ptah_record_history` no app (idempotente).
#[command("ptah:history:install")]
pub async fn history_install(console: &mut Console) -> laravel::Result<u8> {
    if !install_migration(console, "_create_ptah_record_history_table.rs", crate::history::MIGRATION)? {
        return Ok(1);
    }
    console.line("");
    console.line("Agora:");
    console.line("  1. laravel migrate");
    console.line("  2. .history() em cada ptah::Screen cuja tabela deve guardar o historico");
    console.line("  O formulario da tela mostra entao o botao Historico.");
    Ok(0)
}

/// `laravel ptah:attachments:install`: a migration de `ptah_attachments` no app (idempotente).
#[command("ptah:attachments:install")]
pub async fn attachments_install(console: &mut Console) -> laravel::Result<u8> {
    if !install_migration(console, "_create_ptah_attachments_table.rs", crate::attachments::MIGRATION)? {
        return Ok(1);
    }
    console.line("");
    console.line("Agora:");
    console.line("  1. laravel migrate");
    console.line("  2. .attachments() em cada ptah::Screen que recebe arquivos");
    console.line("  Os arquivos vao para o disco PTAH_ATTACHMENTS_DISK (padrao: local, privado).");
    Ok(0)
}

fn write_back(path: &Path, code: String) -> std::io::Result<Wire> {
    write(path, &code)?;
    Ok(Wire::Done)
}

const BOXICONS: &str = "<link href=\"https://unpkg.com/boxicons@2.1.4/css/boxicons.min.css\" rel=\"stylesheet\">";

/// Uma linha no fim do `<head>`, se nada com `marker` estiver la (Some(true): acrescentou).
fn add_head_line(layout: &Path, marker: &str, line: &str) -> std::io::Result<Option<bool>> {
    let Ok(html) = fs::read_to_string(layout) else { return Ok(None) };
    if html.contains(marker) {
        return Ok(Some(false));
    }
    let Some(at) = html.find("</head>") else { return Ok(None) };
    let indent = "    ";
    // A linha entra antes do </head>, na indentacao do resto do <head>.
    let head = html[..at].trim_end();
    write(layout, &format!("{head}\n{indent}{indent}{line}\n{indent}{}", &html[at..]))?;
    Ok(Some(true))
}

/// Some(true): acrescentou; Some(false): ja tinha; None: sem o arquivo.
fn add_csrf_meta(layout: &Path) -> std::io::Result<Option<bool>> {
    let Ok(html) = fs::read_to_string(layout) else { return Ok(None) };
    if html.contains("name=\"csrf-token\"") {
        return Ok(Some(false));
    }
    let meta = "<meta name=\"csrf-token\" content=\"{{ csrf_token() }}\">";
    let updated = if let Some(at) = html.find("<meta name=\"viewport\"") {
        let end = at + html[at..].find('>').map_or(0, |i| i + 1);
        format!("{}\n        {meta}{}", &html[..end], &html[end..])
    } else if let Some(at) = html.find("<head>") {
        let end = at + "<head>".len();
        format!("{}\n        {meta}{}", &html[..end], &html[end..])
    } else {
        return Ok(None);
    };
    write(layout, &updated)?;
    Ok(Some(true))
}

/// O `<head>` do ptah: o script que pinta claro/escuro e as cores (no fim do `<head>`, depois do CSS).
const PTAH_HEAD: &str = "{{ ptah_head() }}";

/// `{{ ptah_html_attributes() }}` na tag `<html>`, no lugar do `lang` fixo (Some(true): mudou).
fn add_html_attributes(layout: &Path) -> std::io::Result<Option<bool>> {
    let Ok(html) = fs::read_to_string(layout) else { return Ok(None) };
    if html.contains("ptah_html_attributes(") {
        return Ok(Some(false));
    }
    let Some(at) = html.find("<html") else { return Ok(None) };
    let Some(close) = html[at..].find('>').map(|i| at + i) else { return Ok(None) };
    // O lang vem do ptah (PTAH_LOCALE): o fixo do esqueleto sai; o resto da tag fica.
    let mut attrs = html[at + "<html".len()..close].to_owned();
    if let Some(lang) = attrs.find("lang=\"") {
        let end = attrs[lang + 6..].find('"').map_or(attrs.len(), |i| lang + 6 + i + 1);
        attrs.replace_range(lang..end, "");
    }
    let attrs = attrs.split_whitespace().collect::<Vec<_>>().join(" ");
    let tag = if attrs.is_empty() {
        "<html {{ ptah_html_attributes() }}>".to_owned()
    } else {
        format!("<html {attrs} {{{{ ptah_html_attributes() }}}}>")
    };
    write(layout, &format!("{}{tag}{}", &html[..at], &html[close + 1..]))?;
    Ok(Some(true))
}

/// As paginas de administracao (os modulos de empresas e permissoes): o nome do arquivo, a tela do
/// @ptah-ui/kit e o que mais ela recebe.
pub(crate) const ADMIN_PAGES: [(&str, &str, &str); 10] = [
    ("Companies", "PtahCompanies", ""),
    ("Departments", "PtahDepartments", ""),
    ("Roles", "PtahRoles", ""),
    ("Pages", "PtahPages", ""),
    ("Users", "PtahUserPermissions", ""),
    ("Audit", "PtahAudit", ""),
    ("PermissionGuide", "PtahPermissionGuide", ""),
    // As configuracoes do sistema (`/ptah-settings`; sem modulo, como no PHP).
    ("Settings", "PtahSettings", ""),
    // F4-B: o admin do menu (`/ptah-menu`, com o modulo de menu).
    ("Menu", "PtahMenuAdmin", ""),
    // F5-B: os provedores do assistente de IA (`/ptah-ai/models`, com PTAH_MODULE_AI_AGENT).
    ("AiModels", "PtahAiModels", ""),
];

/// Uma pagina de administracao: a tela do @ptah-ui/kit dentro do layout do ptah (a tela ja traz o
/// proprio titulo; o da aba vem do `title` da pagina).
pub(crate) fn admin_page(name: &str, component: &str, extra: &str) -> String {
    format!(
        "// Uma tela de administracao do ptah (laravel-rust-ptah): {component} do @ptah-ui/kit, no layout do ptah.\n\
         // Gerado por `ptah:install`; pode editar. So responde com o modulo ligado (PTAH_MODULE_COMPANY /\n\
         // PTAH_MODULE_PERMISSIONS); o servidor confere quem pode abrir.\n\
         import {{ {component} }} from '@ptah-ui/kit/react';\n\
         import {{ ptahLayout }} from '../../../ptah/layout';\n\
         \n\
         export default function {name}({{ title, locale }}: {{ title?: string; locale?: string }}) {{\n\
         \x20   if (typeof document !== 'undefined' && title) {{\n\
         \x20       document.title = title;\n\
         \x20   }}\n\
         \n\
         \x20   return <{component} locale={{locale}}{extra} />;\n\
         }}\n\
         \n\
         {name}.layout = ptahLayout;\n"
    )
}

/// A primeira versao (com o `PtahPageHead`, que repetia o titulo da tela): atualizada se intocada.
pub(crate) fn admin_page_v1(name: &str, component: &str, extra: &str) -> String {
    format!(
        "// Uma tela de administracao do ptah (laravel-rust-ptah): {component} do @ptah-ui/kit, no layout do ptah.\n\
         // Gerado por `ptah:install`; pode editar. So responde com o modulo ligado (PTAH_MODULE_COMPANY /\n\
         // PTAH_MODULE_PERMISSIONS); o servidor confere quem pode abrir.\n\
         import {{ {component}, PtahPageHead }} from '@ptah-ui/kit/react';\n\
         import {{ ptahLayout }} from '../../../ptah/layout';\n\
         \n\
         export default function {name}({{ title, locale }}: {{ title?: string; locale?: string }}) {{\n\
         \x20   return (\n\
         \x20       <>\n\
         \x20           {{title && <PtahPageHead title={{title}} />}}\n\
         \x20           <{component} locale={{locale}}{extra} />\n\
         \x20       </>\n\
         \x20   );\n\
         }}\n\
         \n\
         {name}.layout = ptahLayout;\n"
    )
}

/// Os status com pagina de erro do ptah (os mesmos do PHP).
/// A pagina `/ptah/exports`: o painel de exportacoes do @ptah-ui/kit dentro do layout.
pub(crate) const EXPORTS_PAGE: &str = r#"// O painel de exportacoes do ptah (laravel-rust-ptah): os arquivos da exportacao em fila
// (exportConfig.asyncExport) de quem esta logado, com o download e a remocao. Gerado por
// `ptah:install`; pode editar. Ponha o link no menu: MenuItem::link("Exportacoes", "/ptah/exports").
// O titulo ("Exportacoes") ja vem no cabecalho do painel.
import { PtahExportsPanel } from '@ptah-ui/kit/react';
import { ptahLayout } from '../../ptah/layout';

export default function Exports({ locale }: { locale?: string }) {
    return <PtahExportsPanel locale={locale} />;
}

Exports.layout = ptahLayout;
"#;

const ERROR_PAGES: [u16; 6] = [403, 404, 419, 429, 500, 503];

/// `resources/views/errors/{status}.html`: o layout do ptah (`ptah::errors.layout`).
fn error_page(status: u16) -> String {
    format!(
        "{{# A pagina {status} do ptah (laravel-rust-ptah), com o tema de quem a ve. Gerado por `ptah:install`; pode editar:\n   \
         os blocos glyph, title, body, actions e reference trocam cada parte. #}}\n{{% extends \"ptah::errors.layout\" %}}\n"
    )
}

/// O `error_page()` do HandleInertiaRequests de um app novo (`Some("Error")`) vira `None`: com ele,
/// o componente Inertia `Error` toma o lugar das views de erro em toda rota `web`.
fn use_error_views(path: &Path) -> std::io::Result<Wire> {
    let Ok(code) = fs::read_to_string(path) else { return Ok(Wire::Already) };
    let code = normalized(&code);
    if !code.contains("fn error_page(") || code.contains(ERROR_VIEWS) {
        return Ok(Wire::Already);
    }
    if !code.contains(STOCK_ERROR_PAGE) {
        return Ok(Wire::Manual);
    }
    write_back(path, code.replacen(STOCK_ERROR_PAGE, ERROR_VIEWS, 1))
}

/// O `error_page()` do esqueleto do `laravel new`.
const STOCK_ERROR_PAGE: &str = "    fn error_page(&self) -> Option<&str> {\n        Some(\"Error\")\n    }";

const ERROR_VIEWS: &str = "    // As paginas de erro sao as views de resources/views/errors (as do ptah, com o tema do\n    \
// usuario; o `ptah:install` trocou o Some(\"Error\") do esqueleto). Para o componente\n    \
// Inertia `Error` de volta: Some(\"Error\").\n    \
fn error_page(&self) -> Option<&str> {\n        None\n    }";

/// As paginas do modulo de auth (Inertia): cada uma e a tela do @ptah-ui/kit.
/// `answers` e a resposta do `GET auth/config` que a pagina ja trouxe.
const AUTH_PAGES: [(&str, &str); 6] = [
    ("Login", LOGIN_PAGE),
    ("ForgotPassword", FORGOT_PAGE),
    ("TwoFactor", TWO_FACTOR_PAGE),
    ("ResetPassword", RESET_PAGE),
    ("Profile", PROFILE_PAGE),
    // F4-B: o `/dashboard` generico (os widgets do provider).
    ("Dashboard", DASHBOARD_PAGE),
];

const DASHBOARD_PAGE: &str = r#"// O dashboard (laravel-rust-ptah): os widgets declarados no provider (ptah::Widget), ou os quatro
// cards padrao. Gerado por `ptah:install`; pode editar. locale: o idioma do servidor (PTAH_LOCALE).
import { PtahDashboard } from '@ptah-ui/kit/react';
import { ptahLayout } from '../../ptah/layout';

export default function Dashboard({ title, locale }: { title?: string; locale?: string }) {
    if (typeof document !== 'undefined' && title) {
        document.title = title;
    }

    return <PtahDashboard locale={locale} />;
}

Dashboard.layout = ptahLayout;
"#;

const LOGIN_PAGE_V1: &str = r#"// O login do ptah (laravel-rust-ptah). Gerado por `ptah:install`; pode editar.
// A tela e o PtahLogin do @ptah-ui/kit; as regras sao do servidor (/ptah/api/auth).
import { useState } from 'react';
import { PtahLogin, preloadAnswers } from '@ptah-ui/kit/react';
import '@ptah-ui/kit/ui.css';

export default function Page({ answers }: { answers?: unknown }) {
    // A resposta do GET auth/config que a pagina trouxe (o aviso e o status valem uma vez).
    useState(() => preloadAnswers(answers));

    return <PtahLogin locale="pt_BR" />;
}
"#;

const FORGOT_PAGE_V1: &str = r#"// O esqueci a senha do ptah (laravel-rust-ptah). Gerado por `ptah:install`; pode editar.
// A tela e o PtahForgotPassword do @ptah-ui/kit; as regras sao do servidor (/ptah/api/auth).
import { useState } from 'react';
import { PtahForgotPassword, preloadAnswers } from '@ptah-ui/kit/react';
import '@ptah-ui/kit/ui.css';

export default function Page({ answers }: { answers?: unknown }) {
    // A resposta do GET auth/config que a pagina trouxe (o aviso e o status valem uma vez).
    useState(() => preloadAnswers(answers));

    return <PtahForgotPassword locale="pt_BR" />;
}
"#;

const TWO_FACTOR_PAGE_V1: &str = r#"// O codigo do 2FA do ptah (laravel-rust-ptah). Gerado por `ptah:install`; pode editar.
// A tela e o PtahTwoFactor do @ptah-ui/kit; as regras sao do servidor (/ptah/api/auth).
import { useState } from 'react';
import { PtahTwoFactor, preloadAnswers } from '@ptah-ui/kit/react';
import '@ptah-ui/kit/ui.css';

export default function Page({ answers }: { answers?: unknown }) {
    // A resposta do GET auth/config que a pagina trouxe (o aviso e o status valem uma vez).
    useState(() => preloadAnswers(answers));

    return <PtahTwoFactor locale="pt_BR" />;
}
"#;

const RESET_PAGE_V1: &str = r#"// Redefinir a senha (laravel-rust-ptah). Gerado por `ptah:install`; pode editar.
import { useState } from 'react';
import { PtahResetPassword, preloadAnswers } from '@ptah-ui/kit/react';
import '@ptah-ui/kit/ui.css';

export default function ResetPassword({ token, email, answers }: { token: string; email?: string; answers?: unknown }) {
    useState(() => preloadAnswers(answers));

    return <PtahResetPassword token={token} email={email ?? ''} locale="pt_BR" />;
}
"#;

const PROFILE_PAGE_V2: &str = r#"// O perfil de quem esta logado (laravel-rust-ptah), dentro do layout do ptah.
// Gerado por `ptah:install`; pode editar. Sair fica na barra do topo.
import { useMemo } from 'react';
import { PtahApi, PtahPageHead, PtahProfile, words } from '@ptah-ui/kit/react';
import { ptahLayout } from '../../ptah/layout';

export default function Profile() {
    const api = useMemo(() => new PtahApi(), []);
    const t = words('pt_BR');

    return (
        <>
            <PtahPageHead title={t.profileTitle} subtitle={t.profileSubtitle} />
            <PtahProfile api={api} locale="pt_BR" />
        </>
    );
}

Profile.layout = ptahLayout;
"#;

const LOGIN_PAGE: &str = r#"// O login do ptah (laravel-rust-ptah). Gerado por `ptah:install`; pode editar.
// A tela e o PtahLogin do @ptah-ui/kit; as regras sao do servidor (/ptah/api/auth).
// locale: o idioma do servidor (PTAH_LOCALE).
import { useState } from 'react';
import { PtahLogin, preloadAnswers } from '@ptah-ui/kit/react';
import '@ptah-ui/kit/ui.css';

export default function Page({ answers, locale }: { answers?: unknown; locale?: string }) {
    // A resposta do GET auth/config que a pagina trouxe (o aviso e o status valem uma vez).
    useState(() => preloadAnswers(answers));

    return <PtahLogin locale={locale} />;
}
"#;

const FORGOT_PAGE: &str = r#"// O esqueci a senha do ptah (laravel-rust-ptah). Gerado por `ptah:install`; pode editar.
// A tela e o PtahForgotPassword do @ptah-ui/kit; as regras sao do servidor (/ptah/api/auth).
// locale: o idioma do servidor (PTAH_LOCALE).
import { useState } from 'react';
import { PtahForgotPassword, preloadAnswers } from '@ptah-ui/kit/react';
import '@ptah-ui/kit/ui.css';

export default function Page({ answers, locale }: { answers?: unknown; locale?: string }) {
    // A resposta do GET auth/config que a pagina trouxe (o aviso e o status valem uma vez).
    useState(() => preloadAnswers(answers));

    return <PtahForgotPassword locale={locale} />;
}
"#;

const TWO_FACTOR_PAGE: &str = r#"// O codigo do 2FA do ptah (laravel-rust-ptah). Gerado por `ptah:install`; pode editar.
// A tela e o PtahTwoFactor do @ptah-ui/kit; as regras sao do servidor (/ptah/api/auth).
// locale: o idioma do servidor (PTAH_LOCALE).
import { useState } from 'react';
import { PtahTwoFactor, preloadAnswers } from '@ptah-ui/kit/react';
import '@ptah-ui/kit/ui.css';

export default function Page({ answers, locale }: { answers?: unknown; locale?: string }) {
    // A resposta do GET auth/config que a pagina trouxe (o aviso e o status valem uma vez).
    useState(() => preloadAnswers(answers));

    return <PtahTwoFactor locale={locale} />;
}
"#;

const RESET_PAGE: &str = r#"// Redefinir a senha (laravel-rust-ptah). Gerado por `ptah:install`; pode editar.
// locale: o idioma do servidor (PTAH_LOCALE).
import { useState } from 'react';
import { PtahResetPassword, preloadAnswers } from '@ptah-ui/kit/react';
import '@ptah-ui/kit/ui.css';

export default function ResetPassword({ token, email, answers, locale }: { token: string; email?: string; answers?: unknown; locale?: string }) {
    useState(() => preloadAnswers(answers));

    return <PtahResetPassword token={token} email={email ?? ''} locale={locale} />;
}
"#;

const PROFILE_PAGE: &str = r#"// O perfil de quem esta logado (laravel-rust-ptah), dentro do layout do ptah.
// Gerado por `ptah:install`; pode editar. Sair fica na barra do topo.
// locale: o idioma do servidor (PTAH_LOCALE).
import { useMemo } from 'react';
import { PtahApi, PtahPageHead, PtahProfile, words } from '@ptah-ui/kit/react';
import { ptahLayout } from '../../ptah/layout';

export default function Profile({ locale }: { locale?: string }) {
    const api = useMemo(() => new PtahApi(), []);
    const t = words(locale);

    return (
        <>
            <PtahPageHead title={t.profileTitle} subtitle={t.profileSubtitle} />
            <PtahProfile api={api} locale={locale} />
        </>
    );
}

Profile.layout = ptahLayout;
"#;

/// As versoes anteriores de cada pagina do auth (o idioma fixo em pt_BR; o perfil sem layout):
/// o `ptah:install` troca pela nova se o arquivo ainda e uma delas.
fn older_auth_page(name: &str) -> &'static [&'static str] {
    match name {
        "Login" => &[LOGIN_PAGE_V1],
        "ForgotPassword" => &[FORGOT_PAGE_V1],
        "TwoFactor" => &[TWO_FACTOR_PAGE_V1],
        "ResetPassword" => &[RESET_PAGE_V1],
        "Profile" => &[PROFILE_PAGE_V2, PROFILE_PAGE_V1],
        _ => &[],
    }
}


/// O `Profile.tsx` das versoes sem layout: o `ptah:install` troca pelo novo se nao foi editado.
const PROFILE_PAGE_V1: &str = r#"// O perfil de quem esta logado (laravel-rust-ptah). Gerado por `ptah:install`; pode editar.
import { useMemo } from 'react';
import { PtahApi, PtahProfile } from '@ptah-ui/kit/react';
import '@ptah-ui/kit/ui.css';

export default function Profile() {
    const api = useMemo(() => new PtahApi(), []);
    const logout = async () => {
        const answer = await api.logout();
        window.location.assign(answer.redirect ?? '/login');
    };

    return (
        <main style={{ padding: 24, maxWidth: 960, margin: '0 auto' }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 16 }}>
                <h1 style={{ fontSize: 20, fontWeight: 600 }}>Meu perfil</h1>
                <button type="button" onClick={() => void logout()}>
                    Sair
                </button>
            </div>
            <PtahProfile api={api} locale="pt_BR" />
        </main>
    );
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str, content: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ptah-install-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn provider_e_ligado_nos_tres_formatos() {
        let readme = temp("a.rs", "Application::configure()\n        .with_providers(|providers| {\n            providers.add(ptah::PtahServiceProvider::new());\n        })\n");
        assert!(matches!(wire_provider(&readme).unwrap(), Wire::Done));
        assert!(fs::read_to_string(&readme).unwrap().contains("ptah::PtahServiceProvider::new().screens(crate::ptah_screens::screens())"));
        assert!(matches!(wire_provider(&readme).unwrap(), Wire::Already));

        let other = temp("b.rs", "Application::configure()\n        .with_providers(|providers| {\n            providers.add(Outro);\n        })\n");
        wire_provider(&other).unwrap();
        let code = fs::read_to_string(&other).unwrap();
        assert!(code.contains("providers.add(Outro)") && code.contains("ptah_screens::screens()"));

        let bare = temp("c.rs", "pub fn configure() -> ApplicationBuilder {\n    Application::configure()\n        .with_migrations(x)\n}\n");
        wire_provider(&bare).unwrap();
        assert!(fs::read_to_string(&bare).unwrap().contains(".with_providers(|providers| {"));
    }

    #[test]
    fn canal_do_sino_e_configuracoes_ligados_uma_vez() {
        let channels = temp("channels.rs", "use laravel::broadcast::Channels;

pub fn routes(channel: &mut Channels) {
    channel.private(\"example-channel\", async || true);
}
");
        assert!(matches!(wire_channels(&channels).unwrap(), Wire::Done));
        let code = fs::read_to_string(&channels).unwrap();
        assert!(code.contains("pub fn routes(channel: &mut Channels) {
    // O sino do ptah em tempo real"), "{code}");
        assert!(code.contains("    ptah::notification_channels(channel);
    channel.private("), "{code}");
        assert!(matches!(wire_channels(&channels).unwrap(), Wire::Already));
        assert!(matches!(wire_channels(&channels.with_file_name("nao-existe.rs")).unwrap(), Wire::Manual));

        let app = temp("settings-app.rs", "providers.add(ptah::PtahServiceProvider::new().screens(crate::ptah_screens::screens()));");
        assert!(matches!(wire_settings(&app).unwrap(), Wire::Done));
        assert!(fs::read_to_string(&app).unwrap().contains("ptah::PtahServiceProvider::new().settings(crate::ptah_settings::settings()).screens("));
        assert!(matches!(wire_settings(&app).unwrap(), Wire::Already));
    }

    #[test]
    fn auth_e_ligado_uma_vez() {
        let app = temp(
            "auth.rs",
            "Application::configure()
        .with_providers(|providers| {
            providers.add(
                ptah::PtahServiceProvider::new()
                    .screens(crate::ptah_screens::screens()),
            );
        })
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
",
        );
        assert!(matches!(wire_auth(&app).unwrap(), Wire::Done));
        assert!(matches!(wire_discover(&app).unwrap(), Wire::Done));
        let code = fs::read_to_string(&app).unwrap();
        assert!(code.contains("ptah::PtahServiceProvider::new().auth::<crate::models::User>()
                    .screens("));
        assert!(code.contains(".with_auth(|auth, _| {
            auth.discover(\"ptah\");
            auth.session::<"));
        // De novo: nada muda.
        assert!(matches!(wire_auth(&app).unwrap(), Wire::Already));
        assert!(matches!(wire_discover(&app).unwrap(), Wire::Already));
        assert_eq!(fs::read_to_string(&app).unwrap(), code);
        assert_eq!(code.matches(".auth::<").count(), 1);

        let custom = temp("auth2.rs", "ptah::PtahServiceProvider::new().auth_with::<User>(o)
.with_auth(|a, _| { a.session::<X>(); })
");
        assert!(matches!(wire_auth(&custom).unwrap(), Wire::Already));
        assert!(matches!(wire_discover(&custom).unwrap(), Wire::Done));
        assert!(fs::read_to_string(&custom).unwrap().contains("a.discover(\"ptah\");"));

        let none = temp("auth3.rs", "Application::configure()
");
        assert!(matches!(wire_auth(&none).unwrap(), Wire::Manual));
        assert!(matches!(wire_discover(&none).unwrap(), Wire::Manual));
    }

    #[test]
    fn paginas_do_auth() {
        let names: Vec<&str> = AUTH_PAGES.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, ["Login", "ForgotPassword", "TwoFactor", "ResetPassword", "Profile", "Dashboard"]);
        assert!(LOGIN_PAGE.contains("<PtahLogin locale={locale} />") && LOGIN_PAGE.contains("preloadAnswers(answers)"));
        // O idioma vem do servidor: nenhuma pagina nova fixa o pt_BR.
        for page in [LOGIN_PAGE, FORGOT_PAGE, TWO_FACTOR_PAGE, RESET_PAGE, PROFILE_PAGE, CRUD_PAGE, EXPORTS_PAGE, LAYOUT_FILE] {
            assert!(!page.contains("'pt_BR'") && !page.contains("\"pt_BR\""));
        }
        assert!(RESET_PAGE.contains("token={token}"));
        assert!(PROFILE_PAGE.contains("<PtahProfile api={api}"));
        // O perfil vem dentro do layout; login, esqueci, 2FA e redefinir, sem.
        assert!(PROFILE_PAGE.contains("Profile.layout = ptahLayout;"));
        for page in [LOGIN_PAGE, FORGOT_PAGE, TWO_FACTOR_PAGE, RESET_PAGE] {
            assert!(!page.contains("ptahLayout"));
        }
        assert!(CRUD_PAGE.contains("Crud.layout = ptahLayout;") && CRUD_PAGE.contains("from '../../ptah/layout'"));
        // O painel de exportacoes, dentro do layout, com o idioma do servidor.
        assert!(EXPORTS_PAGE.contains("Exports.layout = ptahLayout;") && EXPORTS_PAGE.contains("<PtahExportsPanel locale={locale} />"));
        assert!(LAYOUT_FILE.contains("export const ptahLayout") && LAYOUT_FILE.contains("router.visit(url"));
        assert!(LAYOUT_FILE.contains("setNavigationHandler(visitPtah)"));
    }

    #[test]
    fn paginas_antigas_sao_atualizadas_e_editadas_ficam() {
        let crud = temp("Crud.tsx", &CRUD_PAGE_V1.replace('\n', "\r\n"));
        assert_eq!(place(&crud, CRUD_PAGE, &[CRUD_PAGE_V1]).unwrap(), Placed::Upgraded);
        assert_eq!(fs::read_to_string(&crud).unwrap(), CRUD_PAGE);
        // De novo: nada muda.
        assert_eq!(place(&crud, CRUD_PAGE, &[CRUD_PAGE_V1]).unwrap(), Placed::Current);

        let edited = temp("Profile.tsx", "// minha versao\n");
        assert_eq!(place(&edited, PROFILE_PAGE, &[PROFILE_PAGE_V1]).unwrap(), Placed::Edited);
        assert_eq!(fs::read_to_string(&edited).unwrap(), "// minha versao\n");

        let missing = std::env::temp_dir().join(format!("ptah-install-{}-new", std::process::id())).join("ptah").join("layout.tsx");
        let _ = fs::remove_file(&missing);
        assert_eq!(place(&missing, LAYOUT_FILE, &[]).unwrap(), Placed::Created);
        assert_eq!(place(&missing, LAYOUT_FILE, &[]).unwrap(), Placed::Current);
    }

    #[test]
    fn paginas_com_o_nome_antigo_do_pacote_sao_atualizadas() {
        assert!(CRUD_PAGE.contains("from '@ptah-ui/kit/react'") && !CRUD_PAGE.contains(OLD_UI_PACKAGE));
        // A pagina desta versao, gerada quando o pacote ainda era @ptah/ui: e trocada.
        let atual = temp("CrudOld.tsx", &CRUD_PAGE.replace(UI_PACKAGE, OLD_UI_PACKAGE));
        assert_eq!(generated_state(&atual, CRUD_PAGE, &[]), Some("older"));
        assert_eq!(place(&atual, CRUD_PAGE, &[]).unwrap(), Placed::Upgraded);
        assert_eq!(fs::read_to_string(&atual).unwrap(), CRUD_PAGE);
        assert_eq!(generated_state(&atual, CRUD_PAGE, &[]), Some("current"));
        // Uma versao anterior com o nome antigo tambem.
        let v1 = temp("CrudOldV1.tsx", &CRUD_PAGE_V1.replace(UI_PACKAGE, OLD_UI_PACKAGE));
        assert_eq!(place(&v1, CRUD_PAGE, &[CRUD_PAGE_V1]).unwrap(), Placed::Upgraded);
        // Editada com o nome antigo: fica, e o install/upgrade-check apontam o import.
        let root = std::env::temp_dir().join(format!("ptah-install-{}-oldui", std::process::id()));
        let pages = root.join("resources").join("js").join("pages");
        fs::create_dir_all(&pages).unwrap();
        fs::create_dir_all(root.join("resources").join("js").join("node_modules")).unwrap();
        fs::write(pages.join("Mine.tsx"), "import { PtahCrud } from '@ptah/ui/react';\n// editada\n").unwrap();
        fs::write(pages.join("Ok.vue"), "<script setup>import { PtahCrud } from '@ptah-ui/kit/vue';</script>\n").unwrap();
        fs::write(root.join("resources").join("js").join("node_modules").join("x.js"), "import '@ptah/ui/core';\n").unwrap();
        assert_eq!(place(&pages.join("Mine.tsx"), CRUD_PAGE, &[CRUD_PAGE_V1]).unwrap(), Placed::Edited);
        assert_eq!(old_ui_imports(&root), vec!["resources/js/pages/Mine.tsx".to_owned()]);
    }

    #[test]
    fn csrf_meta() {
        let html = temp("app.html", "<html><head>\n        <meta name=\"viewport\" content=\"width=device-width\">\n</head></html>");
        assert_eq!(add_csrf_meta(&html).unwrap(), Some(true));
        assert_eq!(add_csrf_meta(&html).unwrap(), Some(false));
        assert_eq!(fs::read_to_string(&html).unwrap().matches("csrf-token").count(), 1);
        assert_eq!(add_head_line(&html, "boxicons", BOXICONS).unwrap(), Some(true));
        assert_eq!(add_head_line(&html, "boxicons", BOXICONS).unwrap(), Some(false));
        let out = fs::read_to_string(&html).unwrap();
        assert_eq!(out.matches(BOXICONS).count(), 1);
        assert!(out.find("boxicons").unwrap() < out.find("</head>").unwrap());
    }

    #[test]
    fn versoes_com_pt_br_fixo_sao_atualizadas() {
        // O Dashboard (F4-B) e novo: nao tem versao anterior.
        for &(name, content) in AUTH_PAGES.iter().filter(|(n, _)| *n != "Dashboard") {
            let older = older_auth_page(name);
            assert!(!older.is_empty(), "{name} sem versao anterior");
            let file = temp(&format!("{name}.tsx"), older[0]);
            assert_eq!(place(&file, content, older).unwrap(), Placed::Upgraded, "{name}");
            assert_eq!(place(&file, content, older).unwrap(), Placed::Current);
        }
        let crud3 = temp("Crud3.tsx", CRUD_PAGE_V3);
        assert_eq!(place(&crud3, CRUD_PAGE, &[CRUD_PAGE_V3]).unwrap(), Placed::Upgraded, "a pagina sem a trilha vira a nova");
        assert!(std::fs::read_to_string(&crud3).unwrap().contains("crumbs={crumbs}"));
        let crud = temp("Crud2.tsx", CRUD_PAGE_V2);
        assert_eq!(place(&crud, CRUD_PAGE, &[CRUD_PAGE_V2, CRUD_PAGE_V1]).unwrap(), Placed::Upgraded);
        let layout = temp("layout.tsx", LAYOUT_FILE_V1);
        assert_eq!(place(&layout, LAYOUT_FILE, &[LAYOUT_FILE_V1]).unwrap(), Placed::Upgraded);
        assert!(fs::read_to_string(&layout).unwrap().contains("locale={info.locale}"));
    }

    #[test]
    fn app_html_com_o_tema_do_ptah() {
        let stock = "<!DOCTYPE html>\n<html lang=\"en\">\n    <head>\n        <meta charset=\"utf-8\">\n        {{ inertia_head }}\n    </head>\n    <body class=\"antialiased\">\n        {{ inertia }}\n    </body>\n</html>\n";
        let html = temp("app-theme.html", stock);
        assert_eq!(add_html_attributes(&html).unwrap(), Some(true));
        assert_eq!(add_head_line(&html, "ptah_head(", PTAH_HEAD).unwrap(), Some(true));
        let out = fs::read_to_string(&html).unwrap();
        assert!(out.contains("<html {{ ptah_html_attributes() }}>\n") && !out.contains("lang=\"en\""));
        assert!(out.find("{{ inertia_head }}").unwrap() < out.find(PTAH_HEAD).unwrap() && out.find(PTAH_HEAD).unwrap() < out.find("</head>").unwrap());
        // De novo: nada muda.
        assert_eq!(add_html_attributes(&html).unwrap(), Some(false));
        assert_eq!(add_head_line(&html, "ptah_head(", PTAH_HEAD).unwrap(), Some(false));
        assert_eq!(fs::read_to_string(&html).unwrap(), out);

        // Outros atributos da tag ficam.
        let other = temp("app-class.html", "<html class=\"h-full\" lang=\"pt-BR\"><head></head></html>");
        add_html_attributes(&other).unwrap();
        assert!(fs::read_to_string(&other).unwrap().starts_with("<html class=\"h-full\" {{ ptah_html_attributes() }}><head>"));
    }

    #[test]
    fn paginas_de_administracao() {
        let page = admin_page("Roles", "PtahRoles", "");
        assert!(page.contains("import { PtahRoles } from '@ptah-ui/kit/react';"), "{page}");
        assert!(page.contains("    return <PtahRoles locale={locale} />;\n") && page.contains("Roles.layout = ptahLayout;"), "{page}");
        assert!(page.contains("from '../../../ptah/layout'"));
        assert!(admin_page_v1("Roles", "PtahRoles", "").contains("PtahPageHead"));
        // Os componentes existem no @ptah-ui/kit (react/index.ts).
        let names: Vec<&str> = ADMIN_PAGES.iter().map(|(n, _, _)| *n).collect();
        assert_eq!(names, ["Companies", "Departments", "Roles", "Pages", "Users", "Audit", "PermissionGuide", "Settings", "Menu", "AiModels"]);
        // Os mesmos nomes das paginas Inertia que o servidor renderiza.
        for (path, component, _, _) in crate::page::ADMIN_PAGES {
            assert!(path.starts_with("/ptah-"));
            let file = component.trim_start_matches("Ptah/Admin/");
            assert!(names.contains(&file), "{component}");
        }
    }

    #[test]
    fn paginas_de_erro() {
        let page = error_page(404);
        assert!(page.contains("{% extends \"ptah::errors.layout\" %}") && page.contains("A pagina 404"));
        let dir = std::env::temp_dir().join(format!("ptah-install-{}-errors", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for status in ERROR_PAGES {
            assert_eq!(place(&dir.join(format!("{status}.html")), &error_page(status), &[]).unwrap(), Placed::Created);
            assert_eq!(place(&dir.join(format!("{status}.html")), &error_page(status), &[]).unwrap(), Placed::Current);
        }
        assert_eq!(ERROR_PAGES, [403, 404, 419, 429, 500, 503]);

        // O error_page() do esqueleto vira None, uma vez; um proprio fica.
        let stock = "impl inertia::Middleware for HandleInertiaRequests {\r\n    fn error_page(&self) -> Option<&str> {\r\n        Some(\"Error\")\r\n    }\r\n}\r\n";
        let file = temp("handle_inertia_requests.rs", stock);
        assert!(matches!(use_error_views(&file).unwrap(), Wire::Done));
        let code = fs::read_to_string(&file).unwrap();
        assert!(code.contains("fn error_page(&self) -> Option<&str> {\n        None\n    }") && !code.contains("        Some(\"Error\")\n"));
        assert!(matches!(use_error_views(&file).unwrap(), Wire::Already));
        assert_eq!(fs::read_to_string(&file).unwrap(), code);
        let own = temp("own_inertia.rs", "fn error_page(&self) -> Option<&str> { Some(\"Erro\") }");
        assert!(matches!(use_error_views(&own).unwrap(), Wire::Manual));
        let none = temp("no_inertia.rs", "pub struct X;");
        assert!(matches!(use_error_views(&none).unwrap(), Wire::Already));
    }
}
