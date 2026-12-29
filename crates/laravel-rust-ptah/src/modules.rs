//! Os modulos opcionais de empresas e permissoes (F3-A): as chaves `ptah.modules.company`,
//! `ptah.modules.permissions`, `ptah.company.*` e `ptah.permissions.*` do ptah PHP, com os
//! mesmos nomes de variavel de ambiente. Os dois comecam desligados, como no PHP: ligados, as
//! tabelas entram no `migrate`, as rotas de administracao existem e o motor das telas passa a
//! escopar por empresa e a perguntar ao RBAC.
//!
//! O app muda no `with_config`: `config.section_mut::<ptah::ModulesConfig>().permissions = true`.

use laravel::config::Section;

#[derive(Debug, Clone, Section)]
pub struct ModulesConfig {
    /// `ptah.modules.company`: empresas, o seletor de empresa e o escopo `companyField` das telas.
    #[env("PTAH_MODULE_COMPANY", default = false)]
    pub company: bool,
    /// `ptah.modules.permissions`: o RBAC (roles, paginas, objetos, auditoria) e as telas dele.
    #[env("PTAH_MODULE_PERMISSIONS", default = false)]
    pub permissions: bool,
    /// `ptah.modules.menu` (F4-B): a tabela `menus` e o admin do menu (`/ptah-menu`). O driver
    /// `database` do menu (`PTAH_MENU_DRIVER`) tambem a liga (era o que existia antes do modulo).
    #[env("PTAH_MODULE_MENU", default = false)]
    pub menu: bool,
    /// `ptah.company.logo_disk`: o disco do logo das empresas (`ptah_companies.logo_path`).
    #[env("PTAH_LOGO_DISK", default = "public")]
    pub logo_disk: String,
    /// `ptah.permissions.driver`: `ptah` (o RBAC das tabelas, so com o modulo ligado) ou `gate`
    /// (o `Gate` do app, sempre valendo: `PtahServiceProvider::gate`).
    #[env("PTAH_PERMISSION_DRIVER", default = "ptah")]
    pub driver: String,
    /// `ptah.permissions.gate_ability`: a habilidade que o driver `gate` pergunta para uma acao da
    /// tela (`{identifier}` e o `permissionIdentifier`, `{action}` create/read/update/delete).
    #[env("PTAH_PERMISSION_GATE_ABILITY", default = "{identifier}.{action}")]
    pub gate_ability: String,
    /// `ptah.permissions.cache`: o mapa de permissoes no cache (por geracao).
    #[env("PTAH_PERMISSION_CACHE", default = true)]
    pub cache: bool,
    /// `ptah.permissions.cache_ttl` (segundos).
    #[env("PTAH_PERMISSION_CACHE_TTL", default = 3600)]
    pub cache_ttl: i64,
    /// `ptah.permissions.company_session_key`: a chave da sessao com a empresa ativa.
    #[env("PTAH_COMPANY_SESSION_KEY", default = "ptah_company_id")]
    pub company_session_key: String,
    /// `ptah.permissions.audit`: grava os acessos concedidos em `ptah_permission_audits`.
    #[env("PTAH_PERMISSION_AUDIT", default = false)]
    pub audit: bool,
    /// `ptah.permissions.audit_denied`: tambem os negados (com o `audit` ligado).
    #[env("PTAH_PERMISSION_AUDIT_DENIED", default = true)]
    pub audit_denied: bool,
    /// `ptah.permissions.audit_master`: tambem os de quem e MASTER.
    #[env("PTAH_PERMISSION_AUDIT_MASTER", default = false)]
    pub audit_master: bool,
    /// `ptah.permissions.audit_retention_days`: a janela padrao do `ptah:audit-prune`.
    #[env("PTAH_PERMISSION_AUDIT_RETENTION_DAYS", default = 90)]
    pub audit_retention_days: i64,
    /// `ptah.permissions.multi_company`: os papeis por empresa contam (a empresa da sessao).
    /// Desligado, so os papeis globais (`company_id` nulo).
    #[env("PTAH_MULTI_COMPANY", default = true)]
    pub multi_company: bool,
    /// `ptah.permissions.allow_guest`: um visitante passa (padrao: nega).
    #[env("PTAH_PERMISSION_ALLOW_GUEST", default = false)]
    pub allow_guest: bool,
    /// `ptah.permissions.admin_name` / `admin_email` / `admin_password`: o admin do `ptah:seed-defaults`.
    /// Sem senha, uma aleatoria e mostrada uma vez (nunca uma senha fixa no codigo).
    #[env("PTAH_ADMIN_NAME", default = "Admin")]
    pub admin_name: String,
    #[env("PTAH_ADMIN_EMAIL", default = "admin@admin.com")]
    pub admin_email: String,
    #[env("PTAH_ADMIN_PASSWORD")]
    pub admin_password: Option<String>,
    /// `ptah.impersonation.enabled`: entrar como outro usuario pela tela de usuarios (precisa do
    /// modulo de permissoes). Para o MASTER e para quem tem `read` em `ptah.impersonate`.
    #[env("PTAH_IMPERSONATION", default = false)]
    pub impersonation: bool,
    /// `ptah.structure_editor`: sem o modulo de permissoes, a tela de empresas fica fechada
    /// (ninguem e distinguivel de um administrador); `true` abre para quem esta logado.
    #[env("PTAH_STRUCTURE_EDITOR", default = false)]
    pub structure_editor: bool,
    /// `ptah.crud.config_editor`: o mesmo para o editor do CrudConfig (sem o modulo de permissoes).
    #[env("PTAH_CONFIG_EDITOR", default = false)]
    pub config_editor: bool,
}

impl ModulesConfig {
    /// Os padroes do ptah PHP (os dois modulos desligados).
    pub fn defaults() -> Self {
        Self {
            company: false,
            permissions: false,
            menu: false,
            logo_disk: "public".into(),
            driver: "ptah".into(),
            gate_ability: "{identifier}.{action}".into(),
            cache: true,
            cache_ttl: 3600,
            company_session_key: "ptah_company_id".into(),
            audit: false,
            audit_denied: true,
            audit_master: false,
            audit_retention_days: 90,
            multi_company: true,
            allow_guest: false,
            admin_name: "Admin".into(),
            admin_email: "admin@admin.com".into(),
            admin_password: None,
            impersonation: false,
            structure_editor: false,
            config_editor: false,
        }
    }

    /// `CrudPermission::driver()`: so `gate` muda; qualquer outro valor e `ptah`.
    pub fn gate_driver(&self) -> bool {
        self.driver.trim().eq_ignore_ascii_case("gate")
    }

    /// `CrudPermission::active()`: as permissoes da tela e das colunas valem — o driver `gate`
    /// sempre, o `ptah` so com o modulo ligado.
    pub fn enforced(&self) -> bool {
        self.gate_driver() || self.permissions
    }

    /// O escopo por empresa vale (o modulo de empresas; o de permissoes liga o de empresas).
    pub fn company_on(&self) -> bool {
        self.company || self.permissions
    }

    /// `CrudPermission::ability`: `{identifier}.{action}` preenchido (um padrao vazio e o padrao).
    pub fn ability(&self, identifier: &str, action: &str) -> String {
        let pattern = if self.gate_ability.trim().is_empty() { "{identifier}.{action}" } else { self.gate_ability.as_str() };
        pattern.replace("{identifier}", identifier).replace("{action}", action)
    }
}

/// A config atual; fora de uma requisicao (testes), os padroes.
pub(crate) fn current() -> ModulesConfig {
    if laravel::context::Context::current().is_none() {
        return ModulesConfig::defaults();
    }
    laravel::config().section::<ModulesConfig>().clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desligados_por_padrao_como_no_php() {
        let cfg = ModulesConfig::defaults();
        assert!(!cfg.company && !cfg.permissions && !cfg.enforced() && !cfg.company_on());
        let source = include_str!("modules.rs");
        for line in [
            "#[env(\"PTAH_MODULE_COMPANY\", default = false)]",
            "#[env(\"PTAH_MODULE_PERMISSIONS\", default = false)]",
            "#[env(\"PTAH_PERMISSION_DRIVER\", default = \"ptah\")]",
            "#[env(\"PTAH_STRUCTURE_EDITOR\", default = false)]",
            "#[env(\"PTAH_COMPANY_SESSION_KEY\", default = \"ptah_company_id\")]",
            "#[env(\"PTAH_PERMISSION_AUDIT_DENIED\", default = true)]",
        ] {
            assert!(source.contains(line), "{line}");
        }
        let gate = ModulesConfig { driver: "GATE".into(), ..ModulesConfig::defaults() };
        assert!(gate.gate_driver() && gate.enforced(), "o driver gate vale sem o modulo");
        let on = ModulesConfig { permissions: true, ..ModulesConfig::defaults() };
        assert!(on.enforced() && on.company_on(), "permissoes ligam o escopo de empresa (ptah:module)");
        assert_eq!(on.ability("products", "update"), "products.update");
        let spatie = ModulesConfig { gate_ability: "{action} {identifier}".into(), ..ModulesConfig::defaults() };
        assert_eq!(spatie.ability("products", "update"), "update products");
        let blank = ModulesConfig { gate_ability: " ".into(), ..ModulesConfig::defaults() };
        assert_eq!(blank.ability("x", "read"), "x.read");
    }
}
