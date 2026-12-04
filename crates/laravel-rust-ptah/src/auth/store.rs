//! O que o modulo le e grava do usuario fora do model do app: as colunas do
//! 2FA e da foto (na tabela do model), os segredos cifrados, o codigo por
//! e-mail no cache e a aparencia em `user_preferences` (Services/Auth/
//! TwoFactorService e Models/UserPreference do ptah PHP).

use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use laravel::cache;
use laravel::crypt;
use laravel::db::{self, Values, col};
use laravel::time::ToSpan;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::codes::{self, EmailCode};
use super::totp;
use super::{AuthUser, appearance, mail};
use crate::row::JsonRow;

/// Chave da sessao: o login que espera o codigo do 2FA (a mesma do ptah PHP).
pub const PENDING: &str = "ptah.2fa.user_id";
/// Chave da sessao: o aviso do login (codigo enviado / nao enviado), entregue uma vez.
pub const NOTICE: &str = "ptah.2fa.notice";
/// Chave da sessao: o segredo TOTP em configuracao, ate um codigo confirmar.
pub const PENDING_TOTP: &str = "ptah.2fa.pending_setup";

static USERS: OnceLock<(&'static str, &'static str)> = OnceLock::new();

/// A tabela e a chave do usuario do app (do `AuthUser`).
pub(crate) fn set_users<U: AuthUser>() {
    let _ = USERS.set((U::table(), U::key_column()));
}

fn users() -> (&'static str, &'static str) {
    *USERS.get().unwrap_or(&("users", "id"))
}

/// A tabela e a chave do usuario do app (as telas de usuarios do RBAC).
pub(crate) fn users_table() -> (&'static str, &'static str) {
    users()
}

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// O id do usuario como valor do banco (inteiro ou texto, o tipo da chave).
pub fn db_key(id: &Value) -> db::Value<'static> {
    match id {
        Value::Number(n) if n.is_i64() => db::Value::BigInteger(n.as_i64()),
        Value::Number(n) => db::Value::Text(Some(n.to_string().into())),
        Value::String(s) => db::Value::Text(Some(s.clone().into())),
        other => db::Value::Text(Some(other.to_string().into())),
    }
}

/// O id como texto, para as chaves de cache e de limite.
pub fn id_tag(id: &Value) -> String {
    match id {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Um usuario pelo id: a linha da tabela, para o que o model nao tem.
#[derive(Debug, Clone)]
pub struct UserRef {
    pub id: Value,
}

impl UserRef {
    pub fn of<U: AuthUser>(id: &U::Id) -> laravel::Result<Self> {
        Ok(Self { id: serde_json::to_value(id)? })
    }

    pub fn tag(&self) -> String {
        id_tag(&self.id)
    }

    /// A linha inteira (nunca vai inteira para a resposta).
    pub async fn row(&self) -> laravel::Result<Map<String, Value>> {
        let (table, key) = users();
        let row = db::table(table).filter(col(key).eq(db_key(&self.id))).first::<JsonRow>().await?;
        Ok(row.map(|JsonRow(row)| row).unwrap_or_default())
    }

    /// Grava colunas da linha (e `updated_at`, se a tabela tiver), como o `forceFill()->save()`.
    pub async fn update(&self, mut values: Values, row: &Map<String, Value>) -> laravel::Result<()> {
        if row.contains_key("updated_at") {
            values = values.set("updated_at", db::raw!("CURRENT_TIMESTAMP"));
        }
        let (table, key) = users();
        db::table(table).filter(col(key).eq(db_key(&self.id))).update(values).await?;
        Ok(())
    }

    /// Outra linha ja usa este e-mail? (o `unique` do perfil).
    pub async fn email_taken(&self, email: &str) -> laravel::Result<bool> {
        let (table, key) = users();
        db::table(table)
            .filter(col("email").eq(email.to_owned()) & col(key).ne(db_key(&self.id)))
            .exists()
            .await
    }
}

pub fn text(row: &Map<String, Value>, column: &str) -> Option<String> {
    match row.get(column)? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Null => None,
        Value::String(_) => None,
        other => Some(other.to_string()),
    }
}

/// O 2FA esta ativo e confirmado (`isEnabled` do ptah PHP).
pub fn two_factor_enabled(row: &Map<String, Value>) -> bool {
    row.get("two_factor_confirmed_at").is_some_and(|v| !v.is_null())
}

/// `totp`, `email` ou nada.
pub fn two_factor_type(row: &Map<String, Value>) -> Option<String> {
    text(row, "two_factor_type")
}

/// O segredo cifrado no formato do `encrypt()` do PHP (texto serializado).
pub fn encrypt(plain: &str) -> laravel::Result<String> {
    crypt::encrypt_string(&codes::php_serialize(plain))
}

pub fn decrypt(payload: &str) -> laravel::Result<String> {
    Ok(codes::php_unserialize(&crypt::decrypt_string(payload)?))
}

pub fn totp_secret(row: &Map<String, Value>) -> Option<String> {
    decrypt(&text(row, "two_factor_secret")?).ok().filter(|s| !s.is_empty())
}

pub fn recovery_codes(row: &Map<String, Value>) -> Vec<String> {
    text(row, "two_factor_recovery_codes")
        .and_then(|enc| decrypt(&enc).ok())
        .and_then(|json| serde_json::from_str::<Vec<String>>(&json).ok())
        .unwrap_or_default()
}

pub async fn save_recovery_codes(user: &UserRef, row: &Map<String, Value>, list: &[String]) -> laravel::Result<()> {
    let enc = encrypt(&serde_json::to_string(list)?)?;
    user.update(Values::new().set("two_factor_recovery_codes", enc), row).await
}

/// Liga o TOTP com o segredo confirmado e os codigos de recuperacao (`confirmPendingTotp`).
pub async fn enable_totp(user: &UserRef, row: &Map<String, Value>, secret: &str, list: &[String]) -> laravel::Result<()> {
    let values = Values::new()
        .set("two_factor_secret", encrypt(secret)?)
        .set("two_factor_type", "totp")
        .set("two_factor_confirmed_at", db::raw!("CURRENT_TIMESTAMP"))
        .set("two_factor_recovery_codes", encrypt(&serde_json::to_string(list)?)?);
    user.update(values, row).await
}

/// Desliga o 2FA (`disable`).
pub async fn disable(user: &UserRef, row: &Map<String, Value>) -> laravel::Result<()> {
    let values = Values::new()
        .set("two_factor_secret", db::raw!("NULL"))
        .set("two_factor_recovery_codes", db::raw!("NULL"))
        .set("two_factor_confirmed_at", db::raw!("NULL"))
        .set("two_factor_type", db::raw!("NULL"));
    user.update(values, row).await
}

/// Confere um codigo do app autenticador. Um passo de tempo ja usado nao vale
/// de novo (o Google2FA do PHP aceitava o mesmo codigo outra vez).
pub async fn verify_totp(user: &UserRef, secret: &str, code: &str) -> laravel::Result<bool> {
    let Some(step) = totp::verify(secret, code, now_unix()) else { return Ok(false) };
    // Por segredo: um segredo novo nao herda os passos usados com o antigo.
    let fingerprint: String = Sha256::digest(secret.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
    let key = format!("ptah_2fa_totp_step_{}_{fingerprint}", user.tag());
    if cache::get::<u64>(&key).await?.is_some_and(|last| step <= last) {
        return Ok(false);
    }
    cache::put(&key, step, 3.minutes()).await?;
    Ok(true)
}

fn email_key(user: &UserRef) -> String {
    format!("ptah_2fa_email_{}", user.tag())
}

/// Gera e manda o codigo por e-mail; sem 2FA configurado, o tipo vira `email`
/// (`sendEmailCode` do ptah PHP: e assim que o perfil liga o 2FA por e-mail).
pub async fn send_email_code(user: &UserRef, row: &Map<String, Value>) -> laravel::Result<()> {
    let (code, stored) = EmailCode::issue(now_unix())?;
    cache::put(&email_key(user), &stored, 10.minutes()).await?;
    let email = text(row, "email").unwrap_or_default();
    if let Err(error) = mail::two_factor_code(&email, &code).await {
        cache::forget(&email_key(user)).await?;
        return Err(error);
    }
    if two_factor_type(row).is_none() {
        let values = Values::new().set("two_factor_type", "email").set("two_factor_confirmed_at", db::raw!("CURRENT_TIMESTAMP"));
        user.update(values, row).await?;
    }
    Ok(())
}

/// Confere o codigo por e-mail; certo, ele deixa de valer.
pub async fn verify_email_code(user: &UserRef, code: &str) -> laravel::Result<bool> {
    let Some(stored) = cache::get::<EmailCode>(&email_key(user)).await? else { return Ok(false) };
    if stored.matches(code, now_unix()) {
        cache::forget(&email_key(user)).await?;
        return Ok(true);
    }
    Ok(false)
}

pub async fn forget_email_code(user: &UserRef) -> laravel::Result<()> {
    cache::forget(&email_key(user)).await?;
    Ok(())
}

/// A aparencia salva (chave `theme`), ja conferida.
pub async fn theme(user: &UserRef) -> laravel::Result<Map<String, Value>> {
    Ok(appearance::sanitize(stored_theme_raw(user).await?.as_ref()))
}

/// A aparencia, so se o usuario salvou uma (a fonte do primeiro quadro; senao, o cookie).
pub async fn stored_theme(user: &UserRef) -> laravel::Result<Option<Map<String, Value>>> {
    Ok(stored_theme_raw(user)
        .await?
        .filter(|raw| raw.as_object().is_some_and(|map| !map.is_empty()))
        .map(|raw| appearance::sanitize(Some(&raw))))
}

async fn stored_theme_raw(user: &UserRef) -> laravel::Result<Option<Value>> {
    let row = db::table("user_preferences")
        .select(["value"])
        .filter(col("user_id").eq(db_key(&user.id)) & col("key").eq("theme"))
        .first::<JsonRow>()
        .await?;
    let raw = row.and_then(|JsonRow(mut r)| r.remove("value"));
    // Um valor json gravado como texto (outra versao) tambem vale.
    let raw = match raw {
        Some(Value::String(s)) => serde_json::from_str(&s).ok(),
        other => other,
    };
    Ok(raw)
}

pub async fn save_theme(user: &UserRef, theme: &Map<String, Value>) -> laravel::Result<()> {
    let row = Values::new()
        .set("user_id", db_key(&user.id))
        .set("key", "theme")
        .set("value", db::Value::json(json!(theme)))
        .set("group", "appearance")
        .set("created_at", db::raw!("CURRENT_TIMESTAMP"))
        .set("updated_at", db::raw!("CURRENT_TIMESTAMP"));
    db::table("user_preferences").upsert(row, ["user_id", "key"], ["value", "group", "updated_at"]).await?;
    Ok(())
}
