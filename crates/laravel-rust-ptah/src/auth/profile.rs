//! O perfil de quem esta logado (AuthApiController + Livewire/Auth/ProfilePage
//! do ptah PHP): nome/e-mail, senha, foto, aparencia e o 2FA. Toda mudanca
//! do 2FA (e a troca de e-mail) pede a senha atual.

use laravel::auth::Auth;
use laravel::db::{self, Values};
use laravel::hash::Password;
use laravel::http::UploadedFile;
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::storage;
use serde_json::{Map, Value, json};

use super::codes;
use crate::lang::t;
use super::respond::{self, Outcome, Rules, answer, msg, too_many};
use super::store::{self, PENDING_TOTP, UserRef};
use super::totp;
use super::{AuthUser, appearance, options};

/// Quem esta logado (as rotas ja passam pelo `Authenticate`).
async fn current<U: AuthUser>(auth: &Auth<U>) -> laravel::Result<(U, UserRef, Map<String, Value>)> {
    let Some(user) = auth.user().await? else { laravel::abort!(401) };
    let account = UserRef::of::<U>(&user.auth_id())?;
    let row = account.row().await?;
    Ok((user, account, row))
}

/// A URL da foto: um caminho absoluto ou URL completa vai como esta; senao, a do disco.
pub(crate) async fn photo_url(row: &Map<String, Value>) -> Option<String> {
    let path = store::text(row, "profile_photo_path")?;
    if path.starts_with("http://") || path.starts_with("https://") || path.starts_with('/') {
        return Some(path);
    }
    storage::disk(&options().profile_photo_disk).ok()?.url(&path).await.ok()
}

/// O perfil (types.ts: Profile).
async fn payload(account: &UserRef, row: &Map<String, Value>) -> laravel::Result<Value> {
    let opts = options();
    let theme = store::theme(account).await?;
    Ok(json!({
        "name": store::text(row, "name").unwrap_or_default(),
        "email": store::text(row, "email").unwrap_or_default(),
        "photo_url": photo_url(row).await,
        "two_factor": {
            "available": opts.two_factor,
            "enabled": store::two_factor_enabled(row),
            "type": store::two_factor_type(row).unwrap_or_default(),
        },
        "sessions_available": opts.session_protection,
        "appearance": appearance::payload(&theme),
    }))
}

/// O perfil como esta agora.
pub(super) async fn payload_of(account: &UserRef) -> laravel::Result<Value> {
    let row = account.row().await?;
    payload(account, &row).await
}

/// A resposta de toda acao: ok/erro, os erros de campo, os toasts e o perfil como ficou.
async fn reply(account: &UserRef, outcome: Outcome, extra: Value) -> laravel::Result<Response> {
    let mut body = json!({
        "error": outcome.error,
        "errors": Value::Object(outcome.errors.clone()),
        "messages": outcome.messages,
        "profile": payload_of(account).await?,
    });
    if let (Value::Object(target), Value::Object(fields)) = (&mut body, extra) {
        target.extend(fields);
    }
    Ok(answer(outcome.ok(), body))
}

pub async fn show<U: AuthUser>(auth: Auth<U>) -> laravel::Result<Json<Value>> {
    let (_, account, row) = current(&auth).await?;
    Ok(Json(payload(&account, &row).await?))
}

async fn password_matches<U: AuthUser>(auth: &Auth<U>, password: &str) -> laravel::Result<bool> {
    if password.is_empty() {
        return Ok(false);
    }
    auth.check_password(&Password::from(password)).await
}

pub async fn update<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let (_, account, row) = current(&auth).await?;
    let body = respond::body(&request);
    let name = respond::input(&body, "name");
    let email = respond::input(&body, "email");
    let password = respond::input(&body, "current_password");

    let mut rules = Rules::new();
    rules.required("name", &name).max("name", &name, 255);
    rules.required("email", &email).email("email", &email).max("email", &email, 255);
    if rules.passes() {
        rules.unique("email", account.email_taken(&email).await?);
    }
    if !rules.passes() {
        return Ok(rules.response());
    }

    let mut outcome = Outcome::default();
    let current_email = store::text(&row, "email").unwrap_or_default();
    let changed = email.trim().to_lowercase() != current_email.to_lowercase();
    // Trocar o e-mail pede a senha atual: com uma sessao roubada, o "esqueci a
    // senha" (e o codigo do 2FA por e-mail) iria para quem a roubou.
    if changed && !password_matches(&auth, &password).await? {
        outcome.wrong_password();
        return reply(&account, outcome, json!({})).await;
    }

    account.update(Values::new().set("name", name).set("email", email), &row).await?;
    outcome.toast(t(msg::PROFILE_UPDATED));
    reply(&account, outcome, json!({})).await
}

pub async fn password<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let (_, account, _) = current(&auth).await?;
    let body = respond::body(&request);
    let current_password = respond::input(&body, "current_password");
    let password = respond::input(&body, "password");
    let confirmation = respond::input(&body, "password_confirmation");

    let mut rules = Rules::new();
    rules
        .required("current_password", &current_password)
        .required("password", &password)
        .min("password", &password, 8)
        .max_bytes("password", &password, 72)
        .confirmed("password", &password, &confirmation);
    if !rules.passes() {
        return Ok(rules.response());
    }

    let mut outcome = Outcome::default();
    if !password_matches(&auth, &current_password).await? {
        outcome.error = Some(t(msg::PASSWORD_WRONG).into());
        return reply(&account, outcome, json!({})).await;
    }

    // Os outros aparelhos (sessoes e "lembrar-me") saem; este continua.
    auth.update_password(&Password::from(password)).await?;
    outcome.toast(t(msg::PASSWORD_UPDATED));
    reply(&account, outcome, json!({})).await
}

#[laravel::input]
#[validate(authenticated)]
pub struct PhotoForm {
    photo: Option<UploadedFile>,
}

/// Os tipos da regra `image` do Laravel (sem SVG, que pode levar script).
const IMAGE_TYPES: [&str; 5] = ["image/jpeg", "image/png", "image/gif", "image/bmp", "image/webp"];

pub async fn photo<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let (_, account, row) = current(&auth).await?;
    let form: PhotoForm = request.validate().await?;

    let mut rules = Rules::new();
    let Some(file) = form.photo else {
        rules.required("photo", "");
        return Ok(rules.response());
    };
    if !file.content_type().is_some_and(|t| IMAGE_TYPES.contains(&t)) {
        rules.image("photo");
    } else if file.size() > 2048 * 1024 {
        rules.max_kilobytes("photo", 2048);
    }
    if !rules.passes() {
        return Ok(rules.response());
    }

    let disk = options().profile_photo_disk.clone();
    let path = file.store("profile-photos").disk(disk.clone()).await?;
    account.update(Values::new().set("profile_photo_path", path), &row).await?;
    if let Some(old) = store::text(&row, "profile_photo_path").filter(|p| !p.contains("://") && !p.starts_with('/')) {
        storage::disk(&disk)?.delete(&old).await?;
    }

    let mut outcome = Outcome::default();
    outcome.toast(t(msg::PHOTO_UPDATED));
    reply(&account, outcome, json!({})).await
}

pub async fn remove_photo<U: AuthUser>(auth: Auth<U>) -> laravel::Result<Response> {
    let (_, account, row) = current(&auth).await?;
    if let Some(old) = store::text(&row, "profile_photo_path") {
        if !old.contains("://") && !old.starts_with('/') {
            storage::disk(&options().profile_photo_disk)?.delete(&old).await?;
        }
        account.update(Values::new().set("profile_photo_path", db::raw!("NULL")), &row).await?;
    }
    let mut outcome = Outcome::default();
    outcome.toast(t(msg::PHOTO_REMOVED));
    reply(&account, outcome, json!({})).await
}

/// Um ou mais eixos (light, dark, accent, text, density, fontsize), ou `reset: true`.
/// Valor fora da lista e ignorado sem aviso, como no ptah PHP.
/// `POST /ptah/appearance/theme-mode` (a rota `ptah.appearance.theme-mode` do ptah
/// PHP): o botao claro/escuro da barra do topo grava so o `mode` do tema.
pub async fn theme_mode<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let (_, account, _) = current(&auth).await?;
    let mode = respond::input(&respond::body(&request), "mode");
    if !matches!(mode.as_str(), "light" | "dark") {
        let mut rules = Rules::new();
        rules.required("mode", &mode);
        rules.selected("mode");
        return Ok(rules.response());
    }
    let mut theme = store::theme(&account).await?;
    theme.insert("mode".into(), json!(mode));
    store::save_theme(&account, &theme).await?;
    // O cookie espelha o tema: a tela de login (sem usuario) pinta a mesma escolha.
    Ok(StatusCode::NO_CONTENT.into_response().with_cookie(crate::document::appearance_cookie(&theme)))
}

pub async fn appearance<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let (_, account, _) = current(&auth).await?;
    let body = respond::body(&request);
    let mut outcome = Outcome::default();
    let mut theme = store::theme(&account).await?;

    if respond::boolean(&body, "reset") {
        appearance::reset(&mut theme);
        store::save_theme(&account, &theme).await?;
        outcome.toast(t(msg::APPEARANCE_UPDATED));
        return Ok(reply(&account, outcome, json!({})).await?.with_cookie(crate::document::appearance_cookie(&theme)));
    }

    for axis in appearance::AXES {
        let Some(value) = body.get(axis).and_then(Value::as_str) else { continue };
        if appearance::whitelist(axis).contains(&value) {
            theme.insert(axis.into(), json!(value));
            store::save_theme(&account, &theme).await?;
            outcome.toast(t(msg::APPEARANCE_UPDATED));
        }
    }
    Ok(reply(&account, outcome, json!({})).await?.with_cookie(crate::document::appearance_cookie(&theme)))
}

/// A senha atual do corpo confere? Senao, o erro vai no campo `current_password`.
async fn confirmed<U: AuthUser>(auth: &Auth<U>, body: &Map<String, Value>, outcome: &mut Outcome) -> laravel::Result<bool> {
    if password_matches(auth, &respond::input(body, "current_password")).await? {
        return Ok(true);
    }
    outcome.wrong_password();
    Ok(false)
}

pub async fn start_totp<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let (_, account, row) = current(&auth).await?;
    let body = respond::body(&request);
    let mut outcome = Outcome::default();
    let mut extra = json!({ "secret": null, "qr": null, "recovery_codes": [] });

    if options().two_factor && confirmed(&auth, &body, &mut outcome).await? {
        // Nada e gravado ate um codigo conferir: o autenticador que ja
        // funciona continua valendo. O segredo espera na sessao, cifrado.
        let secret = totp::generate_secret()?;
        let list = codes::recovery_codes()?;
        let email = store::text(&row, "email").unwrap_or_else(|| account.tag());
        let uri = totp::otpauth_uri(&laravel::config().app.name, &email, &secret);
        request.session()?.put(
            PENDING_TOTP,
            json!({ "secret": store::encrypt(&secret)?, "codes": store::encrypt(&serde_json::to_string(&list)?)? }),
        );
        extra = json!({ "secret": secret, "qr": totp::qr_data_uri(&uri), "recovery_codes": list });
    }
    reply(&account, outcome, extra).await
}

pub async fn confirm_totp<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let (_, account, row) = current(&auth).await?;
    let session = request.session()?;
    let pending: Option<Value> = session.get(PENDING_TOTP);
    let secret = pending
        .as_ref()
        .and_then(|p| p.get("secret"))
        .and_then(Value::as_str)
        .and_then(|enc| store::decrypt(enc).ok())
        .filter(|s| !s.is_empty());
    let Some(secret) = secret else {
        return Err(laravel::abort_with(409, t("auth_no_totp_setup")));
    };

    let mut outcome = Outcome::default();
    if !options().two_factor {
        return reply(&account, outcome, json!({})).await;
    }

    let body = respond::body(&request);
    let code = respond::input(&body, "code");
    let mut rules = Rules::new();
    rules.required("totp_code", &code).size("totp_code", &code, 6);
    if !rules.passes() {
        return Ok(rules.response());
    }

    if store::verify_totp(&account, &secret, &code).await? {
        let list: Vec<String> = pending
            .as_ref()
            .and_then(|p| p.get("codes"))
            .and_then(Value::as_str)
            .and_then(|enc| store::decrypt(enc).ok())
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        store::enable_totp(&account, &row, &secret, &list).await?;
        session.forget(PENDING_TOTP);
        outcome.toast(t(msg::TOTP_ENABLED));
    } else {
        outcome.error = Some(t(msg::TOTP_INVALID).into());
    }
    reply(&account, outcome, json!({})).await
}

pub async fn email_method<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let (_, account, row) = current(&auth).await?;
    let body = respond::body(&request);
    let mut outcome = Outcome::default();

    if options().two_factor && confirmed(&auth, &body, &mut outcome).await? {
        let key = format!("ptah-2fa-send|{}|{}", account.tag(), request.ip());
        let limit = Limit::per_minute(3);
        match rate_limit::check(&key, limit).await? {
            Err(blocked) => outcome.error = Some(too_many(t(msg::EMAIL_RATE_LIMITED), blocked.retry_after().as_secs())),
            Ok(_) => {
                rate_limit::hit(&key, limit).await?;
                store::send_email_code(&account, &row).await?;
                outcome.toast(t(msg::EMAIL_2FA_SENT));
            }
        }
    }
    reply(&account, outcome, json!({})).await
}

pub async fn disable<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let (_, account, row) = current(&auth).await?;
    request.session()?.forget(PENDING_TOTP);
    let body = respond::body(&request);
    let mut outcome = Outcome::default();

    if confirmed(&auth, &body, &mut outcome).await? {
        store::disable(&account, &row).await?;
        outcome.toast(t(msg::TWO_FACTOR_DISABLED));
    }
    reply(&account, outcome, json!({})).await
}

/// Ver os codigos de recuperacao, ou gerar outros (`regenerate: true`).
pub async fn recovery_codes<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let (_, account, row) = current(&auth).await?;
    let body = respond::body(&request);
    let regenerate = respond::boolean(&body, "regenerate");
    let mut outcome = Outcome::default();
    let mut list = Vec::new();

    if !(regenerate && !options().two_factor) && confirmed(&auth, &body, &mut outcome).await? {
        if regenerate {
            list = codes::recovery_codes()?;
            store::save_recovery_codes(&account, &row, &list).await?;
            outcome.toast(t(msg::RECOVERY_REGEN));
        } else {
            list = store::recovery_codes(&row);
        }
    }
    reply(&account, outcome, json!({ "recovery_codes": list })).await
}
