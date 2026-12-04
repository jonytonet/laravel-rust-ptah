//! Os comandos do RBAC e dos modulos (as saidas em pt-BR, como os outros comandos do crate):
//!
//! - `ptah:module {company|permissions|notifications|ai_agent|list}`: liga o modulo no `.env` (permissions
//!   liga company tambem, como o `ptah:module` do PHP) e diz os proximos passos;
//! - `ptah:seed-defaults`: o DefaultCompanySeeder + DefaultAdminSeeder do PHP (empresa padrao,
//!   departamento Administration, role MASTER, o admin e o vinculo), idempotente;
//! - `ptah:permission:sync`: cadastra o `permissionIdentifier` de cada config como pagina/objeto
//!   (e da acoes a um role com `--role` + `--grant`, sem nunca revogar);
//! - `ptah:permission:why`: explica por que uma pessoa pode ou nao uma acao numa chave;
//! - `ptah:audit-prune`: apaga a auditoria mais velha que a janela (DESTRUTIVO; `--dry-run` conta).

use laravel::console::{Console, command};
use laravel::db::{self, Values, col};
use serde_json::Value;

use super::{admin, engine, identifier_of, service};
use crate::modules;
use crate::row::JsonRow;

/// Liga um modulo opcional no `.env` do app.
#[command("ptah:module")]
pub async fn module(
    /// `company`, `permissions`, `notifications` ou `list`.
    name: String,
    console: &mut Console,
) -> laravel::Result<u8> {
    let env = std::env::current_dir()?.join(".env");
    let keys: &[&str] = match name.as_str() {
        "company" => &["PTAH_MODULE_COMPANY"],
        "permissions" => &["PTAH_MODULE_COMPANY", "PTAH_MODULE_PERMISSIONS"],
        // A central de notificacoes e o sino de verdade na barra do topo.
        "notifications" => &["PTAH_MODULE_NOTIFICATIONS", "PTAH_NAVBAR_NOTIFICATIONS"],
        // O assistente de IA (o chat do layout e a tela de provedores).
        "ai_agent" => &["PTAH_MODULE_AI_AGENT"],
        "list" => {
            let settings = modules::current();
            let on = |b: bool| if b { "ligado" } else { "desligado" };
            console.line(format!("company        PTAH_MODULE_COMPANY        {}", on(settings.company)));
            console.line(format!("permissions    PTAH_MODULE_PERMISSIONS    {}", on(settings.permissions)));
            console.line(format!("notifications  PTAH_MODULE_NOTIFICATIONS  {}", on(crate::notification::current().enabled)));
            console.line(format!("ai_agent       PTAH_MODULE_AI_AGENT       {}", on(crate::ai::current().enabled)));
            return Ok(0);
        }
        other => {
            console.error(format!("Modulo desconhecido: `{other}`. Use company, permissions, notifications, ai_agent ou list."));
            return Ok(1);
        }
    };
    let mut text = std::fs::read_to_string(&env).unwrap_or_default();
    for key in keys {
        let value = if *key == "PTAH_NAVBAR_NOTIFICATIONS" { "ptah-notification-bell" } else { "true" };
        text = set_env(&text, key, value);
        console.success(format!(".env: {key}={value}"));
    }
    std::fs::write(&env, text)?;
    console.line("");
    console.line("Agora:");
    if name == "ai_agent" {
        console.line("  laravel migrate                 (as tabelas ptah_ai_model_configs e ptah_ai_conversations)");
        console.line("  Abra /ptah-ai/models e crie um provedor (ativo e padrao); o chat aparece no layout.");
        console.line("  Ferramentas do app: .ai_tool(...) no PtahServiceProvider; comandos: .ai_command(...).");
        return Ok(0);
    }
    if name == "notifications" {
        console.line("  laravel migrate                 (a tabela ptah_notifications)");
        console.line("  Envie com ptah::notify / notify_role / notify_all, ou regras `notifications.rules` na config da tela");
        console.line("  (entregues pela fila: rode `laravel queue:work`, ou PTAH_NOTIFICATIONS_QUEUE_CONNECTION=sync).");
        console.line("  Tempo real: PTAH_NOTIFICATIONS_BROADCAST=true + ptah::notification_channels(channel) no src/routes/channels.rs.");
        console.line("  Retencao: laravel ptah:notification-prune --days=30 (agende no app, se quiser).");
        return Ok(0);
    }
    console.line("  laravel migrate                 (as tabelas ptah_companies e, com permissions, as do RBAC)");
    console.line("  laravel ptah:seed-defaults      (empresa padrao; com permissions, o role MASTER e o admin)");
    if name == "permissions" {
        console.line("  laravel ptah:permission:sync    (as telas com permissionIdentifier viram paginas/objetos)");
        console.line("  Auditoria: PTAH_PERMISSION_AUDIT=true; poda: laravel ptah:audit-prune --days=90");
    }
    Ok(0)
}

/// `setEnvValue`: troca a linha `KEY=` ou acrescenta no fim.
pub(crate) fn set_env(text: &str, key: &str, value: &str) -> String {
    let prefix = format!("{key}=");
    let mut found = false;
    let mut lines: Vec<String> = text
        .lines()
        .map(|line| {
            if line.trim_start().starts_with(&prefix) {
                found = true;
                format!("{key}={value}")
            } else {
                line.to_owned()
            }
        })
        .collect();
    if !found {
        lines.push(format!("{key}={value}"));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn initials4(name: &str) -> String {
    crate::menu::fold(name).chars().filter(|c| !c.is_whitespace()).take(4).collect::<String>().to_uppercase()
}

/// A empresa padrao, o departamento Administration, o role MASTER e o admin com o vinculo.
#[command("ptah:seed-defaults")]
pub async fn seed_defaults(console: &mut Console) -> laravel::Result<u8> {
    let settings = modules::current();
    if !settings.company_on() {
        console.warn("Os modulos estao desligados: rode `laravel ptah:module company` (ou permissions) antes.");
        return Ok(1);
    }
    let app_name = laravel::config().app.name.clone();
    let company = match db::table(crate::company::TABLE).filter(col("is_default").eq(true)).first::<JsonRow>().await? {
        Some(JsonRow(row)) => {
            console.info(format!("Empresa padrao: {}", row.get("name").and_then(Value::as_str).unwrap_or_default()));
            row.get("id").and_then(Value::as_i64).unwrap_or(0)
        }
        None => {
            let id = db::table(crate::company::TABLE)
                .insert_get_id(
                    Values::new()
                        .set("name", app_name.clone())
                        .set("slug", Some(crate::company::slug(&app_name)).filter(|s| !s.is_empty()).unwrap_or_else(|| "company".into()))
                        .set("label", initials4(&app_name))
                        .set("is_default", true)
                        .set("is_active", true)
                        .set("created_at", db::raw!("CURRENT_TIMESTAMP"))
                        .set("updated_at", db::raw!("CURRENT_TIMESTAMP")),
                    "id",
                )
                .await?;
            console.success(format!("Empresa padrao criada: {app_name}"));
            id
        }
    };
    if !settings.permissions {
        return Ok(0);
    }

    let department = match db::table("ptah_departments").filter(col("name").eq("Administration")).first::<JsonRow>().await? {
        Some(JsonRow(row)) => row.get("id").and_then(Value::as_i64).unwrap_or(0),
        None => {
            let id = db::table("ptah_departments")
                .insert_get_id(
                    Values::new().set("name", "Administration").set("is_active", true).set("created_at", db::raw!("CURRENT_TIMESTAMP")).set("updated_at", db::raw!("CURRENT_TIMESTAMP")),
                    "id",
                )
                .await?;
            console.success("Departamento criado: Administration");
            id
        }
    };
    let master = match db::table("ptah_roles").filter(col("is_master").eq(true)).first::<JsonRow>().await? {
        Some(JsonRow(row)) => row.get("id").and_then(Value::as_i64).unwrap_or(0),
        None => {
            let id = db::table("ptah_roles")
                .insert_get_id(
                    Values::new()
                        .set("name", "MASTER")
                        .set("description", "Role with full system access. Cannot be deleted.")
                        .set("color", "#fbbf24")
                        .set("department_id", department)
                        .set("is_master", true)
                        .set("is_active", true)
                        .set("created_at", db::raw!("CURRENT_TIMESTAMP"))
                        .set("updated_at", db::raw!("CURRENT_TIMESTAMP")),
                    "id",
                )
                .await?;
            console.success("Role MASTER criado.");
            id
        }
    };

    let (table, key) = crate::auth::store::users_table();
    let email = settings.admin_email.clone();
    let admin_id = match db::table(table).filter(col("email").eq(email.clone())).first::<JsonRow>().await? {
        Some(JsonRow(row)) => {
            console.info(format!("Admin: {email}"));
            row.get(key).and_then(Value::as_i64)
        }
        None => {
            let (password, generated) = match settings.admin_password.clone().filter(|p| !p.is_empty()) {
                Some(p) => (p, false),
                None => {
                    let mut random = [0u8; 12];
                    getrandom::fill(&mut random).expect("gerador do sistema");
                    (random.iter().map(|b| format!("{b:02x}")).collect::<String>(), true)
                }
            };
            let hash = laravel::hash::make(&password).await?.into_string();
            let id = db::table(table)
                .insert_get_id(
                    Values::new()
                        .set("name", settings.admin_name.clone())
                        .set("email", email.clone())
                        .set("password", hash)
                        .set("created_at", db::raw!("CURRENT_TIMESTAMP"))
                        .set("updated_at", db::raw!("CURRENT_TIMESTAMP")),
                    key,
                )
                .await?;
            console.success(format!("Admin criado: {email}"));
            if generated {
                console.warn(format!("Senha gerada (copie agora, aparece so uma vez): {password}"));
            }
            Some(id)
        }
    };
    let Some(admin_id) = admin_id else {
        console.warn("O id do admin nao e inteiro: vincule o role MASTER pela tela de usuarios.");
        return Ok(0);
    };
    // MASTER e global: o vinculo vai sem empresa (o PHP grava a empresa padrao e o ignora).
    let _ = company;
    service::sync_role(admin_id, master, &[]).await?;
    console.success(format!("Vinculo admin x MASTER (global) pronto."));
    Ok(0)
}

/// Cadastra o `permissionIdentifier` de cada config como pagina + objeto (`main`).
#[command("ptah:permission:sync")]
pub async fn permission_sync(
    /// O role que recebe as acoes (com --grant).
    #[arg(long)]
    role: Option<String>,
    /// As acoes a ACRESCENTAR (create,read,update,delete ou "all"); nunca revoga.
    #[arg(long)]
    grant: Option<String>,
    /// So nestas chaves (padrao: todas).
    #[arg(long)]
    key: Vec<String>,
    /// Mostra sem gravar.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    if role.is_some() != grant.is_some() {
        console.error("--role e --grant vao juntos.");
        return Ok(1);
    }
    let actions: Vec<&'static str> = match &grant {
        None => Vec::new(),
        Some(raw) if raw.trim().eq_ignore_ascii_case("all") => engine::ACTIONS.to_vec(),
        Some(raw) => {
            let mut out = Vec::new();
            for part in raw.split(',') {
                match engine::action(part) {
                    Some(a) => out.push(a),
                    None => {
                        console.error(format!("Acao invalida em --grant: `{}`. Validas: create, read, update, delete ou \"all\".", part.trim()));
                        return Ok(1);
                    }
                }
            }
            out
        }
    };
    let role_id = match &role {
        Some(name) => match db::table("ptah_roles").filter(col("name").eq(name.clone()) & col("deleted_at").is_null()).first::<JsonRow>().await? {
            Some(JsonRow(r)) => r.get("id").and_then(Value::as_i64),
            None => {
                console.error(format!("Role `{name}` nao encontrado."));
                return Ok(1);
            }
        },
        None => None,
    };
    let only: Vec<String> = key.iter().map(|k| k.trim().to_owned()).filter(|k| !k.is_empty()).collect();
    let rows = db::table("crud_configs").select(["model", "config"]).get::<JsonRow>().await?;
    let (mut checked, mut skipped, mut pages, mut objects, mut granted) = (0, 0, 0, 0, 0);
    for JsonRow(row) in rows {
        let config = row.get("config").cloned().unwrap_or(Value::Null);
        let Some(obj_key) = identifier_of(&config) else {
            skipped += 1;
            continue;
        };
        checked += 1;
        let model = row.get("model").and_then(Value::as_str).unwrap_or_default().to_owned();
        let parsed = match &config {
            Value::String(s) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
            other => other.clone(),
        };
        let label = parsed.get("displayName").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_owned).unwrap_or_else(|| model.clone());
        let wants_grant = role_id.is_some() && (only.is_empty() || only.contains(&obj_key));
        let page = db::table("ptah_pages").filter(col("slug").eq(model.clone())).first::<JsonRow>().await?.and_then(|JsonRow(p)| p.get("id").and_then(Value::as_i64));
        let object = match page {
            Some(p) => db::table("ptah_page_objects")
                .filter(col("page_id").eq(p) & col("section").eq("main") & col("obj_key").eq(obj_key.clone()))
                .first::<JsonRow>()
                .await?
                .and_then(|JsonRow(o)| o.get("id").and_then(Value::as_i64)),
            None => None,
        };
        if dry_run {
            pages += usize::from(page.is_none());
            objects += usize::from(object.is_none());
            granted += usize::from(wants_grant);
            console.line(format!(
                "  previa [{model}] chave={obj_key} -> pagina {}, objeto {}{}",
                if page.is_some() { "existe" } else { "seria criada" },
                if object.is_some() { "existe" } else { "seria criado" },
                if wants_grant { format!(", daria [{}] a '{}'", actions.join(","), role.clone().unwrap_or_default()) } else { String::new() }
            ));
            continue;
        }
        let page = match page {
            Some(p) => p,
            None => {
                pages += 1;
                db::table("ptah_pages")
                    .insert_get_id(
                        Values::new().set("slug", model.clone()).set("name", label.clone()).set("is_active", true).set("sort_order", 0).set("created_at", db::raw!("CURRENT_TIMESTAMP")).set("updated_at", db::raw!("CURRENT_TIMESTAMP")),
                        "id",
                    )
                    .await?
            }
        };
        let object = match object {
            Some(o) => o,
            None => {
                objects += 1;
                db::table("ptah_page_objects")
                    .insert_get_id(
                        Values::new()
                            .set("page_id", page)
                            .set("section", "main")
                            .set("obj_key", obj_key.clone())
                            .set("obj_label", label.clone())
                            .set("obj_type", "page")
                            .set("obj_order", 0)
                            .set("is_active", true)
                            .set("created_at", db::raw!("CURRENT_TIMESTAMP"))
                            .set("updated_at", db::raw!("CURRENT_TIMESTAMP")),
                        "id",
                    )
                    .await?
            }
        };
        if let (true, Some(role_id)) = (wants_grant, role_id) {
            let current = db::query!("SELECT can_create, can_read, can_update, can_delete FROM ptah_role_permissions WHERE role_id = {role_id} AND page_object_id = {object} AND deleted_at IS NULL")
                .select_as::<JsonRow>()
                .await?;
            let had = |k: &str| current.first().is_some_and(|JsonRow(r)| r.get(k) == Some(&Value::Bool(true)));
            let flags = ["create", "read", "update", "delete"].map(|a| actions.contains(&a) || had(&format!("can_{a}")));
            admin::bind(role_id, object, flags).await?;
            granted += 1;
        }
    }
    if !dry_run {
        service::bump_global().await;
    }
    let prefix = if dry_run { "Previa: " } else { "" };
    let mut summary = format!(
        "{prefix}{checked} config(s) com chave ({skipped} sem permissionIdentifier): {pages} pagina(s) {}, {objects} objeto(s) {}",
        if dry_run { "a criar" } else { "criada(s)" },
        if dry_run { "a criar" } else { "criado(s)" }
    );
    if let Some(name) = &role {
        summary.push_str(&format!(", {granted} concessao(oes) {} '{name}'", if dry_run { "a dar ao role" } else { "dada(s) ao role" }));
    }
    console.info(summary);
    Ok(0)
}

/// Explica por que `ptah::can()` concede ou nega uma acao numa chave para um usuario.
#[command("ptah:permission:why")]
pub async fn permission_why(
    /// O id ou o e-mail do usuario.
    user: String,
    /// A chave (simples, ou `pagina::obj_key` / `pagina::secao::obj_key`).
    obj_key: String,
    /// A acao: create, read, update ou delete.
    #[arg(long, default_value = "read")]
    action: String,
    /// A empresa do contexto (sem ela, so os papeis globais: no console nao ha sessao).
    #[arg(long)]
    company: Option<i64>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let (table, key) = crate::auth::store::users_table();
    let user_id = match user.parse::<i64>() {
        Ok(id) => Some(id),
        Err(_) => db::table(table).filter(col("email").eq(user.clone())).first::<JsonRow>().await?.and_then(|JsonRow(r)| r.get(key).and_then(Value::as_i64)),
    };
    let Some(user_id) = user_id else {
        console.error(format!("Usuario `{user}` nao encontrado (nem como id, nem como e-mail em {table})."));
        return Ok(1);
    };
    let Some(action) = engine::action(&action) else {
        console.error(format!("Acao invalida: `{action}`. Validas: create, read, update, delete."));
        return Ok(1);
    };
    console.line("Contexto de empresa:");
    match company {
        Some(c) => console.line(format!("  --company informado: {c}")),
        None => {
            console.line("  --company NAO informado: no console nao ha sessao.");
            console.line("  Apenas os papeis GLOBAIS (company_id nulo) contam. Use --company=<id> para simular uma empresa.");
        }
    }
    console.line("");
    console.line("Papeis (ptah_user_roles) do usuario:");
    let roles = db::query!(
        "SELECT ur.id, ur.is_active, ur.company_id, ur.deleted_at, r.name, r.is_master, r.is_active AS role_active, r.deleted_at AS role_deleted \
         FROM ptah_user_roles ur LEFT JOIN ptah_roles r ON r.id = ur.role_id WHERE ur.user_id = {user_id} ORDER BY ur.id"
    )
    .select_as::<JsonRow>()
    .await?;
    if roles.is_empty() {
        console.line("  (nenhum)");
    }
    for JsonRow(r) in &roles {
        let mut reasons = Vec::new();
        if !r.get("deleted_at").is_none_or(Value::is_null) {
            reasons.push("removido (lixeira)".to_owned());
        }
        if r.get("is_active") != Some(&Value::Bool(true)) {
            reasons.push("vinculo inativo".to_owned());
        }
        if r.get("name").is_none_or(Value::is_null) || !r.get("role_deleted").is_none_or(Value::is_null) {
            reasons.push("role inexistente".to_owned());
        } else if r.get("role_active") != Some(&Value::Bool(true)) {
            reasons.push("role inativo".to_owned());
        }
        let bound = r.get("company_id").and_then(Value::as_i64);
        if let Some(b) = bound {
            if company != Some(b) {
                reasons.push(format!("empresa diferente (vinculo={b}, contexto={})", company.map_or_else(|| "nenhuma".into(), |c| c.to_string())));
            }
        }
        console.line(format!(
            "  role='{}' master={} empresa={} -> {}",
            r.get("name").and_then(Value::as_str).unwrap_or("(ausente)"),
            r.get("is_master") == Some(&Value::Bool(true)),
            bound.map_or_else(|| "global".into(), |b| b.to_string()),
            if reasons.is_empty() { "CONTA".to_owned() } else { format!("NAO CONTA: {}", reasons.join("; ")) }
        ));
    }
    console.line("");
    let literal = !db::query!("SELECT 1 FROM ptah_page_objects WHERE obj_key = {obj_key} LIMIT 1").select_as::<JsonRow>().await?.is_empty();
    let (bare, page, section) = engine::decompose(&obj_key, literal);
    console.line(format!("Objetos com obj_key='{bare}':"));
    let objects = db::query!(
        "SELECT po.id, po.section, po.is_active, p.slug, p.is_active AS page_active FROM ptah_page_objects po LEFT JOIN ptah_pages p ON p.id = po.page_id WHERE po.obj_key = {bare}"
    )
    .select_as::<JsonRow>()
    .await?;
    if objects.is_empty() {
        console.line("  (nenhum)");
    }
    for JsonRow(o) in &objects {
        console.line(format!(
            "  pagina='{}' (ativa={}) secao='{}' ativo={}",
            o.get("slug").and_then(Value::as_str).unwrap_or("(ausente)"),
            o.get("page_active") == Some(&Value::Bool(true)),
            o.get("section").and_then(Value::as_str).unwrap_or_default(),
            o.get("is_active") == Some(&Value::Bool(true))
        ));
    }
    console.line("");
    console.line("Resultado por acao:");
    for a in engine::ACTIONS {
        let ok = service::check(Some(user_id), &obj_key, a, company, &service::Origin::default()).await?;
        console.line(format!("  {} {a}{}", if ok { "concedido" } else { "negado   " }, if a == action { "  <- a acao pedida" } else { "" }));
    }
    console.line("");
    if service::check(Some(user_id), &obj_key, action, company, &service::Origin::default()).await? {
        console.success(format!("CONCEDIDO: o usuario pode '{action}' em '{obj_key}'."));
        return Ok(0);
    }
    let reason = diagnose(&objects, page.as_deref(), section.as_deref(), &roles, user_id, action, company).await?;
    console.error(format!("NEGADO: o usuario NAO pode '{action}' em '{obj_key}'."));
    console.line(format!("Peca faltante: {reason}"));
    Ok(1)
}

async fn diagnose(objects: &[JsonRow], page: Option<&str>, section: Option<&str>, roles: &[JsonRow], user: i64, action: &str, company: Option<i64>) -> laravel::Result<String> {
    let matching: Vec<&JsonRow> = objects
        .iter()
        .filter(|JsonRow(o)| page.is_none_or(|p| o.get("slug").and_then(Value::as_str) == Some(p)) && section.is_none_or(|s| o.get("section").and_then(Value::as_str) == Some(s)))
        .collect();
    if matching.is_empty() {
        return Ok("nenhum objeto cadastrado com essa chave (ptah:permission:sync ou a tela de paginas).".into());
    }
    let active: Vec<&&JsonRow> = matching.iter().filter(|JsonRow(o)| o.get("is_active") == Some(&Value::Bool(true))).collect();
    if active.is_empty() {
        return Ok("o objeto existe mas esta inativo.".into());
    }
    let usable: Vec<i64> = active.iter().filter(|JsonRow(o)| o.get("page_active") == Some(&Value::Bool(true))).filter_map(|JsonRow(o)| o.get("id").and_then(Value::as_i64)).collect();
    if usable.is_empty() {
        return Ok("o objeto esta ativo, mas a pagina dele esta inativa.".into());
    }
    let counting = roles.iter().any(|JsonRow(r)| {
        r.get("deleted_at").is_none_or(Value::is_null) && r.get("is_active") == Some(&Value::Bool(true)) && r.get("role_active") == Some(&Value::Bool(true)) && r.get("role_deleted").is_none_or(Value::is_null)
    });
    if !counting {
        return Ok("o usuario nao tem nenhum papel ativo.".into());
    }
    let column = format!("can_{action}");
    let binds = db::query!(
        "SELECT rp.*, ur.company_id AS bound_company FROM ptah_role_permissions rp JOIN ptah_user_roles ur ON ur.role_id = rp.role_id \
         WHERE ur.user_id = {user} AND ur.is_active = true AND ur.deleted_at IS NULL AND rp.page_object_id IN ({...usable})"
    )
    .select_as::<JsonRow>()
    .await?;
    if binds.is_empty() {
        return Ok("nenhuma permissao liga os papeis ativos do usuario a este objeto.".into());
    }
    let granting: Vec<&JsonRow> = binds.iter().filter(|JsonRow(b)| b.get(&column) == Some(&Value::Bool(true))).collect();
    if granting.is_empty() {
        return Ok(format!("existe o vinculo, mas {column}=false em todos os papeis ativos do usuario."));
    }
    if granting.iter().all(|JsonRow(b)| !b.get("deleted_at").is_none_or(Value::is_null)) {
        return Ok(format!("o vinculo que dava {column}=true foi removido (lixeira)."));
    }
    let companies: Vec<String> = granting.iter().map(|JsonRow(b)| b.get("bound_company").and_then(Value::as_i64).map_or_else(|| "global".into(), |c| c.to_string())).collect();
    Ok(format!(
        "ha um grant valido, mas so na(s) empresa(s) [{}] — o contexto e {}.",
        companies.join(", "),
        company.map_or_else(|| "nenhuma empresa".into(), |c| format!("a empresa {c}"))
    ))
}

/// Apaga a auditoria mais velha que a janela (DESTRUTIVO; `--dry-run` so conta).
#[command("ptah:audit-prune")]
pub async fn audit_prune(
    /// A janela em dias (padrao: PTAH_PERMISSION_AUDIT_RETENTION_DAYS, 90).
    #[arg(long)]
    days: Option<i64>,
    /// Quantas linhas por lote.
    #[arg(long, default_value_t = 1000)]
    chunk: u64,
    /// So conta.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let days = days.unwrap_or_else(|| modules::current().audit_retention_days);
    if days < 1 {
        console.error(format!("--days deve ser >= 1 (recebido: {days}) — recusado para nao apagar a tabela inteira."));
        return Ok(1);
    }
    let chunk = chunk.max(1) as i64;
    let interval = format!("{days} days");
    if dry_run {
        let count = db::query!("SELECT COUNT(*) FROM ptah_permission_audits WHERE created_at < CURRENT_TIMESTAMP - CAST({interval} AS interval)").scalar::<i64>().await?.unwrap_or(0);
        console.info(format!("Previa: {count} registro(s) de auditoria anteriores a {days} dia(s) seriam removidos (nada foi apagado)."));
        return Ok(0);
    }
    let mut deleted: u64 = 0;
    loop {
        let removed = db::query!(
            "DELETE FROM ptah_permission_audits WHERE id IN (SELECT id FROM ptah_permission_audits WHERE created_at < CURRENT_TIMESTAMP - CAST({interval} AS interval) ORDER BY id LIMIT {chunk})"
        )
        .delete()
        .await?;
        deleted += removed;
        if removed < chunk as u64 {
            break;
        }
    }
    if deleted == 0 {
        console.info(format!("Nenhum registro de auditoria anterior a {days} dia(s) — nada a remover."));
    } else {
        console.info(format!("Removido(s) {deleted} registro(s) de auditoria anteriores a {days} dia(s)."));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_troca_ou_acrescenta() {
        assert_eq!(set_env("A=1\nPTAH_MODULE_COMPANY=false\n", "PTAH_MODULE_COMPANY", "true"), "A=1\nPTAH_MODULE_COMPANY=true\n");
        assert_eq!(set_env("A=1", "PTAH_MODULE_PERMISSIONS", "true"), "A=1\nPTAH_MODULE_PERMISSIONS=true\n");
        assert_eq!(initials4("Laravel"), "LARA");
    }
}
