//! A central de notificacoes do ptah PHP (docs/Notifications.md): a tabela `ptah_notifications`
//! (o mesmo esquema), o servico (`NotificationService`: push com dedupe, para um usuario, um papel
//! ou a equipe, contagem, lista, lida, todas lidas, dispensar, `purgeRead`), os helpers
//! `ptah_notify*`, o sino da barra do topo (`bell`), as regras por tela (`crud`:
//! `notifications.rules` da config, entregues por um job na fila depois da gravacao) e o tempo
//! real opcional (`PtahNotificationCreated` no canal privado `ptah.notifications.{userId}`).
//!
//! Desligado por padrao, como no PHP (`PTAH_MODULE_NOTIFICATIONS=false`): nada aqui consulta o
//! banco. Ligado sem a tabela, toda leitura devolve um valor neutro (0, lista vazia, false).
//!
//! ```ignore
//! ptah::notify(7, ptah::Notification::new("A vacina do Rex vence em 7 dias")
//!     .kind("warning")
//!     .url("/pets/42")
//!     .dedupe_key("vacina:pet=42:dose=2026-09-01"))
//!     .await?;
//! ptah::notify_role("Financeiro", ptah::Notification::new("Fatura vencida"), Some(3)).await?;
//! ```

pub(crate) mod bell;
pub(crate) mod crud;

use std::sync::atomic::{AtomicBool, Ordering};

use laravel::broadcast::{Broadcast, Channel, Channels};
use laravel::config::Section;
use laravel::console::{Console, command};
use laravel::db::{self, Values, col};
use laravel::event::Event;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::catalog::Catalog;
use crate::row::JsonRow;

pub const TABLE: &str = "ptah_notifications";
/// O canal privado de cada usuario e o nome do evento (os do PHP).
pub const CHANNEL_PREFIX: &str = "ptah.notifications.";
pub const EVENT_NAME: &str = "ptah.notification.created";

/// As chaves aceitas no payload (`ALLOWED_DATA_KEYS`): `user_id` fica de fora — o destinatario e
/// sempre o argumento resolvido no servidor, nunca o que veio nos dados.
pub const ALLOWED_KEYS: [&str; 9] = ["type", "category", "title", "body", "icon", "url", "action_label", "dedupe_key", "company_id"];

/// As larguras das colunas de texto (a migration do PHP).
const WIDTHS: [(&str, usize); 6] = [("type", 20), ("category", 60), ("title", 180), ("icon", 60), ("action_label", 60), ("dedupe_key", 191)];
const URL_WIDTH: usize = 500;

// ── A config ────────────────────────────────────────────────────────────────

/// `ptah.notifications.*` e `ptah.navbar.notifications` do PHP, com os mesmos nomes de variavel.
#[derive(Debug, Clone, Section)]
pub struct NotificationsConfig {
    /// `ptah.notifications.enabled`: a central (tabela, servico, sino, regras por tela).
    #[env("PTAH_MODULE_NOTIFICATIONS", default = false)]
    pub enabled: bool,
    /// `ptah.notifications.poll`: o intervalo do sino (`60s`, `1500ms`); `none` desliga.
    #[env("PTAH_NOTIFICATIONS_POLL", default = "60s")]
    pub poll: String,
    /// `ptah.notifications.dropdown_limit`: quantas o sino lista.
    #[env("PTAH_NOTIFICATIONS_DROPDOWN_LIMIT", default = 20)]
    pub dropdown_limit: i64,
    /// `ptah.notifications.retention_days`: a janela padrao do `purge_read` e do `ptah:notification-prune`.
    #[env("PTAH_NOTIFICATIONS_RETENTION_DAYS", default = 30)]
    pub retention_days: i64,
    /// `ptah.notifications.broadcast`: o evento `PtahNotificationCreated` a cada push (tempo real).
    #[env("PTAH_NOTIFICATIONS_BROADCAST", default = false)]
    pub broadcast: bool,
    /// `ptah.notifications.queue_connection`: a conexao da fila das regras por tela (`sync` entrega
    /// no proprio pedido); sem ela, a conexao padrao do app.
    #[env("PTAH_NOTIFICATIONS_QUEUE_CONNECTION")]
    pub queue_connection: Option<String>,
    /// `ptah.navbar.notifications` (o `NavbarSlot`): vazio = o sino estatico; `none`, `off`,
    /// `hidden`, `false`, `0` = nenhum sino; outro valor = o sino de verdade (com o modulo ligado).
    #[env("PTAH_NAVBAR_NOTIFICATIONS")]
    pub navbar: Option<String>,
}

impl NotificationsConfig {
    pub fn defaults() -> Self {
        Self { enabled: false, poll: "60s".into(), dropdown_limit: 20, retention_days: 30, broadcast: false, queue_connection: None, navbar: None }
    }

    /// `NotificationBell::pollInterval` em milissegundos (o `milliseconds()` do controller): so
    /// `\d+s` ou `\d+ms`, maior que zero; o resto (inclusive `none`) desliga.
    pub fn poll_ms(&self) -> Option<u64> {
        poll_ms(&self.poll)
    }

    /// O estado do lugar do sino na barra (`NavbarSlot::resolve`).
    pub fn slot(&self) -> Slot {
        slot(self.navbar.as_deref())
    }
}

pub(crate) fn poll_ms(raw: &str) -> Option<u64> {
    let value = raw.trim();
    let (digits, factor) = if let Some(d) = value.strip_suffix("ms") {
        (d, 1)
    } else if let Some(d) = value.strip_suffix('s') {
        (d, 1000)
    } else {
        return None;
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok().map(|n| n.saturating_mul(factor)).filter(|ms| *ms > 0)
}

/// Os tres estados do lugar do sino (`NavbarSlot`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// Sem valor: o sino estatico de sempre.
    Default,
    /// `none`, `off`, `hidden`, `false`, `0`: nenhum sino.
    Hidden,
    /// Qualquer outro valor: o componente (no React/Vue, o sino de verdade).
    Component,
}

pub(crate) fn slot(configured: Option<&str>) -> Slot {
    let Some(raw) = configured else { return Slot::Default };
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Slot::Default;
    }
    if ["none", "off", "hidden", "false", "0"].contains(&normalized.as_str()) {
        return Slot::Hidden;
    }
    Slot::Component
}

/// A config atual; fora de uma requisicao (testes), os padroes.
pub(crate) fn current() -> NotificationsConfig {
    if laravel::context::Context::current().is_none() {
        return NotificationsConfig::defaults();
    }
    laravel::config().section::<NotificationsConfig>().clone()
}

// ── O payload ───────────────────────────────────────────────────────────────

/// O que uma notificacao leva (o `$data` do PHP): so as chaves de `ALLOWED_KEYS`.
///
/// `company_id` ausente quer dizer "a empresa do envio" (o `toRole`/`toAll` a preenche);
/// `.company(None)` grava global de proposito.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Notification(Map<String, Value>);

impl Notification {
    pub fn new(title: impl Into<String>) -> Self {
        let mut data = Map::new();
        data.insert("title".into(), Value::String(title.into()));
        Self(data)
    }

    /// Um `$data` do PHP: as chaves fora da lista (inclusive `user_id`) sao descartadas.
    pub fn from_json(data: &Value) -> Self {
        let mut out = Map::new();
        if let Some(map) = data.as_object() {
            for key in ALLOWED_KEYS {
                if let Some(value) = map.get(key) {
                    out.insert(key.to_owned(), value.clone());
                }
            }
        }
        Self(out)
    }

    fn put(mut self, key: &str, value: Value) -> Self {
        self.0.insert(key.to_owned(), value);
        self
    }

    /// `type`: `info` (padrao da coluna), `success`, `warning`, `danger`.
    #[must_use]
    pub fn kind(self, kind: impl Into<String>) -> Self {
        self.put("type", Value::String(kind.into()))
    }

    #[must_use]
    pub fn category(self, category: impl Into<String>) -> Self {
        self.put("category", Value::String(category.into()))
    }

    #[must_use]
    pub fn body(self, body: impl Into<String>) -> Self {
        self.put("body", Value::String(body.into()))
    }

    #[must_use]
    pub fn icon(self, icon: impl Into<String>) -> Self {
        self.put("icon", Value::String(icon.into()))
    }

    /// O link do "ver detalhes" (um esquema perigoso e neutralizado ao desenhar e ao redirecionar).
    #[must_use]
    pub fn url(self, url: impl Into<String>) -> Self {
        self.put("url", Value::String(url.into()))
    }

    #[must_use]
    pub fn action_label(self, label: impl Into<String>) -> Self {
        self.put("action_label", Value::String(label.into()))
    }

    /// A chave estavel que torna o envio idempotente por usuario (o mesmo par usuario + chave
    /// atualiza a linha em vez de criar outra).
    #[must_use]
    pub fn dedupe_key(self, key: impl Into<String>) -> Self {
        self.put("dedupe_key", Value::String(key.into()))
    }

    /// A empresa em que aparece (`None`: em todas).
    #[must_use]
    pub fn company(self, company: Option<i64>) -> Self {
        self.put("company_id", company.map_or(Value::Null, Value::from))
    }

    pub fn data(&self) -> &Map<String, Value> {
        &self.0
    }

    /// `withCompany`: sem `company_id` nos dados, a empresa do envio.
    fn with_company(&self, company: Option<i64>) -> Self {
        let mut data = self.0.clone();
        data.entry("company_id").or_insert_with(|| company.map_or(Value::Null, Value::from));
        Self(data)
    }
}

/// Um texto da coluna (`(string)` do PHP para os escalares; null fica null).
fn text_value(value: &Value) -> db::Value<'static> {
    match value {
        Value::Null => db::Value::Text(None),
        other => db::Value::Text(Some(crate::render::php_string(other).into())),
    }
}

fn company_value(value: &Value) -> db::Value<'static> {
    db::Value::BigInteger(int_of(value))
}

fn int_of(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(true) => Some(1),
        _ => None,
    }
}

/// As colunas do payload (so as presentes, como o `updateOrCreate` do Eloquent).
fn values_of(data: &Notification) -> Values {
    let mut values = Values::new();
    for (key, value) in &data.0 {
        values = match key.as_str() {
            "company_id" => values.set("company_id", company_value(value)),
            k => values.set(k, text_value(value)),
        };
    }
    values
}

/// O payload cabendo nas colunas: os textos curtos cortados na largura (o titulo ja era, no
/// PHP, so nas regras por tela); uma URL mais longa que a coluna e descartada (cortada ela
/// levaria a outro lugar). Sem isso o INSERT falha e a notificacao some, so com um aviso no log.
pub(crate) fn fit(data: &Notification) -> Notification {
    let mut out = data.0.clone();
    for (key, width) in WIDTHS {
        if let Some(Value::String(text)) = out.get(key) {
            if text.chars().count() > width {
                let cut: String = text.chars().take(width).collect();
                out.insert(key.to_owned(), Value::String(cut.trim_end().to_owned()));
            }
        }
    }
    if let Some(Value::String(url)) = out.get("url") {
        if url.chars().count() > URL_WIDTH {
            tracing::warn!(length = url.chars().count(), "ptah: the URL of the notification is over 500 characters and was dropped");
            out.insert("url".into(), Value::Null);
        }
    }
    Notification(out)
}

// ── A tabela ────────────────────────────────────────────────────────────────

/// So um SIM fica guardado (`Setting::tableExists`): migrar com o servidor no ar passa a valer
/// sem reiniciar.
static TABLE_SEEN: AtomicBool = AtomicBool::new(false);

/// `tableExists()`: o modulo ligado E a tabela migrada. Desligado, nenhuma consulta.
pub async fn table_exists() -> bool {
    if !current().enabled {
        return false;
    }
    if TABLE_SEEN.load(Ordering::Relaxed) {
        return true;
    }
    let found = Catalog::with("", Vec::new()).has_table(TABLE).await.unwrap_or(false);
    if found {
        TABLE_SEEN.store(true, Ordering::Relaxed);
    }
    found
}

async fn user_roles_table_exists() -> bool {
    Catalog::with("", Vec::new()).has_table("ptah_user_roles").await.unwrap_or(false)
}

// ── O servico (NotificationService) ─────────────────────────────────────────

/// `push()`: cria (ou, com `dedupe_key`, atualiza) a notificacao de um usuario. None sem o modulo
/// ou sem a tabela. Uma `dedupe_key` nula sempre cria outra linha (um `updateOrCreate` nela
/// casaria com todas as notificacoes sem chave do usuario).
pub async fn push(user: i64, data: &Notification) -> laravel::Result<Option<i64>> {
    if !table_exists().await {
        return Ok(None);
    }
    let data = Notification::from_json(&Value::Object(data.0.clone()));
    let dedupe = data.0.get("dedupe_key").filter(|v| !v.is_null()).map(crate::render::php_string);
    let existing = match &dedupe {
        Some(key) => db::table(TABLE).select(["id"]).filter(col("user_id").eq(user) & col("dedupe_key").eq(key.clone())).first::<JsonRow>().await?,
        None => None,
    };
    let id = match existing.and_then(|JsonRow(r)| r.get("id").and_then(Value::as_i64)) {
        Some(id) => {
            db::table(TABLE).filter(col("id").eq(id)).update(values_of(&data).set("updated_at", crate::dialect::now())).await?;
            id
        }
        None => {
            db::table(TABLE)
                .insert_get_id(
                    values_of(&data).set("user_id", user).set("created_at", crate::dialect::now()).set("updated_at", crate::dialect::now()),
                    "id",
                )
                .await?
        }
    };
    broadcast_created(id, user).await;
    Ok(Some(id))
}

/// `pushMany()`: os mesmos dados para varios usuarios (menos `except`); quantas linhas gravou.
pub async fn push_many(users: &[i64], data: &Notification, except: Option<i64>) -> laravel::Result<u64> {
    if !table_exists().await {
        return Ok(0);
    }
    let mut count = 0;
    for user in users {
        if except == Some(*user) {
            continue;
        }
        if push(*user, data).await?.is_some() {
            count += 1;
        }
    }
    Ok(count)
}

/// `toUser()`.
pub async fn to_user(user: i64, data: &Notification) -> laravel::Result<u64> {
    Ok(u64::from(push(user, data).await?.is_some()))
}

/// Quem tem um vinculo ATIVO com um papel ativo no escopo da empresa (`UserRole::active()->
/// forCompany()`): a empresa e as globais; sem empresa, so as globais. `role`: so os papeis
/// com esse nome (a mesma tolerancia do `hasRole`: minusculas e sem espacos nas pontas).
async fn role_holders(role: Option<&str>, company: Option<i64>) -> laravel::Result<Vec<i64>> {
    let rows = match company {
        Some(company) => db::query!(
            "SELECT DISTINCT ur.user_id, r.name FROM ptah_user_roles ur \
             JOIN ptah_roles r ON r.id = ur.role_id AND r.is_active = true AND r.deleted_at IS NULL \
             WHERE ur.is_active = true AND ur.deleted_at IS NULL AND (ur.company_id = {company} OR ur.company_id IS NULL) \
             ORDER BY ur.user_id"
        )
        .select_as::<JsonRow>()
        .await?,
        None => db::query!(
            "SELECT DISTINCT ur.user_id, r.name FROM ptah_user_roles ur \
             JOIN ptah_roles r ON r.id = ur.role_id AND r.is_active = true AND r.deleted_at IS NULL \
             WHERE ur.is_active = true AND ur.deleted_at IS NULL AND ur.company_id IS NULL \
             ORDER BY ur.user_id"
        )
        .select_as::<JsonRow>()
        .await?,
    };
    let mut users: Vec<i64> = Vec::new();
    for JsonRow(row) in rows {
        let Some(user) = row.get("user_id").and_then(Value::as_i64) else { continue };
        let name = row.get("name").and_then(Value::as_str).unwrap_or_default();
        if role.is_none_or(|want| crate::permission::engine::role_names_match(want, name)) && !users.contains(&user) {
            users.push(user);
        }
    }
    Ok(users)
}

/// `toRole()`: todo usuario com um vinculo ativo de um papel ativo com esse nome, no escopo da
/// empresa. 0 sem as tabelas do modulo de permissoes.
pub async fn to_role(role: &str, data: &Notification, company: Option<i64>, except: Option<i64>) -> laravel::Result<u64> {
    if !table_exists().await || !user_roles_table_exists().await {
        return Ok(0);
    }
    let users = role_holders(Some(role), company).await?;
    push_many(&users, &data.with_company(company), except).await
}

/// Todos com um papel MASTER, em qualquer empresa. 0 sem as tabelas do modulo de permissoes.
pub async fn notify_masters(data: Notification) -> laravel::Result<u64> {
    if !table_exists().await || !user_roles_table_exists().await {
        return Ok(0);
    }
    let rows = db::query!(
        "SELECT DISTINCT ur.user_id FROM ptah_user_roles ur \
         JOIN ptah_roles r ON r.id = ur.role_id AND r.is_active = true AND r.deleted_at IS NULL \
         WHERE ur.is_active = true AND ur.deleted_at IS NULL AND r.is_master = true ORDER BY ur.user_id"
    )
    .select_as::<JsonRow>()
    .await?;
    let users: Vec<i64> = rows.iter().filter_map(|JsonRow(row)| row.get("user_id").and_then(Value::as_i64)).collect();
    push_many(&users, &data, None).await
}

/// `toAll()`: a equipe (quem tem algum papel ativo no escopo) ou, com `only_staff = false`,
/// todo usuario do app (uma linha por usuario: prefira `to_role`).
pub async fn to_all(data: &Notification, company: Option<i64>, only_staff: bool, except: Option<i64>) -> laravel::Result<u64> {
    if !table_exists().await {
        return Ok(0);
    }
    let payload = data.with_company(company);
    if only_staff {
        if !user_roles_table_exists().await {
            return Ok(0);
        }
        let users = role_holders(None, company).await?;
        return push_many(&users, &payload, except).await;
    }
    let (table, key) = crate::auth::store::users_table();
    if !Catalog::with("", Vec::new()).has_table(table).await? {
        return Ok(0);
    }
    // Em lotes de 500 pela chave (o `chunkById`).
    let mut count = 0;
    let mut last: Option<i64> = None;
    loop {
        let mut query = db::table(table).select([key]).order_by(col(key).asc()).limit(500);
        if let Some(after) = last {
            query = query.filter(col(key).gt(after));
        }
        let rows = query.get::<JsonRow>().await?;
        let ids: Vec<i64> = rows.iter().filter_map(|JsonRow(r)| r.get(key).and_then(Value::as_i64)).collect();
        if ids.is_empty() {
            break;
        }
        last = ids.last().copied();
        for user in &ids {
            if except == Some(*user) {
                continue;
            }
            if push(*user, &payload).await?.is_some() {
                count += 1;
            }
        }
        if rows.len() < 500 {
            break;
        }
    }
    Ok(count)
}

/// `unreadCount()`: as nao lidas e nao dispensadas do usuario no escopo da empresa (`forCompany`:
/// as da empresa e as globais; sem empresa, so as globais).
pub async fn unread_count(user: i64, company: Option<i64>) -> laravel::Result<u64> {
    if !table_exists().await {
        return Ok(0);
    }
    let count = match company {
        Some(company) => db::query!(
            "SELECT COUNT(*) FROM ptah_notifications WHERE user_id = {user} AND (company_id = {company} OR company_id IS NULL) AND read_at IS NULL AND dismissed_at IS NULL"
        )
        .scalar::<i64>()
        .await?,
        None => db::query!("SELECT COUNT(*) FROM ptah_notifications WHERE user_id = {user} AND company_id IS NULL AND read_at IS NULL AND dismissed_at IS NULL")
            .scalar::<i64>()
            .await?,
    };
    Ok(u64::try_from(count.unwrap_or(0)).unwrap_or(0))
}

/// `list()`: as ativas (nao dispensadas) mais recentes. Cada linha leva `age` (segundos desde
/// `created_at`, para o "ha 5 minutos").
pub async fn list(user: i64, company: Option<i64>, limit: i64) -> laravel::Result<Vec<Map<String, Value>>> {
    if !table_exists().await {
        return Ok(Vec::new());
    }
    let limit = limit.max(0);
    let rows = match company {
        Some(company) => (if crate::dialect::mysql() { db::query!(
                "SELECT id, type, category, title, body, icon, url, action_label, read_at, created_at, \
                TIMESTAMPDIFF(SECOND, created_at, LOCALTIMESTAMP) AS age FROM ptah_notifications \
                WHERE user_id = {user} AND (company_id = {company} OR company_id IS NULL) AND dismissed_at IS NULL \
                ORDER BY created_at DESC, id DESC LIMIT {limit}"
                ) } else { db::query!(
            "SELECT id, type, category, title, body, icon, url, action_label, read_at, created_at, \
             CAST(EXTRACT(EPOCH FROM (LOCALTIMESTAMP - created_at)) AS bigint) AS age FROM ptah_notifications \
             WHERE user_id = {user} AND (company_id = {company} OR company_id IS NULL) AND dismissed_at IS NULL \
             ORDER BY created_at DESC, id DESC LIMIT {limit}"
        ) })
        .select_as::<JsonRow>()
        .await?,
        None => (if crate::dialect::mysql() { db::query!(
                "SELECT id, type, category, title, body, icon, url, action_label, read_at, created_at, \
                TIMESTAMPDIFF(SECOND, created_at, LOCALTIMESTAMP) AS age FROM ptah_notifications \
                WHERE user_id = {user} AND company_id IS NULL AND dismissed_at IS NULL \
                ORDER BY created_at DESC, id DESC LIMIT {limit}"
                ) } else { db::query!(
            "SELECT id, type, category, title, body, icon, url, action_label, read_at, created_at, \
             CAST(EXTRACT(EPOCH FROM (LOCALTIMESTAMP - created_at)) AS bigint) AS age FROM ptah_notifications \
             WHERE user_id = {user} AND company_id IS NULL AND dismissed_at IS NULL \
             ORDER BY created_at DESC, id DESC LIMIT {limit}"
        ) })
        .select_as::<JsonRow>()
        .await?,
    };
    Ok(rows.into_iter().map(|JsonRow(r)| r).collect())
}

/// `markRead()`: o dono vai no WHERE — o id de outra pessoa nao muda nada e devolve false.
pub async fn mark_read(id: i64, user: i64) -> laravel::Result<bool> {
    if !table_exists().await {
        return Ok(false);
    }
    let changed = db::table(TABLE).filter(col("id").eq(id) & col("user_id").eq(user)).update(Values::new().set("read_at", crate::dialect::now())).await?;
    Ok(changed > 0)
}

/// `markAllRead()`: as nao lidas do usuario no escopo da empresa; quantas marcou.
pub async fn mark_all_read(user: i64, company: Option<i64>) -> laravel::Result<u64> {
    if !table_exists().await {
        return Ok(0);
    }
    let changed = match company {
        Some(company) => db::query!(
            "UPDATE ptah_notifications SET read_at = CURRENT_TIMESTAMP WHERE user_id = {user} AND (company_id = {company} OR company_id IS NULL) AND read_at IS NULL"
        )
        .update()
        .await?,
        None => db::query!("UPDATE ptah_notifications SET read_at = CURRENT_TIMESTAMP WHERE user_id = {user} AND company_id IS NULL AND read_at IS NULL")
            .update()
            .await?,
    };
    Ok(changed)
}

/// `dismiss()`: esconde (`dismissed_at`), com o mesmo dono no WHERE.
pub async fn dismiss(id: i64, user: i64) -> laravel::Result<bool> {
    if !table_exists().await {
        return Ok(false);
    }
    let changed = db::table(TABLE).filter(col("id").eq(id) & col("user_id").eq(user)).update(Values::new().set("dismissed_at", crate::dialect::now())).await?;
    Ok(changed > 0)
}

/// `purgeRead()`: apaga as LIDAS ha mais de `days` dias (contados do `read_at`; sem `days`, o
/// `retention_days`), em lotes por id. As nao lidas nunca saem por aqui. `dry_run` so conta.
pub async fn purge_read(days: Option<i64>, chunk: i64, dry_run: bool) -> laravel::Result<u64> {
    if !table_exists().await {
        return Ok(0);
    }
    let days = days.unwrap_or_else(|| current().retention_days).max(0);
    let interval = format!("{days} days");
    if dry_run {
        let count = (if crate::dialect::mysql() { db::query!("SELECT COUNT(*) FROM ptah_notifications WHERE read_at IS NOT NULL AND read_at < LOCALTIMESTAMP - INTERVAL {days} DAY") } else { db::query!("SELECT COUNT(*) FROM ptah_notifications WHERE read_at IS NOT NULL AND read_at < LOCALTIMESTAMP - CAST({interval} AS interval)") })
            .scalar::<i64>()
            .await?
            .unwrap_or(0);
        return Ok(u64::try_from(count).unwrap_or(0));
    }
    let chunk = chunk.max(1);
    let mut deleted = 0;
    loop {
        let removed = (if crate::dialect::mysql() { db::query!(
                "DELETE FROM ptah_notifications WHERE id IN (SELECT id FROM (SELECT id FROM ptah_notifications WHERE read_at IS NOT NULL AND read_at < LOCALTIMESTAMP - INTERVAL {days} DAY ORDER BY id LIMIT {chunk}) AS oldest)"
                ) } else { db::query!(
            "DELETE FROM ptah_notifications WHERE id IN (SELECT id FROM ptah_notifications WHERE read_at IS NOT NULL AND read_at < LOCALTIMESTAMP - CAST({interval} AS interval) ORDER BY id LIMIT {chunk})"
        ) })
        .delete()
        .await?;
        deleted += removed;
        if removed < chunk as u64 {
            break;
        }
    }
    Ok(deleted)
}

/// `safeUrl()`: `javascript:`, `data:`, `vbscript:` (lidos como o navegador le) viram None — na
/// hora de desenhar e de redirecionar, o que neutraliza tambem as linhas ja gravadas.
pub fn safe_url(url: Option<&str>) -> Option<String> {
    let url = url.filter(|u| !u.is_empty())?;
    crate::render::safe_url(url).then(|| url.to_owned())
}

// ── Os helpers (ptah_notify, ptah_notify_role, ptah_notify_all) ─────────────

/// `ptah_notify($userId, $data)`: 1 escrita, 0 com o modulo desligado ou sem a tabela.
pub async fn notify(user: i64, data: Notification) -> laravel::Result<u64> {
    to_user(user, &data).await
}

/// `ptah_notify(null, $data)`: para quem esta logado neste pedido (0 sem ninguem, ou com um id
/// que nao e inteiro — a coluna `user_id` e bigint).
pub async fn notify_current(request: &Request, data: Notification) -> laravel::Result<u64> {
    match crate::permission::service::user_of(request).await? {
        Some(user) => to_user(user, &data).await,
        None => Ok(0),
    }
}

/// `ptah_notify_role($role, $data, $companyId)`: quantas escreveu.
pub async fn notify_role(role: &str, data: Notification, company: Option<i64>) -> laravel::Result<u64> {
    to_role(role, &data, company, None).await
}

/// `ptah_notify_all($data, $companyId, $onlyStaff)`: quantas escreveu.
pub async fn notify_all(data: Notification, company: Option<i64>, only_staff: bool) -> laravel::Result<u64> {
    to_all(&data, company, only_staff, None).await
}

// ── O tempo real (PtahNotificationCreated) ──────────────────────────────────

/// Disparado a cada `push` com `PTAH_NOTIFICATIONS_BROADCAST=true`. Leva so o id — nunca o
/// titulo nem o corpo: o payload passa pelo servidor de websocket; o sino rele a linha, escopada
/// ao usuario logado.
#[derive(Event)]
#[event(broadcast)]
pub struct PtahNotificationCreated {
    pub notification_id: i64,
    pub user_id: i64,
}

impl Broadcast for PtahNotificationCreated {
    fn broadcast_on(&self) -> laravel::Result<Vec<Channel>> {
        Ok(vec![Channel::private(format!("{CHANNEL_PREFIX}{}", self.user_id))?])
    }

    fn broadcast_as(&self) -> &str {
        EVENT_NAME
    }

    fn broadcast_with(&self) -> laravel::Result<Value> {
        Ok(json!({ "id": self.notification_id }))
    }
}

/// O evento depois de gravar; uma falha (driver ausente, conexao errada) fica no log e nunca
/// esconde que a linha ja foi gravada.
async fn broadcast_created(id: i64, user: i64) {
    if !current().broadcast {
        return;
    }
    if let Err(error) = (PtahNotificationCreated { notification_id: id, user_id: user }).dispatch().await {
        tracing::warn!(notification_id = id, %error, "[Ptah] Failed to broadcast notification created event");
    }
}

/// O canal privado `ptah.notifications.{userId}`: so o proprio usuario assina (e so com
/// `PTAH_NOTIFICATIONS_BROADCAST=true`). No `src/routes/channels.rs` do app (o `ptah:install`
/// poe): `ptah::notification_channels(channel);`.
pub fn channels(channel: &mut Channels) {
    channel.private("ptah.notifications.{userId}", authorize_channel);
}

async fn authorize_channel(Params(owner): Params<String>, request: Request) -> laravel::Result<bool> {
    let settings = current();
    if !settings.enabled || !settings.broadcast {
        return Ok(false);
    }
    let user = crate::permission::service::user_of(&request).await?;
    Ok(channel_allows(user, &owner))
}

/// `(int) $user->getAuthIdentifier() === (int) $userId`, sem visitante.
pub(crate) fn channel_allows(user: Option<i64>, owner: &str) -> bool {
    user.is_some_and(|id| owner.trim().parse::<i64>().ok() == Some(id))
}

/// O ouvinte que o sino registra (`BroadcastListener::describe`): o canal deste usuario.
pub(crate) fn listener(user: Option<i64>) -> Value {
    match user {
        Some(id) if current().broadcast => json!({ "type": "private", "channel": format!("{CHANNEL_PREFIX}{id}"), "event": format!(".{EVENT_NAME}") }),
        _ => Value::Null,
    }
}

// ── O comando ───────────────────────────────────────────────────────────────

/// Deletes the READ notifications older than the window (DESTRUCTIVE; `--dry-run` only counts). The
/// PHP ptah does not have this command yet (only the `purgeRead()` of the service).
#[command("ptah:notification-prune")]
pub async fn prune(
    /// The window in days (default: PTAH_NOTIFICATIONS_RETENTION_DAYS, 30).
    #[arg(long)]
    days: Option<i64>,
    /// How many rows per batch.
    #[arg(long, default_value_t = 1000)]
    chunk: i64,
    /// Only counts.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let settings = current();
    if !settings.enabled {
        console.warn("The notifications module is off (PTAH_MODULE_NOTIFICATIONS=false): nothing to do.");
        return Ok(0);
    }
    if !table_exists().await {
        console.warn("The ptah_notifications table does not exist: run `laravel migrate`.");
        return Ok(0);
    }
    let days = days.unwrap_or(settings.retention_days);
    if days < 1 {
        console.error(format!("--days must be >= 1 (got: {days}) — refused, so as not to delete every read notification."));
        return Ok(1);
    }
    let count = purge_read(Some(days), chunk, dry_run).await?;
    if dry_run {
        console.info(format!("Preview: {count} notification(s) read more than {days} day(s) ago would be removed (nothing was deleted)."));
    } else if count == 0 {
        console.info(format!("No notification read more than {days} day(s) ago — nothing to remove."));
    } else {
        console.info(format!("Removed {count} notification(s) read more than {days} day(s) ago."));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desligado_por_padrao_como_no_php() {
        let cfg = NotificationsConfig::defaults();
        assert!(!cfg.enabled && !cfg.broadcast);
        assert_eq!((cfg.dropdown_limit, cfg.retention_days, cfg.poll_ms()), (20, 30, Some(60_000)));
        let source = include_str!("mod.rs");
        for line in [
            "#[env(\"PTAH_MODULE_NOTIFICATIONS\", default = false)]",
            "#[env(\"PTAH_NOTIFICATIONS_POLL\", default = \"60s\")]",
            "#[env(\"PTAH_NOTIFICATIONS_BROADCAST\", default = false)]",
            "#[env(\"PTAH_NOTIFICATIONS_QUEUE_CONNECTION\")]",
            "#[env(\"PTAH_NAVBAR_NOTIFICATIONS\")]",
        ] {
            assert!(source.contains(line), "{line}");
        }
        // Fora de uma requisicao o servico e neutro (o modulo desligado): sem consulta.
        assert!(!current().enabled);
    }

    #[test]
    fn intervalo_do_sino() {
        // wire_poll_is_present_with_a_valid_interval_and_absent_when_disabled / polling_off_answers_a_null_interval
        assert_eq!(poll_ms("60s"), Some(60_000));
        assert_eq!(poll_ms("1500ms"), Some(1500));
        assert_eq!(poll_ms(" 30s "), Some(30_000));
        for off in ["none", "NONE", "", "0s", "abc", "60", "1.5s", "-5s", "s"] {
            assert_eq!(poll_ms(off), None, "{off}");
        }
    }

    #[test]
    fn lugar_do_sino() {
        // default_state / hidden_state / component_state (NavbarSlot)
        assert_eq!(slot(None), Slot::Default);
        assert_eq!(slot(Some("  ")), Slot::Default);
        for hidden in ["none", "OFF", "hidden", "false", "0", " None "] {
            assert_eq!(slot(Some(hidden)), Slot::Hidden, "{hidden}");
        }
        assert_eq!(slot(Some("ptah-notification-bell")), Slot::Component);
    }

    #[test]
    fn payload_so_com_as_chaves_permitidas() {
        // user_id_inside_data_is_ignored_the_owner_is_always_the_argument
        let data = Notification::from_json(&json!({ "title": "Oi", "user_id": 99, "body": "b", "extra": 1, "company_id": null }));
        assert_eq!(data.data().keys().cloned().collect::<Vec<_>>(), ["title", "body", "company_id"]);
        // withCompany: a empresa do envio so quando os dados nao dizem nada.
        assert_eq!(Notification::new("x").with_company(Some(3)).data()["company_id"], json!(3));
        assert_eq!(data.with_company(Some(3)).data()["company_id"], Value::Null, "company_id nulo explicito e global");
        let built = Notification::new("t").kind("warning").category("c").body("b").icon("bx bx-bell").url("/a").action_label("Abrir").dedupe_key("k").company(Some(7));
        assert_eq!(built.data().len(), 9);
    }

    #[test]
    fn payload_cabe_nas_colunas() {
        // a_title_over_180_chars_is_truncated_and_the_insert_succeeds (e as outras colunas curtas)
        let long = "a".repeat(200);
        let fitted = fit(&Notification::new(long.clone()).icon("i".repeat(80)).url(format!("/x?{}", "q".repeat(600))).kind("k".repeat(30)));
        assert_eq!(fitted.data()["title"].as_str().unwrap().chars().count(), 180);
        assert_eq!(fitted.data()["icon"].as_str().unwrap().len(), 60);
        assert_eq!(fitted.data()["type"].as_str().unwrap().len(), 20);
        assert_eq!(fitted.data()["url"], Value::Null, "uma URL cortada levaria a outro lugar");
        let ok = fit(&Notification::new("Pedido #42").url("/orders/42"));
        assert_eq!(ok, Notification::new("Pedido #42").url("/orders/42"));
    }

    #[test]
    fn url_segura() {
        // NotificationServiceSafeUrlTest + a_malicious_url_never_becomes_an_href_or_a_redirect_target
        assert_eq!(safe_url(None), None);
        assert_eq!(safe_url(Some("")), None);
        assert_eq!(safe_url(Some("/orders/1")).as_deref(), Some("/orders/1"));
        assert_eq!(safe_url(Some("https://x.test/a")).as_deref(), Some("https://x.test/a"));
        for bad in ["javascript:alert(1)", "JaVaScRiPt:alert(1)", "java\tscript:alert(1)", "data:text/html,x", "vbscript:x", "\u{1}javascript:alert(1)"] {
            assert_eq!(safe_url(Some(bad)), None, "{bad:?}");
        }
    }

    #[test]
    fn canal_so_do_proprio_usuario() {
        // NotificationBroadcastChannelTest / the_event_broadcasts_on_the_users_private_channel_with_the_documented_name
        assert!(channel_allows(Some(7), "7"));
        assert!(!channel_allows(Some(7), "8"));
        assert!(!channel_allows(None, "7"), "visitante nao assina");
        assert!(!channel_allows(Some(7), "abc"));
        let event = PtahNotificationCreated { notification_id: 5, user_id: 7 };
        assert_eq!(event.broadcast_as(), "ptah.notification.created");
        assert_eq!(event.broadcast_with().unwrap(), json!({ "id": 5 }), "nunca o titulo nem o corpo");
        let channels = event.broadcast_on().unwrap();
        assert_eq!(channels.len(), 1);
        assert_eq!(format!("{:?}", channels[0]).contains("ptah.notifications.7"), true, "{:?}", channels[0]);
        // Sem o broadcast ligado (o padrao), o sino nao nomeia canal nenhum.
        assert_eq!(listener(Some(7)), Value::Null);
    }
}
