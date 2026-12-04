//! Os e-mails do modulo: o codigo do 2FA (Mail/TwoFactorCodeMail e a view
//! mail/two-factor-code do ptah PHP) e o link de redefinir a senha. Saem
//! na hora (nao na fila), pelo mailer padrao do app (`MAIL_MAILER`), no
//! idioma do ptah (`crate::lang`).

use laravel::mail::{self, Address, Mailable, Message};

use crate::lang::{self, Lang};
use crate::render::escape;

fn app_name() -> String {
    laravel::config().app.name.clone()
}

struct TwoFactorCode {
    code: String,
}

/// O codigo do 2FA: (assunto, html, texto).
fn two_factor_parts(lang: Lang, app: &str, code: &str) -> (String, String, String) {
    let t = |key: &'static str| lang::text(lang, key);
    let app_html = escape(app);
    let footer = escape(&lang::fill(t("mail_footer"), &[("app", app)]));
    let html = format!(
        "<!DOCTYPE html><html lang=\"{lang_attr}\"><head><meta charset=\"utf-8\"><title>{title} — {app_html}</title></head>\
         <body style=\"font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;background:#f4f4f5;margin:0;padding:0\">\
         <div style=\"max-width:560px;margin:40px auto;padding:0 16px\"><div style=\"background:#fff;border-radius:12px;overflow:hidden\">\
         <div style=\"background:#2563eb;padding:32px 40px;text-align:center\"><h1 style=\"color:#fff;font-size:22px;margin:0\">{app_html}</h1></div>\
         <div style=\"padding:36px 40px;color:#52525b;font-size:15px;line-height:1.6\">\
         <p>{hello}</p><p>{intro}</p>\
         <div style=\"background:#f4f4f5;border-radius:10px;text-align:center;padding:20px;margin:24px 0\">\
         <div style=\"font-size:38px;font-weight:800;letter-spacing:12px;color:#3f3f46;font-family:'Courier New',monospace\">{code_html}</div></div>\
         <p>{expires}</p>\
         <p style=\"font-size:13px;color:#a1a1aa\">{never}</p></div>\
         <div style=\"padding:20px 40px;border-top:1px solid #f0f0f0;text-align:center;font-size:12px;color:#a1a1aa\">\
         {footer}</div></div></div></body></html>",
        lang_attr = lang.html(),
        title = escape(t("mail_two_factor_title")),
        hello = escape(t("mail_hello")),
        intro = escape(t("mail_two_factor_intro")),
        // Um texto do catalogo, com o <strong> do PHP: nao vem do usuario.
        expires = t("mail_two_factor_expires_html"),
        never = escape(t("mail_two_factor_never_share")),
        code_html = escape(code),
    );
    let text = format!(
        "{}\n\n{}\n\n{}\n\n{}\n— {app}\n",
        t("mail_hello"),
        lang::fill(t("mail_two_factor_text_code"), &[("code", code)]),
        t("mail_two_factor_text_expires"),
        t("mail_two_factor_never_share"),
    );
    (lang::fill(t("mail_two_factor_subject"), &[("app", app)]), html, text)
}

/// O link de redefinir a senha: (assunto, html, texto).
fn reset_parts(lang: Lang, app: &str, url: &str) -> (String, String, String) {
    let t = |key: &'static str| lang::text(lang, key);
    let url_html = escape(url);
    let html = format!(
        "<!DOCTYPE html><html lang=\"{lang_attr}\"><head><meta charset=\"utf-8\"></head>\
         <body style=\"font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#52525b\">\
         <h1 style=\"font-size:20px\">{app_html}</h1>\
         <p>{intro}</p>\
         <p><a href=\"{url_html}\" style=\"display:inline-block;background:#2563eb;color:#fff;padding:10px 18px;border-radius:6px;text-decoration:none\">{button}</a></p>\
         <p>{expires}</p>\
         <p>{ignore}</p>\
         <p style=\"font-size:12px;color:#a1a1aa\">{fallback}</p></body></html>",
        lang_attr = lang.html(),
        app_html = escape(app),
        intro = escape(t("mail_reset_intro")),
        button = escape(t("mail_reset_button")),
        expires = escape(t("mail_reset_expires")),
        ignore = escape(t("mail_reset_ignore")),
        fallback = escape(&lang::fill(t("mail_reset_fallback"), &[("url", url)])),
    );
    let text = format!(
        "{}\n\n{}: {url}\n\n{} {}\n— {app}\n",
        t("mail_reset_intro"),
        t("mail_reset_button"),
        t("mail_reset_expires"),
        t("mail_reset_ignore"),
    );
    (lang::fill(t("mail_reset_subject"), &[("app", app)]), html, text)
}

impl Mailable for TwoFactorCode {
    fn build(&self) -> laravel::Result<Message> {
        let (subject, html, text) = two_factor_parts(lang::current(), &app_name(), &self.code);
        Ok(Message::new().subject(subject).html(html).text(text))
    }
}

struct ResetLink {
    url: String,
}

impl Mailable for ResetLink {
    fn build(&self) -> laravel::Result<Message> {
        let (subject, html, text) = reset_parts(lang::current(), &app_name(), &self.url);
        Ok(Message::new().subject(subject).html(html).text(text))
    }
}

pub async fn two_factor_code(email: &str, code: &str) -> laravel::Result<()> {
    mail::to(Address::new(email)).send(TwoFactorCode { code: code.to_owned() }).await.map(|_| ())
}

pub async fn reset_link(email: &str, url: String) -> laravel::Result<()> {
    mail::to(Address::new(email)).send(ResetLink { url }).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails_nos_dois_idiomas() {
        let (subject, html, text) = two_factor_parts(Lang::PtBr, "Loja <A&B>", "123456");
        assert_eq!(subject, "Seu código de verificação — Loja <A&B>");
        assert!(html.contains("lang=\"pt-BR\"") && html.contains("Loja &lt;A&amp;B&gt;") && html.contains("<strong>10 minutos</strong>"));
        // O verificador do sandbox le o codigo do log por esta linha.
        assert!(text.contains("Seu código de verificação: 123456"));

        let (subject, html, text) = two_factor_parts(Lang::En, "Shop", "654321");
        assert_eq!(subject, "Your verification code — Shop");
        assert!(html.contains("lang=\"en\"") && html.contains("Hello,") && text.contains("Your verification code: 654321"));

        let (subject, html, text) = reset_parts(Lang::En, "Shop", "https://x.test/reset-password/t?email=a%40b");
        assert_eq!(subject, "Reset Password Notification — Shop");
        assert!(html.contains(">Reset Password</a>") && text.contains("Reset Password: https://x.test/reset-password/t?email=a%40b"));
        let (subject, _, text) = reset_parts(Lang::PtBr, "Shop", "u");
        assert_eq!(subject, "Redefinição de senha — Shop");
        assert!(text.contains("Redefinir senha: u"));
    }
}
