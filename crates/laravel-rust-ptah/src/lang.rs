//! Os textos do servidor em pt_BR e en: as mesmas chaves e frases do ptah PHP
//! (`resources/lang/{pt_BR,en}/ui.php`), para as duas versoes dizerem a mesma
//! coisa. As poucas chaves que o PHP nao tem (as mensagens do validador do
//! Laravel, os e-mails, "ha 5 minutos") ficam no fim, marcadas.
//!
//! O idioma e o `PTAH_LOCALE` (`ptah::PtahConfig::locale`), ou o
//! `AuthOptions::locale` do provider, que vence. `pt`, `pt_BR` e `pt-BR` dao
//! pt_BR; o resto, en (o fallback do PHP).

/// Um idioma com catalogo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    PtBr,
    En,
}

impl Lang {
    pub fn parse(raw: &str) -> Self {
        let raw = raw.trim().to_ascii_lowercase();
        if raw == "pt" || raw.starts_with("pt_") || raw.starts_with("pt-") { Self::PtBr } else { Self::En }
    }

    /// O codigo do ptah (`pt_BR`, `en`): o `locale` das telas do @ptah-ui/kit.
    pub fn code(self) -> &'static str {
        match self {
            Self::PtBr => "pt_BR",
            Self::En => "en",
        }
    }

    /// O `lang` do `<html>` (`pt-BR`).
    pub fn html(self) -> &'static str {
        match self {
            Self::PtBr => "pt-BR",
            Self::En => "en",
        }
    }
}

/// O idioma configurado.
pub fn current() -> Lang {
    if let Some(locale) = crate::auth::options().locale.as_deref() {
        return Lang::parse(locale);
    }
    Lang::parse(&crate::settings::current().locale)
}

/// O texto de `key` no idioma; uma chave que o catalogo nao tem volta como esta.
pub fn text(lang: Lang, key: &str) -> &str {
    match UI.iter().find(|(k, _, _)| *k == key) {
        Some((_, pt, en)) => match lang {
            Lang::PtBr => pt,
            Lang::En => en,
        },
        None => key,
    }
}

/// O texto de `key` no idioma configurado.
pub fn t(key: &str) -> &str {
    text(current(), key)
}

/// `t` com os `:nome` trocados (`tr("validation_min", &[("label", "Preco"), ("param", "0")])`).
pub fn tr(key: &str, replace: &[(&str, &str)]) -> String {
    fill(t(key), replace)
}

pub fn fill(template: &str, replace: &[(&str, &str)]) -> String {
    // Os nomes mais longos primeiro: `:count` antes de um `:c` hipotetico.
    let mut pairs: Vec<&(&str, &str)> = replace.iter().collect();
    pairs.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    let mut out = template.to_owned();
    for (name, value) in pairs {
        out = out.replace(&format!(":{name}"), value);
    }
    out
}

/// `trans_choice`: o texto `{1} um|[2,*] :count varios` do PHP, pela quantidade (com `:count`).
pub fn choice(key: &str, count: u64) -> String {
    let template = t(key);
    let forms: Vec<&str> = template.split('|').collect();
    let pick = |prefix: &str| forms.iter().find_map(|f| f.trim_start().strip_prefix(prefix)).map(str::trim_start);
    let chosen = if count == 1 { pick("{1}") } else { pick("[2,*]") }.or_else(|| forms.last().copied()).unwrap_or(template);
    fill(chosen, &[("count", &count.to_string())])
}

/// "ha 5 minutos" / "5 minutes ago" (o `diffForHumans` do Carbon).
pub fn ago(lang: Lang, seconds: u64) -> String {
    const UNITS: [(u64, &str); 7] = [
        (365 * 24 * 3600, "unit_year"),
        (30 * 24 * 3600, "unit_month"),
        (7 * 24 * 3600, "unit_week"),
        (24 * 3600, "unit_day"),
        (3600, "unit_hour"),
        (60, "unit_minute"),
        (1, "unit_second"),
    ];
    let (n, unit) = UNITS.iter().find(|(size, _)| seconds >= *size).map_or((1, "unit_second"), |(size, unit)| (seconds / size, unit));
    let (one, many) = text(lang, unit).split_once('|').unwrap_or(("", ""));
    let time = format!("{n} {}", if n == 1 { one } else { many });
    fill(text(lang, "ago"), &[("time", &time)])
}

/// (chave, pt_BR, en).
const UI: &[(&str, &str, &str)] = &[
    // ── Validacao do formulario (FormValidatorService) ────────────────────────
    ("validation_required", "O campo :label é obrigatório.", ":label is required."),
    ("validation_min", ":label deve ser no mínimo :param.", ":label must be at least :param."),
    ("validation_max", ":label deve ser no máximo :param.", ":label must be at most :param."),
    ("validation_minlength", ":label deve ter pelo menos :param caracteres.", ":label must be at least :param characters."),
    ("validation_maxlength", ":label deve ter no máximo :param caracteres.", ":label must be at most :param characters."),
    ("validation_digits", ":label deve ter exatamente :param dígito(s).", ":label must have exactly :param digit(s)."),
    ("validation_in", ":label deve ser um dos valores: :param.", ":label must be one of: :param."),
    ("validation_not_in", ":label não pode ser: :param.", ":label must not be: :param."),
    ("validation_email", ":label deve ser um e-mail válido.", ":label must be a valid e-mail."),
    ("validation_url", ":label deve ser uma URL válida.", ":label must be a valid URL."),
    ("validation_integer", ":label deve ser um número inteiro.", ":label must be an integer."),
    ("validation_numeric", ":label deve ser um valor numérico.", ":label must be a numeric value."),
    ("validation_invalid", ":label inválido.", ":label is invalid."),
    // ── O CRUD: toasts, titulo e subtitulo do formulario, booleano ────────────
    ("toast_saved", "Registro salvo com sucesso", "Record saved successfully"),
    ("toast_deleted", "Registro excluído", "Record deleted"),
    ("form_required_hint", "Campos com * são obrigatórios", "Fields with * are required"),
    ("modal_edit_subtitle", "Altere os campos e salve", "Change fields and save"),
    ("modal_create_subtitle", "Preencha os campos abaixo", "Fill in the fields below"),
    ("modal_edit_prefix", "Editar", "Edit"),
    ("modal_new_prefix", "Novo", "New"),
    ("modal_new_prefix_f", "Nova", "New"),
    ("bool_yes", "Sim", "Yes"),
    ("bool_no", "Não", "No"),
    // ── A listagem: erros, acoes em massa, acao de linha, totais, legado flagChannel ──
    ("crud_search_error", "Não foi possível buscar por \":term\". Tente outro termo ou avise o suporte.", "The search for \":term\" could not be run. Try another term or tell support."),
    ("crud_load_error", "Falha ao carregar os dados. Preferências redefinidas.", "Failed to load data. Preferences reset."),
    ("bulk_toast_deleted", ":n registro(s) excluído(s)", ":n record(s) deleted"),
    ("bulk_toast_restored", ":n registro(s) restaurado(s)", ":n record(s) restored"),
    ("bulk_toast_force_deleted", ":n registro(s) removido(s) permanentemente", ":n record(s) permanently removed"),
    ("row_action_confirm", "Tem certeza?", "Are you sure?"),
    ("row_action_unavailable", "Não disponível para este registro.", "Not available for this record."),
    ("url_filter_except", "exceto", "except"),
    ("url_filter_contains", "contém", "contains"),
    ("url_filter_not_contains", "não contém", "does not contain"),
    ("currency_prefix", "R$ ", "$"),
    ("number_dec_point", ",", "."),
    ("number_thousands", ".", ","),
    ("flag_green", "Verde", "Green"),
    ("flag_yellow", "Amarelo", "Yellow"),
    ("flag_red", "Vermelho", "Red"),
    // ── Auth ──────────────────────────────────────────────────────────────────
    ("auth_too_many_attempts", "Muitas tentativas. Tente novamente em :seconds segundos.", "Too many attempts. Try again in :seconds seconds."),
    ("auth_invalid_credentials", "E-mail ou senha incorretos.", "Invalid email or password."),
    ("auth_link_sent", "Se existir uma conta com este e-mail, o link de recuperação foi enviado.", "If an account exists for this e-mail, a recovery link is on its way."),
    ("auth_password_reset_ok", "Senha alterada com sucesso! Faça login.", "Password changed successfully! Please log in."),
    ("two_fa_code_invalid", "Código inválido ou expirado.", "Invalid or expired code."),
    ("two_fa_email_sent", "Código enviado para :email", "Code sent to :email"),
    ("two_fa_email_send_failed", "Não foi possível enviar o código agora. Use \"Reenviar código por e-mail\".", "The code could not be sent right now. Use \"Resend code via email\"."),
    ("two_fa_email_rate_limited", "Muitos códigos solicitados. Tente novamente em :seconds segundos.", "Too many codes requested. Try again in :seconds seconds."),
    ("profile_updated", "Perfil atualizado com sucesso!", "Profile updated successfully!"),
    ("profile_password_wrong", "Senha atual incorreta.", "Current password is incorrect."),
    ("profile_password_updated", "Senha alterada com sucesso!", "Password changed successfully!"),
    ("profile_totp_enabled", "Autenticação TOTP ativada!", "TOTP authentication enabled!"),
    ("profile_totp_invalid", "Código inválido. Tente novamente.", "Invalid code. Please try again."),
    ("profile_email_2fa_sent", "Código enviado! Verifique seu e-mail para confirmar.", "Code sent! Check your email to confirm."),
    ("profile_recovery_regen", "Códigos regenerados. Guarde-os em local seguro!", "Codes regenerated. Store them in a safe place!"),
    ("profile_2fa_disabled", "Autenticação em duas etapas desativada.", "Two-factor authentication disabled."),
    ("profile_session_revoked", "Sessão encerrada.", "Session ended."),
    ("profile_sessions_revoked", ":count sessão(ões) encerrada(s).", ":count session(s) ended."),
    ("profile_photo_updated", "Foto atualizada!", "Photo updated!"),
    ("profile_photo_removed", "Foto removida.", "Photo removed."),
    ("profile_appearance_updated", "Aparência atualizada.", "Appearance updated."),
    ("unknown", "Desconhecido", "Unknown"),
    ("mail_two_factor_subject", "Seu código de verificação — :app", "Your verification code — :app"),
    // ── A aparencia do perfil (AppearancePresets) ─────────────────────────────
    ("profile_appearance_light_label", "Tom claro", "Light tone"),
    ("profile_appearance_dark_label", "Tom escuro", "Dark tone"),
    ("profile_appearance_accent_label", "Cor de destaque", "Accent color"),
    ("profile_appearance_text_label", "Cor da fonte", "Text color"),
    ("profile_appearance_density_label", "Densidade", "Density"),
    ("profile_appearance_fontsize_label", "Tamanho de fonte", "Font size"),
    ("profile_appearance_light_puro", "Puro", "Pure"),
    ("profile_appearance_light_papel", "Papel", "Paper"),
    ("profile_appearance_light_nevoa", "Névoa", "Mist"),
    ("profile_appearance_dark_carvao", "Carvão", "Charcoal"),
    ("profile_appearance_dark_grafite", "Grafite", "Graphite"),
    ("profile_appearance_dark_meianoite", "Meia-noite", "Midnight"),
    ("profile_appearance_accent_marca", "Marca", "Brand"),
    ("profile_appearance_accent_azul", "Azul", "Blue"),
    ("profile_appearance_accent_violeta", "Violeta", "Violet"),
    ("profile_appearance_accent_ciano", "Ciano", "Cyan"),
    ("profile_appearance_accent_verde", "Verde", "Green"),
    ("profile_appearance_accent_teal", "Teal", "Teal"),
    ("profile_appearance_accent_ambar", "Âmbar", "Amber"),
    ("profile_appearance_accent_vermelho", "Vermelho", "Red"),
    ("profile_appearance_accent_rosa", "Rosa", "Pink"),
    ("profile_appearance_accent_cinza", "Cinza", "Gray"),
    ("profile_appearance_text_suave", "Suave", "Soft"),
    ("profile_appearance_text_neutra", "Neutra", "Neutral"),
    ("profile_appearance_text_forte", "Forte", "Strong"),
    ("profile_appearance_density_compacta", "Compacta", "Compact"),
    ("profile_appearance_density_confortavel", "Confortável", "Comfortable"),
    ("profile_appearance_density_espacosa", "Espaçosa", "Spacious"),
    ("profile_appearance_fontsize_pequena", "Pequena", "Small"),
    ("profile_appearance_fontsize_normal", "Normal", "Normal"),
    ("profile_appearance_fontsize_grande", "Grande", "Large"),
    // ── As paginas de erro (resources/views/errors) ───────────────────────────
    ("error_btn_back", "Voltar", "Go back"),
    ("error_btn_home", "Ir para o início", "Go to start"),
    ("error_btn_reload", "Recarregar a página", "Reload the page"),
    ("error_403_title", "Acesso Negado", "Access Denied"),
    ("error_403_heading", "Você não tem permissão para acessar esta página.", "You don't have permission to access this page."),
    ("error_403_body", "Seu perfil de acesso atual não inclui este recurso. Entre em contato com o administrador do sistema se acredita que isso é um engano.", "Your current access profile does not include this resource. Contact the system administrator if you believe this is an error."),
    ("error_404_title", "Página não encontrada", "Page not found"),
    ("error_404_body", "O endereço que você abriu não existe, ou o registro para o qual ele apontava foi removido. Confira o link, ou volte para onde você estava.", "The address you opened does not exist, or the record it pointed to was removed. Check the link, or go back to where you were."),
    ("error_405_title", "Este endereço não aceita essa ação", "This address does not accept that action"),
    ("error_405_body", "A página existe, mas não pode ser acessada da forma como foi solicitada — normalmente um formulário antigo ou um link salvo. Volte e tente de novo a partir do início.", "The page exists, but it cannot be reached the way it was requested — usually an old form or a saved link. Go back and try again from the start."),
    ("error_419_title", "Sua sessão expirou", "Your session expired"),
    ("error_419_body", "A página ficou parada tempo suficiente para o token de segurança vencer. Nada foi perdido — recarregue e tente de novo.", "The page sat idle long enough for the security token to lapse. Nothing was lost — reload and try again."),
    ("error_429_title", "Requisições demais", "Too many requests"),
    ("error_429_body", "Você atingiu o limite para esta ação. Espere um instante e tente novamente; repetir agora só aumenta a espera.", "You hit the rate limit for this action. Wait a moment and try again; repeating it now will only extend the wait."),
    ("error_500_title", "Algo quebrou do nosso lado", "Something broke on our side"),
    ("error_500_body", "A culpa não é sua e nada do que você digitou causou isso. A falha foi registrada; tente de novo em instantes e, se persistir, envie a referência abaixo para quem dá suporte a este sistema.", "This is not your fault and nothing you typed caused it. The failure was recorded; try again in a moment, and if it persists, send the reference below to whoever supports this system."),
    ("error_500_reference", "Referência para o suporte:", "Reference for support:"),
    ("error_503_title", "Em manutenção", "Under maintenance"),
    ("error_503_body", "O sistema está fora do ar por pouco tempo para uma atualização. Deve voltar em breve — não é preciso fazer nada.", "The system is briefly offline for an update. It should be back shortly — no action is needed on your side."),
    // ══ Daqui para baixo: so do ptah-rs (o PHP usa o lang do Laravel ou o texto fixo) ══
    ("toast_restored", "Registro restaurado", "Record restored"),
    ("coerce_date", ":label deve ser uma data válida.", ":label must be a valid date."),
    ("coerce_time", ":label deve ser um horário válido.", ":label must be a valid time."),
    ("coerce_datetime", ":label deve ser uma data e hora válida.", ":label must be a valid date and time."),
    // F2-B: formulario (regras, upload, searchdropdown, hooks), exportacao e impressao.
    ("search_placeholder", "Buscar...", "Search..."),
    ("print_truncated", "Exibindo os primeiros :n registros. Refine os filtros para um resultado completo.", "Showing the first :n records. Refine the filters for a complete result."),
    ("print_no_filters", "Sem filtros (todos os registros)", "No filters (all records)"),
    ("print_no_data", "Nenhum registro para imprimir.", "No records to print."),
    ("print_totals_label", "TOTAIS", "TOTALS"),
    ("print_btn_copy", "Copiar (Excel)", "Copy (Excel)"),
    ("print_btn_print", "Imprimir", "Print"),
    ("print_btn_close", "Fechar", "Close"),
    ("print_generated_at", "Gerado em", "Generated at"),
    ("print_total_records", "Total de registros", "Total records"),
    ("print_copy_success", "Copiado!", "Copied!"),
    ("print_copy_failed", "Falhou", "Failed"),
    ("export_date", "Data de exportação", "Export date"),
    ("export_total_records", "Total de registros", "Total records"),
    ("export_page_of", "Página :page de :total", "Page :page of :total"),
    ("export_totalizers", "Totalizadores", "Totalizers"),
    ("export_sum", "Soma", "Sum"),
    ("export_avg", "Média", "Average"),
    ("export_count", "Contagem", "Count"),
    ("export_max", "Máximo", "Maximum"),
    ("export_min", "Mínimo", "Minimum"),
    ("export_no_data", "Nenhum registro encontrado para exportar.", "No records found to export."),
    ("image_error_size", "O arquivo não pode exceder :max KB.", "The file must not exceed :max KB."),
    ("image_error_type", "Tipos permitidos: :types.", "Allowed file types: :types."),
    ("image_error_mime", "Arquivo inválido: envie uma imagem (SVG não é permitido).", "Invalid file: please upload an image (SVG is not allowed)."),
    ("sd_value_not_allowed", "Escolha uma opção da lista.", "Choose an option from the list."),
    ("repeater_line", "Linha :line: :message", "Line :line: :message"),
    ("repeater_min", ":label precisa de pelo menos :n linhas.", ":label needs at least :n lines."),
    ("repeater_max", ":label aceita no máximo :n linhas.", ":label takes at most :n lines."),
    ("crud_hook_aborted", "Operação cancelada: :message", "Operation cancelled: :message"),
    ("crud_hook_after_failed", "O registro foi salvo, mas um passo pós-gravação falhou: :message", "The record was saved, but a post-save step failed: :message"),
    ("validation_between", ":label deve estar entre :min e :max.", ":label must be between :min and :max."),
    ("validation_regex", ":label possui formato inválido.", ":label has an invalid format."),
    ("validation_digits_between", ":label deve ter entre :min e :max dígitos.", ":label must have between :min and :max digits."),
    ("validation_alpha", ":label deve conter apenas letras.", ":label must contain only letters."),
    ("validation_alpha_num", ":label deve conter apenas letras e números.", ":label must contain only letters and numbers."),
    ("validation_ncm", ":label deve ser um NCM válido (ex: 8471.30.19 ou 84713019).", ":label must be a valid NCM (e.g. 8471.30.19 or 84713019)."),
    ("validation_phone", ":label deve ser um telefone válido.", ":label must be a valid phone number."),
    ("validation_date_invalid", ":label possui uma data inválida.", ":label has an invalid date."),
    ("validation_after", ":label deve ser uma data posterior a :ref.", ":label must be a date after :ref."),
    ("validation_before", ":label deve ser uma data anterior a :ref.", ":label must be a date before :ref."),
    ("validation_confirmed", ":label não confere com a confirmação.", ":label does not match the confirmation."),
    ("validation_unique", ":label já está em uso.", ":label is already in use."),
    ("validation_date_format", ":label deve estar no formato :format.", ":label must be in the format :format."),
    // A exportacao em fila e o painel de exportacoes (F2-C).
    ("export_queued_toast", "Exportação em andamento — veja o painel de Exportações", "Export queued — check the Exports panel"),
    ("exports_panel_title", "Exportações", "Exports"),
    // Sem chave no PHP (o Laravel valida `data` com `validation.array`).
    ("validation_array", "O campo :label deve ser uma lista.", "The :label field must be an array."),
    // Sem chave no PHP (o CrudExport escreve "Sim"/"Nao" fixos): o booleano na planilha e no PDF.
    ("export_yes", "Sim", "Yes"),
    ("export_no", "Não", "No"),
    // O validador do Laravel (lang/{pt_BR,en}/validation.php e passwords.php).
    ("v_required", "O campo :attribute é obrigatório.", "The :attribute field is required."),
    ("v_email", "O campo :attribute deve ser um endereço de e-mail válido.", "The :attribute field must be a valid email address."),
    ("v_min", "O campo :attribute deve ter pelo menos :n caracteres.", "The :attribute field must be at least :n characters."),
    ("v_max", "O campo :attribute não deve ter mais de :n caracteres.", "The :attribute field must not be greater than :n characters."),
    ("v_size", "O campo :attribute deve ter :n caracteres.", "The :attribute field must be :n characters."),
    ("v_confirmed", "A confirmação do campo :attribute não confere.", "The :attribute field confirmation does not match."),
    ("v_unique", "O valor do campo :attribute já está em uso.", "The :attribute has already been taken."),
    ("v_selected", "O :attribute selecionado é inválido.", "The selected :attribute is invalid."),
    ("v_image", "O campo :attribute deve ser uma imagem.", "The :attribute field must be an image."),
    ("v_max_kb", "O campo :attribute não deve ser maior que :n kilobytes.", "The :attribute field must not be greater than :n kilobytes."),
    ("v_more_one", "(e mais 1 erro)", "(and 1 more error)"),
    ("v_more_many", "(e mais :n erros)", "(and :n more errors)"),
    ("attr_email", "e-mail", "email"),
    ("attr_password", "senha", "password"),
    ("attr_password_confirmation", "confirmação da senha", "password confirmation"),
    ("attr_current_password", "senha atual", "current password"),
    ("attr_name", "nome", "name"),
    ("attr_code", "código", "code"),
    ("attr_totp_code", "código", "totp code"),
    ("attr_photo", "foto", "photo"),
    ("attr_token", "token", "token"),
    ("attr_mode", "mode", "mode"),
    ("passwords_token", "Este token de redefinição de senha é inválido.", "This password reset token is invalid."),
    // "ha 5 minutos": as unidades sao "singular|plural".
    ("ago", "há :time", ":time ago"),
    ("unit_year", "ano|anos", "year|years"),
    ("unit_month", "mês|meses", "month|months"),
    ("unit_week", "semana|semanas", "week|weeks"),
    ("unit_day", "dia|dias", "day|days"),
    ("unit_hour", "hora|horas", "hour|hours"),
    ("unit_minute", "minuto|minutos", "minute|minutes"),
    ("unit_second", "segundo|segundos", "second|seconds"),
    // Os e-mails (a view mail/two-factor-code do PHP e o ResetPassword do Laravel).
    ("mail_two_factor_title", "Código de verificação", "Verification code"),
    ("mail_hello", "Olá,", "Hello,"),
    ("mail_two_factor_intro", "Você solicitou um código de verificação para acessar sua conta. Use o código abaixo para concluir o login:", "You requested a verification code to sign in to your account. Use the code below to finish signing in:"),
    ("mail_two_factor_expires_html", "Este código expira em <strong>10 minutos</strong>. Se você não solicitou este código, ignore este e-mail — sua conta continua segura.", "This code expires in <strong>10 minutes</strong>. If you did not request this code, ignore this e-mail — your account is still safe."),
    ("mail_two_factor_never_share", "Por segurança, nunca compartilhe este código com ninguém.", "For your security, never share this code with anyone."),
    ("mail_two_factor_text_code", "Seu código de verificação: :code", "Your verification code: :code"),
    ("mail_two_factor_text_expires", "Ele expira em 10 minutos. Se você não solicitou este código, ignore este e-mail.", "It expires in 10 minutes. If you did not request this code, ignore this e-mail."),
    ("mail_footer", "Este e-mail foi enviado automaticamente por :app. Não responda a este e-mail.", "This e-mail was sent automatically by :app. Please do not reply to it."),
    ("mail_reset_subject", "Redefinição de senha — :app", "Reset Password Notification — :app"),
    ("mail_reset_intro", "Você está recebendo este e-mail porque recebemos um pedido de redefinição de senha para a sua conta.", "You are receiving this email because we received a password reset request for your account."),
    ("mail_reset_button", "Redefinir senha", "Reset Password"),
    ("mail_reset_expires", "Este link expira em 60 minutos.", "This password reset link will expire in 60 minutes."),
    ("mail_reset_ignore", "Se você não pediu a redefinição, nenhuma ação é necessária.", "If you did not request a password reset, no further action is required."),
    ("mail_reset_fallback", "Se o botão não funcionar, copie e cole no navegador: :url", "If the button does not work, copy and paste this URL into your browser: :url"),
    // ── Modulos de empresas e permissoes (F3-A): as chaves do ui.php do PHP; os toasts que as
    // telas Livewire escrevem em ingles fixo ganham as duas linguas aqui (marcadas `acl_`/`company_`).
    ("permission_denied", "Você não tem permissão para realizar esta ação.", "You do not have permission to perform this action."),
    ("role_master_cannot_deactivate", "O role MASTER não pode ser desativado.", "The MASTER role cannot be deactivated."),
    ("role_master_cannot_delete", "O role MASTER não pode ser excluído.", "The MASTER role cannot be deleted."),
    ("role_master_already_exists", "Já existe um role MASTER. Só é permitido um role MASTER no sistema.", "A MASTER role already exists. Only one MASTER role is allowed."),
    ("navbar_admin_company", "Empresa", "Company"),
    ("navbar_admin_departments", "Departamentos", "Departments"),
    ("navbar_admin_roles", "Perfis de Acesso", "Access Profiles"),
    ("navbar_admin_pages", "Páginas & Objetos", "Pages & Objects"),
    ("navbar_admin_users", "Usuários & Permissões", "Users & Permissions"),
    ("navbar_admin_audit", "Log de Auditoria", "Audit Log"),
    ("navbar_admin_guide", "Guia de Permissões", "Permissions Guide"),
    ("users_field_name", "Nome", "Name"),
    ("users_field_email", "E-mail", "E-mail"),
    ("users_field_password", "Senha", "Password"),
    ("users_created", "Usuário criado.", "User created."),
    ("users_saved", "Usuário salvo.", "User saved."),
    ("users_link_sent", "Link de senha enviado.", "Password link sent."),
    ("users_link_failed", "Não foi possível enviar o link de senha — confira a configuração de e-mail.", "The password link could not be sent — check the mail settings."),
    ("company_created", "Empresa criada com sucesso!", "Company created successfully!"),
    ("company_updated", "Empresa atualizada com sucesso!", "Company updated successfully!"),
    ("company_deleted", "Empresa excluída.", "Company deleted."),
    ("company_default_cannot_delete", "A empresa padrão não pode ser excluída.", "The default company cannot be deleted."),
    ("company_delete_error", "Erro ao excluir: :message", "Error deleting: :message"),
    ("department_created", "Departamento criado.", "Department created."),
    ("department_updated", "Departamento atualizado.", "Department updated."),
    ("department_deleted", "Departamento excluído.", "Department deleted."),
    ("acl_role_created", "Role criado.", "Role created."),
    ("acl_role_updated", "Role atualizado.", "Role updated."),
    ("acl_role_deleted", "Role excluído.", "Role deleted."),
    ("acl_role_permissions_saved", "Permissões de ':role' atualizadas.", "Permissions for ':role' updated."),
    ("acl_page_created", "Página criada.", "Page created."),
    ("acl_page_updated", "Página atualizada.", "Page updated."),
    ("acl_page_deleted", "Página excluída.", "Page deleted."),
    ("acl_object_created", "Objeto criado.", "Object created."),
    ("acl_object_updated", "Objeto atualizado.", "Object updated."),
    ("acl_object_deleted", "Objeto excluído.", "Object deleted."),
    ("acl_select_role", "Selecione um role.", "Select a role."),
    ("acl_role_added", "Role adicionado.", "Role added."),
    ("acl_role_removed", "Role removido.", "Role removed."),
    ("acl_master_cannot_remove", "O role MASTER não pode ser removido de um usuário por aqui.", "Cannot remove the MASTER role from a user directly."),
    ("acl_error", "Erro: :message", "Error: :message"),
    ("v_min_number", "O campo :attribute deve ser pelo menos :n.", "The :attribute field must be at least :n."),
    // ── Notificacoes (F3-B): NotificationBell (`notif_*` do ui.php) ─────────────
    ("notif_bell_title", "Notificações", "Notifications"),
    ("notif_marked_read", "{1} 1 notificação marcada como lida.|[2,*] :count notificações marcadas como lidas.", "{1} 1 notification marked as read.|[2,*] :count notifications marked as read."),
    ("notif_none_unread", "Nenhuma notificação não lida.", "No unread notifications."),
    // ── Configuracoes do sistema (F3-B): SettingsPage (`settings_*` do ui.php) ────
    ("settings_title", "Configurações", "Settings"),
    ("settings_not_installed", "As configurações não estão instaladas. Rode laravel ptah:settings:install e laravel migrate.", "Settings are not installed. Run laravel ptah:settings:install and laravel migrate."),
    ("settings_group_general", "Geral", "General"),
    ("settings_saved", "Configurações salvas.", "Settings saved."),
    // Sem chave no PHP (o MenuApiController escreve a frase em ingles fixa).
    ("settings_scope_invalid", "O escopo deve ser company ou global.", "The scope must be company or global."),
    // As mensagens do validador do Laravel que as configuracoes usam (o PHP as pega do Laravel).
    ("v_string", "O campo :attribute deve ser um texto.", "The :attribute field must be a string."),
    ("v_integer", "O campo :attribute deve ser um número inteiro.", "The :attribute field must be an integer."),
    ("v_numeric", "O campo :attribute deve ser um número.", "The :attribute field must be a number."),
    ("v_boolean", "O campo :attribute deve ser verdadeiro ou falso.", "The :attribute field must be true or false."),
    ("v_url", "O campo :attribute deve ser uma URL válida.", "The :attribute field must be a valid URL."),
    ("v_date", "O campo :attribute deve ser uma data válida.", "The :attribute field must be a valid date."),
    ("v_regex", "O formato do campo :attribute é inválido.", "The :attribute field format is invalid."),
    ("v_digits", "O campo :attribute deve ter :n dígitos.", "The :attribute field must be :n digits."),
    ("v_max_number", "O campo :attribute não deve ser maior que :n.", "The :attribute field must not be greater than :n."),
    ("v_between", "O campo :attribute deve ter entre :min e :max caracteres.", "The :attribute field must be between :min and :max characters."),
    ("v_between_number", "O campo :attribute deve estar entre :min e :max.", "The :attribute field must be between :min and :max."),
    // ── Recursos avancados da tela (F4-A): as chaves do ui.php do PHP ─────────────
    ("crud_permission_denied", "Você não tem permissão para realizar esta ação.", "You do not have permission to perform this action."),
    ("crud_save_error", "Erro ao salvar: :message", "Error saving: :message"),
    ("crud_save_error_generic", "Não foi possível salvar o registro. Tente de novo; se voltar a acontecer, avise o administrador.", "The record could not be saved. Try again; if it happens again, tell the administrator."),
    ("crud_delete_refused", "Não excluído: :message", "Not deleted: :message"),
    ("crud_delete_error_generic", "Não excluído: não foi possível remover o registro. Tente de novo; se voltar a acontecer, avise o administrador.", "Not deleted: the record could not be removed. Try again; if it happens again, tell the administrator."),
    ("export_error_generic", "Não foi possível gerar a exportação. Tente de novo; se voltar a acontecer, avise o administrador.", "The export could not be generated. Try again; if it happens again, tell the administrator."),
    ("kanban_other", "Sem valor válido", "No valid value"),
    ("crud_conflict_by", ":name alterou este registro enquanto você editava.", ":name changed this record while you were editing it."),
    ("crud_conflict_someone", "Outra pessoa alterou este registro enquanto você editava.", "Another person changed this record while you were editing it."),
    ("crud_conflict_self", "Você alterou este registro em outra janela.", "You changed this record in another window."),
    ("crud_conflict_choose", "Nada foi salvo ainda: escolha o valor de cada campo abaixo e salve de novo.", "Nothing was saved yet: choose a value for each field below and save again."),
    ("crud_conflict_yours", "Seu valor", "Your value"),
    ("crud_conflict_current", "Valor salvo", "Saved value"),
    ("crud_conflict_keep_mine", "Manter o meu", "Keep mine"),
    ("crud_conflict_use_theirs", "Usar o salvo", "Use the saved one"),
    ("crud_conflict_new_file", "Arquivo novo", "New file"),
    ("crud_conflict_merged", "Também foi mantido o que mudou enquanto você editava: :fields.", "Also kept, changed while you were editing: :fields."),
    ("crud_conflict_merged_by", "Também foi mantido o que :name mudou enquanto você editava: :fields.", "Also kept, changed by :name while you were editing: :fields."),
    ("crud_record_gone", "Este registro foi excluído ou não está mais disponível. Suas alterações não foram salvas.", "This record was deleted or is no longer available. Your changes were not saved."),
    ("kanban_already_moved", "Outra pessoa já moveu este cartão. O quadro foi atualizado.", "This card was already moved by another person. The board was updated."),
    ("compare_choose", "Selecione de :min a :max registros da lista para comparar.", "Select :min to :max records of the list to compare."),
    ("cfg_feature_compare", "Comparar os registros selecionados lado a lado", "Compare the selected records side by side"),
    ("cfg_feature_conflict_check", "Avisar quando duas pessoas editam o mesmo registro", "Warn when two people edit the same record"),
    ("kanban_move_not_allowed", "Este card não pode ir para essa coluna.", "This card cannot move to that column."),
    ("history_system", "sistema", "system"),
    ("history_by", "(por :name)", "(by :name)"),
    ("impersonate_locked", "Você está na conta de outra pessoa. O e-mail, a senha, a verificação em duas etapas e as sessões dela não podem ser alterados.", "You are in the account of another person. Their e-mail, password, two-factor, and sessions cannot be changed."),
    ("impersonate_refused", "Você não pode entrar como este usuário.", "You cannot enter as this user."),
    ("impersonate_reason_required", "Informe o motivo, com até :max caracteres.", "Say the reason, in up to :max characters."),
    ("attachments_uploaded", "Arquivos anexados.", "Files attached."),
    ("attachments_missing", "Este arquivo não está mais no armazenamento.", "This file is no longer in storage."),
    ("import_unreadable", "Não foi possível ler o arquivo: :message", "The file could not be read: :message"),
    ("import_unreadable_generic", "Não foi possível ler o arquivo. Confira se é um CSV ou Excel (.xlsx) válido.", "The file could not be read. Check that it is a valid CSV or Excel (.xlsx) file."),
    ("import_empty", "O arquivo não tem linhas de dados abaixo do cabeçalho.", "The file has no data rows below the header."),
    ("import_too_many", "O arquivo tem :rows linhas; esta tela importa até :max por vez.", "The file has :rows rows; this screen imports up to :max at a time."),
    ("import_done", "Importação concluída: :created criados, :updated atualizados.", "Import finished: :created created, :updated updated."),
    ("import_failed", "Nada foi importado — a linha :line foi recusada: :message", "Nothing was imported — line :line was refused: :message"),
    // Sem chave no PHP (o CrudImportReader escreve as frases em ingles fixas): o en e a frase dele.
    ("import_not_option", "\":value\" não é uma opção de :label", "\":value\" is not an option of :label"),
    ("import_not_boolean", "\":value\" não é sim/não para :label", "\":value\" is not yes/no for :label"),
    ("import_sd_unresolved", ":label: não foi possível resolver \":value\" (relação não configurada)", ":label: cannot resolve \":value\" (relation not configured)"),
    ("import_sd_not_found", ":label \":value\" não encontrado", ":label \":value\" not found"),
    ("import_sd_ambiguous", ":label \":value\" corresponde a mais de um registro — use o id", ":label \":value\" matches more than one record — use its id"),
    ("import_unsupported_type", "Tipo de arquivo .:ext não suportado — use :types.", "Unsupported file type .:ext — use :types."),
    // O validador do Laravel (lang/{pt_BR,en}/validation.php) dos arquivos e listas.
    ("v_mimes", "O campo :attribute deve ser um arquivo do tipo: :values.", "The :attribute field must be a file of type: :values."),
    ("v_max_items", "O campo :attribute não deve ter mais de :n itens.", "The :attribute field must not have more than :n items."),
    ("v_array", "O campo :attribute deve ser uma lista.", "The :attribute field must be an array."),
    ("v_list", "O campo :attribute deve ser uma lista.", "The :attribute field must be a list."),
    // F4-B: o dashboard e o admin do menu (ptah::ui).
    ("dashboard", "Dashboard", "Dashboard"),
    ("dashboard_others", "Outros", "Others"),
    ("dashboard_no_value", "Sem valor", "No value"),
    ("dashboard_widget_error", "Não foi possível carregar este indicador.", "This widget could not be loaded."),
    ("navbar_admin_menu", "Gerenciar Menu", "Manage Menu"),
    ("menu_url_unsafe", "A URL precisa ser http(s), mailto:, tel: ou um caminho relativo.", "The URL must be http(s), mailto:, tel: or a relative path."),
    ("menu_parent_cycle", "O grupo pai não pode ser o próprio item nem um item abaixo dele.", "The parent group cannot be the item itself or an item below it."),
    ("menu_not_found", "Item de menu não encontrado. Ele pode já ter sido excluído.", "Menu item not found. It may have been deleted already."),
    // PHP 1.67.4: os toasts do admin do menu traduzidos.
    ("menu_item_created", "Item \":text\" criado.", "Item \":text\" created."),
    ("menu_item_updated", "Item \":text\" atualizado.", "Item \":text\" updated."),
    ("menu_item_activated", "Item ativado.", "Item activated."),
    ("menu_item_deactivated", "Item desativado.", "Item deactivated."),
    ("menu_item_deleted", "Item excluído.", "Item deleted."),
    ("menu_delete_error", "Erro ao excluir: :message", "Error deleting: :message"),
    ("attr_files", "arquivos", "files"),
    ("attr_import_file", "arquivo", "import file"),
    // Auditoria de idioma (1.68.0): mensagens que saiam fixas em ingles nos dois lados (o PHP as
    // tinha no codigo: CrudConfig, AuthApiController, MenuApiController/MenuList, o job do export).
    ("cfg_saved_success", "Configuração salva com sucesso!", "Configuration saved successfully!"),
    ("cfg_join_exists", "Já existe um JOIN para a tabela ':table'.", "A JOIN for table ':table' already exists."),
    ("auth_no_pending_code", "Nenhum login está aguardando um código.", "No sign-in is waiting for a code."),
    ("auth_no_totp_setup", "Nenhuma configuração de autenticador em andamento.", "No authenticator setup is in progress."),
    ("menu_sort_invalid", "A coluna de ordenação deve ser uma de: :columns.", "The sort column must be one of: :columns."),
    ("menu_direction_invalid", "A direção deve ser asc ou desc.", "The direction must be asc or desc."),
    ("menu_type_invalid", "O tipo deve ser menuLink ou menuGroup.", "The type must be menuLink or menuGroup."),
    ("menu_text_required", "O texto do menu é obrigatório.", "The menu text is required."),
    ("menu_parent_missing", "O grupo pai selecionado não existe.", "The selected parent group does not exist."),
    ("export_failed_screen", "Exportação: a tela [:screen] não foi encontrada.", "Ptah export: screen [:screen] could not be resolved."),
    ("export_failed_disabled", "Exportação: a exportação não está ligada na tela [:screen].", "Ptah export: export is not enabled for screen [:screen]."),
    ("export_failed_no_columns", "Nenhuma coluna exportável está liberada para o dono da exportação.", "No exportable column is authorized for the export owner."),
    ("record_not_found", "registro não encontrado", "record not found"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(text: &str) -> Vec<String> {
        let mut found: Vec<String> = text
            .split(':')
            .skip(1)
            .map(|rest| rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>())
            .filter(|name| !name.is_empty())
            .collect();
        found.sort();
        found
    }

    /// Toda chave literal usada no fonte (`t("x")`, `tr("x", ...)`, `choice("x", ...)`) existe no
    /// catalogo (o `UiTranslationKeysExistTest` do PHP 1.67.5): sem ela, a tela mostra a chave crua.
    #[test]
    fn toda_chave_usada_existe_nos_dois_idiomas() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let known = |key: &str| UI.iter().any(|(k, _, _)| *k == key) || crate::ai::AI_UI.iter().any(|(k, _, _)| *k == key);
        let mut missing = Vec::new();
        let mut seen = 0;
        for file in &files {
            let raw = std::fs::read_to_string(file).unwrap();
            // Os comentarios citam o padrao (o guard que tropeca na propria prosa), e um arquivo com
            // um `t` local (um leitor de JSON, nao o catalogo) fica de fora.
            let source: String = raw.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("
");
            let own = file.ends_with("lang.rs") || file.ends_with(std::path::Path::new("ai").join("mod.rs"));
            if !own && (source.contains("let t = |") || source.contains("fn t(")) {
                continue;
            }
            for needle in ["t(\"", "tr(\"", "choice(\""] {
                for (at, _) in source.match_indices(needle) {
                    let before = source[..at].chars().next_back();
                    if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                        continue;
                    }
                    let rest = &source[at + needle.len()..];
                    let key: String = rest.chars().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_').collect();
                    if key.is_empty() || !rest[key.len()..].starts_with('"') {
                        continue;
                    }
                    seen += 1;
                    if !known(&key) {
                        missing.push(format!("{}: {key}", file.file_name().unwrap().to_string_lossy()));
                    }
                }
            }
        }
        assert!(seen > 200, "a varredura achou so {seen} chaves");
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "chaves usadas sem texto: {missing:?}");
    }

    #[test]
    fn catalogo_completo_nos_dois_idiomas() {
        for (i, (key, pt, en)) in UI.iter().enumerate() {
            assert!(!pt.is_empty() && !en.is_empty(), "{key} vazio");
            assert!(!UI[i + 1..].iter().any(|(k, _, _)| k == key), "{key} repetido");
            assert_eq!(placeholders(pt), placeholders(en), "{key}: os :nomes diferem");
        }
    }

    #[test]
    fn idioma_e_traducao() {
        assert_eq!(Lang::parse("pt_BR"), Lang::PtBr);
        assert_eq!(Lang::parse("pt-br"), Lang::PtBr);
        assert_eq!(Lang::parse("pt"), Lang::PtBr);
        assert_eq!(Lang::parse("en"), Lang::En);
        assert_eq!(Lang::parse("fr"), Lang::En, "sem catalogo: en, como o fallback do PHP");
        assert_eq!(Lang::PtBr.code(), "pt_BR");
        assert_eq!(Lang::PtBr.html(), "pt-BR");

        assert_eq!(text(Lang::PtBr, "toast_saved"), "Registro salvo com sucesso");
        assert_eq!(text(Lang::En, "toast_saved"), "Record saved successfully");
        assert_eq!(text(Lang::En, "nao_existe"), "nao_existe");
        assert_eq!(
            fill(text(Lang::En, "validation_min"), &[("label", "Price"), ("param", "0")]),
            "Price must be at least 0."
        );
        // Fora de uma requisicao: o padrao (pt_BR).
        assert_eq!(current(), Lang::PtBr);
        assert_eq!(tr("profile_sessions_revoked", &[("count", "2")]), "2 sessão(ões) encerrada(s).");
    }

    #[test]
    fn plural_do_trans_choice() {
        // marking_all_read_clears_the_badge_and_confirms
        assert_eq!(choice("notif_marked_read", 1), "1 notificação marcada como lida.");
        assert_eq!(choice("notif_marked_read", 2), "2 notificações marcadas como lidas.");
    }

    #[test]
    fn ha_quanto_tempo() {
        assert_eq!(ago(Lang::PtBr, 300), "há 5 minutos");
        assert_eq!(ago(Lang::PtBr, 3600), "há 1 hora");
        assert_eq!(ago(Lang::PtBr, 0), "há 1 segundo");
        assert_eq!(ago(Lang::En, 300), "5 minutes ago");
        assert_eq!(ago(Lang::En, 86_400 * 2), "2 days ago");
        assert_eq!(ago(Lang::En, 60), "1 minute ago");
    }

    // ── Auditoria de idioma (1.68.0): as paginas que o ptah escreve nao tem texto fixo ──────

    /// Os textos visiveis escritos a mao num arquivo gerado (heuristica): o que fica entre tags
    /// depois de tirar comentarios e expressoes (`{...}`, `{{ ... }}`, `{% %}`), e os atributos
    /// `aria-label`, `title`, `placeholder` e `alt` com um literal. Tudo que a tela mostra deve vir
    /// do catalogo do @ptah-ui/kit (`words(locale)`) ou de uma prop traduzida pelo servidor.
    fn visible_literals(name: &str, content: &str) -> Vec<String> {
        let mut code = content.to_owned();
        let strip = |code: &str, re: &str| regex::Regex::new(re).unwrap().replace_all(code, " ").into_owned();
        code = strip(&code, r"(?s)<!--.*?-->");
        code = strip(&code, r"(?s)\{#.*?#\}");
        code = strip(&code, r"(?s)/\*.*?\*/");
        code = strip(&code, r"(?m)^\s*//.*$");
        if name.ends_with(".vue") {
            // So o <template> e tela; o <script> e codigo.
            code = code.split_once("<template>").map(|(_, t)| t.rsplit_once("</template>").map_or(t, |(t, _)| t).to_owned()).unwrap_or_default();
        }
        code = strip(&code, r"(?s)\{\{.*?\}\}|\{%.*?%\}");
        let mut found = Vec::new();
        // `:title="..."` (Vue) e `title={...}` (JSX) sao expressoes, nao literais.
        let attr = regex::Regex::new(r#"(?:^|\s)(aria-label|title|placeholder|alt)="([^"{]*)""#).unwrap();
        for c in attr.captures_iter(&code) {
            if c[2].chars().filter(|ch| ch.is_alphabetic()).count() >= 2 {
                found.push(format!("{}=\"{}\"", &c[1], &c[2]));
            }
        }
        let text = regex::Regex::new(r">([^<>]*)<").unwrap();
        for c in text.captures_iter(&code) {
            let raw = c[1].trim();
            // Codigo TS entre `>` e `<` (genericos, arrow functions), nao texto de tela.
            if raw.is_empty() || raw.contains("=>") || raw.contains(';') || raw.contains('(') || raw.contains('=') {
                continue;
            }
            // Uma expressao que comeca ou termina fora do trecho (`{title && <X />}`) tambem sai.
            let plain = strip(&strip(raw, r"(?s)\{[^{}]*\}"), r"\{[^}]*$|^[^{]*\}");
            if plain.chars().filter(|ch| ch.is_alphabetic()).count() >= 2 {
                found.push(plain.trim().to_owned());
            }
        }
        found
    }

    /// O nome do produto na pagina inicial do esqueleto Vue: igual nos dois idiomas.
    const LITERAIS_PERMITIDOS: &[&str] = &["Laravel for Rust + ptah (Vue)"];

    #[test]
    fn visible_literals_acha_texto_fixo() {
        assert_eq!(visible_literals("a.tsx", "return <button title=\"Salvar\">Salvar {x}</button>;"), ["title=\"Salvar\"", "Salvar"]);
        assert!(visible_literals("a.tsx", "// <i>Texto</i>
return <b>{t.save}</b>;").is_empty());
        assert!(visible_literals("a.tsx", "{title && <Head title={title} />}<P :title=\"t.x\" />").is_empty());
        assert!(visible_literals("a.vue", "<script>const a = '<b>Oi</b>';</script><template><a>{{ t.signIn }}</a></template>").is_empty());
        assert_eq!(visible_literals("a.vue", "<template><a href=\"/login\">Entrar</a></template>"), ["Entrar"]);
    }

    /// As paginas do `ptah:install` (React e Vue) e o `Crud.tsx` do `ptah:forge`, geradas num
    /// diretorio temporario como num app novo (com o model User: as paginas do auth entram).
    #[test]
    fn paginas_geradas_sem_texto_fixo() {
        let root = std::env::temp_dir().join(format!("ptah-i18n-pages-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src").join("models")).unwrap();
        std::fs::write(root.join("src").join("models").join("user.rs"), "pub struct User;").unwrap();
        let mut pages: Vec<(String, String)> = crate::install::generated_files(&root).into_iter().map(|(rel, _, content, _)| (rel, content)).collect();
        pages.extend(crate::install_vue::pages(true));
        let _ = std::fs::remove_dir_all(&root);
        assert!(pages.len() > 30, "so {} paginas geradas", pages.len());
        assert!(pages.iter().any(|(rel, _)| rel.ends_with("Login.tsx")) && pages.iter().any(|(rel, _)| rel.ends_with("Welcome.vue")));
        let mut fixed = Vec::new();
        for (rel, content) in &pages {
            for literal in visible_literals(rel, content) {
                if !LITERAIS_PERMITIDOS.contains(&literal.as_str()) {
                    fixed.push(format!("{rel}: {literal}"));
                }
            }
        }
        assert!(fixed.is_empty(), "texto fixo nas paginas geradas: {fixed:?}");
    }

    /// As views do pacote (resources/views/**/*.html: as paginas de erro): o texto e `ptah_t(...)`.
    #[test]
    fn views_html_sem_texto_fixo() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "html") {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources").join("views"), &mut files);
        assert!(!files.is_empty());
        let mut fixed = Vec::new();
        for file in &files {
            let content = std::fs::read_to_string(file).unwrap();
            // O <style> e o <svg> nao sao texto.
            let content = regex::Regex::new(r"(?s)<style>.*?</style>|<svg.*?</svg>").unwrap().replace_all(&content, " ");
            for literal in visible_literals("x.html", &content) {
                fixed.push(format!("{}: {literal}", file.file_name().unwrap().to_string_lossy()));
            }
        }
        assert!(fixed.is_empty(), "texto fixo nas views: {fixed:?}");
        // As chaves que as views pedem ao `ptah_t` existem nos dois idiomas.
        let used = regex::Regex::new(r#"ptah_t\("([a-z0-9_]+)"\)"#).unwrap();
        for file in &files {
            let content = std::fs::read_to_string(file).unwrap();
            for c in used.captures_iter(&content) {
                assert!(UI.iter().any(|(k, _, _)| *k == &c[1]), "{}: {} sem texto", file.display(), &c[1]);
            }
        }
    }
}
