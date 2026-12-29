//! As acoes de visitante (AuthApiController do ptah PHP, com as regras das
//! paginas Livewire LoginPage, TwoFactorChallengePage, ForgotPasswordPage e
//! ResetPasswordPage): config, login, two-factor, two-factor/email,
//! forgot-password, reset-password e logout.

use laravel::auth::{Auth, Passwords};
use laravel::hash::Password;
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::time::ToSpan;
use serde_json::{Value, json};

use crate::lang::t;
use super::respond::{self, Rules, answer, msg, too_many};
use super::store::{self, NOTICE, PENDING, UserRef};
use super::{AuthUser, mail, options};

/// O que as telas de login precisam para se desenhar (`GET auth/config`).
/// Tambem vai embutido na pagina (pages.rs), para o aviso e o `status`
/// lidos uma vez chegarem a tela.
pub async fn config_value(request: &Request) -> laravel::Result<Value> {
    let session = request.session()?;
    let opts = options();
    let pending: Option<Value> = session.get(PENDING).filter(|v: &Value| !v.is_null());
    let method = match &pending {
        Some(id) => {
            let row = UserRef { id: id.clone() }.row().await?;
            Some(if store::two_factor_type(&row).as_deref() == Some("email") { "email" } else { "totp" })
        }
        None => None,
    };
    let notice: Option<Value> = session.pull(NOTICE);
    let (logo, logo_dark) = crate::settings::current().brand_logos();

    Ok(json!({
        "app": laravel::config().app.name,
        "logo": logo,
        "logo_dark": logo_dark,
        "locale": crate::lang::current().code(),
        "remember_me": opts.remember_me,
        "home": opts.home,
        "urls": { "login": "/login", "forgot": "/forgot-password", "two_factor": "/two-factor-challenge" },
        "signed_in": request.authenticated().await?,
        "two_factor_pending": pending.is_some(),
        "two_factor_method": method,
        "two_factor_notice": notice,
        "status": session.get::<String>("status"),
    }))
}

pub async fn config<U: AuthUser>(request: Request) -> laravel::Result<Json<Value>> {
    Ok(Json(config_value(&request).await?))
}

/// A pagina que o `Authenticate` barrou antes do login, ou a home.
fn landing(request: &Request) -> String {
    request
        .session()
        .ok()
        .and_then(|s| s.pull::<String>("url.intended"))
        .unwrap_or_else(|| options().home.clone())
}

fn retry_seconds(error: &laravel::rate_limit::TooManyAttempts) -> u64 {
    error.retry_after().as_secs().max(1)
}

pub async fn login<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let body = respond::body(&request);
    let email = respond::input(&body, "email");
    let password = respond::input(&body, "password");
    let remember = respond::boolean(&body, "remember");

    let mut rules = Rules::new();
    rules.required("email", &email).email("email", &email).required("password", &password);
    if !rules.passes() {
        return Ok(rules.response());
    }

    // 5 tentativas erradas por e-mail+IP; a 6a espera.
    let key = format!("ptah-login|{}|{}", email.to_lowercase(), request.ip());
    let limit = Limit::per_minute(5);
    if let Err(blocked) = rate_limit::check(&key, limit).await? {
        let error = too_many(t(msg::TOO_MANY), retry_seconds(&blocked));
        return Ok(answer(false, json!({ "two_factor": false, "redirect": null, "error": error })));
    }

    let Some(user) = auth.validate(&email, &Password::from(password)).await? else {
        rate_limit::hit(&key, limit).await?;
        return Ok(answer(false, json!({ "two_factor": false, "redirect": null, "error": t(msg::INVALID_CREDENTIALS) })));
    };
    rate_limit::clear(&key).await?;

    let session = request.session()?;
    let account = UserRef::of::<U>(&user.auth_id())?;
    let row = account.row().await?;

    // 2FA ativo: ninguem entra ainda; a sessao guarda quem espera o codigo.
    if store::two_factor_enabled(&row) {
        session.regenerate()?;
        session.put(PENDING, &account.id);
        session.forget(NOTICE);
        // Por e-mail o codigo sai junto com o login; se o envio falhar, a
        // tela avisa e o "reenviar" esta la.
        if store::two_factor_type(&row).as_deref() == Some("email") {
            let email = store::text(&row, "email").unwrap_or_default();
            match store::send_email_code(&account, &row).await {
                Ok(()) => session.put(NOTICE, json!({ "ok": true, "text": t(msg::EMAIL_SENT).replace(":email", &email) })),
                Err(error) => {
                    laravel::report(error);
                    session.put(NOTICE, json!({ "ok": false, "text": t(msg::EMAIL_SEND_FAILED) }));
                }
            }
        }
        return Ok(answer(true, json!({ "two_factor": true, "redirect": "/two-factor-challenge", "error": null })));
    }

    session.forget(PENDING);
    auth.login(&user).remember(remember && options().remember_me).await?;

    let response = answer(true, json!({ "two_factor": false, "redirect": landing(&request), "error": null }));
    // A aparencia salva vira o cookie (o PHP a semeia no login): a tela de login a pinta depois.
    Ok(crate::document::remember_appearance(response, &account).await)
}

fn pending_or_409(request: &Request) -> laravel::Result<Value> {
    let session = request.session()?;
    match session.get::<Value>(PENDING).filter(|v| !v.is_null()) {
        Some(id) => Ok(id),
        None => Err(laravel::abort_with(409, t("auth_no_pending_code"))),
    }
}

/// Quantas tentativas o limite ja contou.
async fn attempts(key: &str, limit: Limit, max: u32) -> laravel::Result<u32> {
    Ok(match rate_limit::check(key, limit).await? {
        Ok(quota) => max.saturating_sub(quota.remaining()),
        Err(_) => max,
    })
}

pub async fn two_factor<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let id = pending_or_409(&request)?;
    let body = respond::body(&request);
    let code = respond::input(&body, "code");
    let recovery = respond::boolean(&body, "recovery");

    let mut rules = Rules::new();
    rules.required("code", &code);
    if !rules.passes() {
        return Ok(rules.response());
    }

    let account = UserRef { id };
    // 5 erros por usuario+IP por minuto, e um teto de 10 por usuario em 15 min
    // (rodar o IP nao multiplica as tentativas).
    let key = format!("ptah-2fa|{}|{}", account.tag(), request.ip());
    let user_key = format!("ptah-2fa-user|{}", account.tag());
    let limit = Limit::per_minute(5);
    let user_limit = Limit::per(10, 15.minutes());
    let first = rate_limit::check(&key, limit).await?;
    let second = rate_limit::check(&user_key, user_limit).await?;
    if first.is_err() || second.is_err() {
        let seconds = [first.err(), second.err()].iter().flatten().map(retry_seconds).max().unwrap_or(60);
        return Ok(answer(false, json!({ "redirect": null, "error": too_many(t(msg::TOO_MANY), seconds) })));
    }

    let typed: U::Id = serde_json::from_value(account.id.clone())?;
    let Some(user) = U::find_by_id(&typed).await? else { laravel::abort!(404) };
    let row = account.row().await?;
    let is_email = store::two_factor_type(&row).as_deref() == Some("email");

    let valid = if recovery {
        let mut list = store::recovery_codes(&row);
        let used = super::codes::consume_recovery(&mut list, &code);
        if used {
            store::save_recovery_codes(&account, &row, &list).await?;
        }
        used
    } else if is_email {
        store::verify_email_code(&account, &code).await?
    } else {
        match store::totp_secret(&row) {
            Some(secret) => store::verify_totp(&account, &secret, &code).await?,
            None => false,
        }
    };

    if !valid {
        rate_limit::hit(&key, limit).await?;
        rate_limit::hit(&user_key, user_limit).await?;
        // O codigo por e-mail morre depois de 5 erros.
        if is_email && attempts(&user_key, user_limit, 10).await? >= 5 {
            store::forget_email_code(&account).await?;
        }
        return Ok(answer(false, json!({ "redirect": null, "error": t(msg::CODE_INVALID) })));
    }

    rate_limit::clear(&key).await?;
    rate_limit::clear(&user_key).await?;
    let session = request.session()?;
    session.forget(PENDING);
    session.forget(NOTICE);
    // login() troca o id da sessao (fixacao de sessao).
    auth.login(&user).await?;

    let response = answer(true, json!({ "redirect": landing(&request), "error": null }));
    Ok(crate::document::remember_appearance(response, &account).await)
}

pub async fn two_factor_email<U: AuthUser>(request: Request) -> laravel::Result<Response> {
    let account = UserRef { id: pending_or_409(&request)? };

    // 3 envios por minuto por usuario+IP: nada de encher a caixa de alguem.
    let key = format!("ptah-2fa-send|{}|{}", account.tag(), request.ip());
    let limit = Limit::per_minute(3);
    if let Err(blocked) = rate_limit::check(&key, limit).await? {
        let error = too_many(t(msg::EMAIL_RATE_LIMITED), retry_seconds(&blocked));
        return Ok(answer(false, json!({ "message": null, "error": error })));
    }
    rate_limit::hit(&key, limit).await?;

    let row = account.row().await?;
    if row.is_empty() {
        laravel::abort!(404);
    }
    store::send_email_code(&account, &row).await?;
    let email = store::text(&row, "email").unwrap_or_default();

    Ok(answer(true, json!({ "message": t(msg::EMAIL_SENT).replace(":email", &email), "error": null })))
}

pub async fn forgot<U: AuthUser>(passwords: Passwords<U>, request: Request) -> laravel::Result<Response> {
    let body = respond::body(&request);
    let email = respond::input(&body, "email");

    let mut rules = Rules::new();
    rules.required("email", &email).email("email", &email);
    if !rules.passes() {
        return Ok(rules.response());
    }

    // 3 pedidos por e-mail+IP e 10 por IP a cada 5 minutos.
    let key = format!("ptah-forgot|{}|{}", email.to_lowercase(), request.ip());
    let ip_key = format!("ptah-forgot-ip|{}", request.ip());
    let limit = Limit::per(3, 5.minutes());
    let ip_limit = Limit::per(10, 5.minutes());
    if let Err(blocked) = rate_limit::check(&key, limit).await? {
        return Ok(answer(false, json!({ "message": null, "error": too_many(t(msg::TOO_MANY), retry_seconds(&blocked)) })));
    }
    if let Err(blocked) = rate_limit::check(&ip_key, ip_limit).await? {
        return Ok(answer(false, json!({ "message": null, "error": too_many(t(msg::TOO_MANY), retry_seconds(&blocked)) })));
    }
    rate_limit::hit(&key, limit).await?;
    rate_limit::hit(&ip_key, ip_limit).await?;

    // O link vai para a pagina do ptah. A resposta e a mesma exista ou nao a
    // conta; uma falha de envio so vai para o log.
    let origin = request.origin();
    let target = email.clone();
    let sent = passwords
        .send_reset_link_with(&email, async move |_user, token| {
            let url = format!("{origin}/reset-password/{}?email={}", super::totp::url_encode(&token), super::totp::url_encode(&target));
            mail::reset_link(&target, url).await
        })
        .await;
    if let Err(error) = sent {
        laravel::report(error);
    }

    Ok(answer(true, json!({ "message": t(msg::LINK_SENT), "error": null })))
}

pub async fn reset<U: AuthUser>(passwords: Passwords<U>, request: Request) -> laravel::Result<Response> {
    let body = respond::body(&request);
    let token = respond::input(&body, "token");
    let email = respond::input(&body, "email");
    let password = respond::input(&body, "password");
    let confirmation = respond::input(&body, "password_confirmation");

    let mut rules = Rules::new();
    rules
        .required("email", &email)
        .email("email", &email)
        .required("password", &password)
        .min("password", &password, 8)
        .max_bytes("password", &password, 72)
        .confirmed("password", &password, &confirmation)
        .required("password_confirmation", &confirmation);
    if !rules.passes() {
        return Ok(rules.response());
    }

    let refused = || answer(false, json!({ "redirect": null, "message": null, "error": t(msg::RESET_INVALID) }));
    if token.is_empty() || passwords.validate(&email, &token).await?.is_none() {
        return Ok(refused());
    }
    // reset() troca a senha, invalida o token e derruba as sessoes da conta.
    let user = match passwords.reset(&email, &token, &Password::from(password)).await {
        Ok(user) => user,
        // Outro pedido usou o token entre o validate e o reset.
        Err(error) => {
            laravel::report(error);
            return Ok(refused());
        }
    };
    // E o "lembrar-me" de todo aparelho (o remember_token novo do ptah PHP).
    let account = UserRef::of::<U>(&user.auth_id())?;
    let row = account.row().await?;
    if row.contains_key("remember_token") {
        let token = super::codes::random_string(60)?;
        account.update(laravel::db::Values::new().set("remember_token", token), &row).await?;
    }

    request.session()?.flash("status", t(msg::RESET_OK));

    Ok(answer(true, json!({ "redirect": "/login", "message": t(msg::RESET_OK), "error": null })))
}

pub async fn logout<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    crate::impersonation::sign_out(&auth, &request).await?;
    Ok(Json(json!({ "ok": true, "redirect": "/login" })).into_response())
}

/// O `POST /logout` das paginas (formulario comum): sai e volta ao login.
pub async fn logout_redirect<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Redirect> {
    crate::impersonation::sign_out(&auth, &request).await?;
    Ok(Redirect::to("/login"))
}
