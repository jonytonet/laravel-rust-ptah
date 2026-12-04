//! A parte pura do PermissionService do ptah PHP: o mapa de permissoes montado das linhas que
//! concedem algo, o mapa qualificado (`pagina::obj_key`, `pagina::secao::obj_key`), a ordem de
//! resolucao (o mapa simples primeiro; o qualificado so quando a chave tem `::` e o simples nao a
//! tem) e a lista fechada de acoes. Sem banco: os testes usam direto.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// As unicas acoes validas (`PermissionService::ACTIONS`): viram o nome da coluna `can_{acao}`.
pub const ACTIONS: [&str; 4] = ["create", "read", "update", "delete"];

/// O separador da chave qualificada (`PermissionService::KEY_QUALIFIER`).
pub const KEY_QUALIFIER: &str = "::";

/// A acao da lista fechada, em minusculas; None para qualquer outra.
pub fn action(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    ACTIONS.iter().copied().find(|a| *a == lower)
}

/// As quatro flags de um objeto.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flags {
    pub create: bool,
    pub read: bool,
    pub update: bool,
    pub delete: bool,
}

impl Flags {
    pub const ALL: Self = Self { create: true, read: true, update: true, delete: true };

    pub fn get(self, action: &str) -> bool {
        match action {
            "create" => self.create,
            "read" => self.read,
            "update" => self.update,
            "delete" => self.delete,
            _ => false,
        }
    }

    /// O OU de dois papeis: basta um conceder.
    pub fn or(self, other: Self) -> Self {
        Self { create: self.create || other.create, read: self.read || other.read, update: self.update || other.update, delete: self.delete || other.delete }
    }
}

/// `obj_key` (ou a chave qualificada) -> flags.
pub type PermissionMap = BTreeMap<String, Flags>;

/// Uma linha que concede: o objeto ativo numa pagina ativa, de um papel ativo do usuario no escopo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub obj_key: String,
    pub section: String,
    pub page_slug: String,
    pub flags: Flags,
}

/// `buildPermissionMap`: por `obj_key`, o OU de todos os papeis.
pub fn bare_map(grants: &[Grant]) -> PermissionMap {
    let mut map = PermissionMap::new();
    for grant in grants.iter().filter(|g| !g.obj_key.is_empty()) {
        let entry = map.entry(grant.obj_key.clone()).or_default();
        *entry = entry.or(grant.flags);
    }
    map
}

/// `buildQualifiedPermissionMap`: as mesmas concessoes por `pagina::obj_key` e, com secao,
/// `pagina::secao::obj_key`.
pub fn qualified_map(grants: &[Grant]) -> PermissionMap {
    let mut map = PermissionMap::new();
    for grant in grants.iter().filter(|g| !g.obj_key.is_empty() && !g.page_slug.is_empty()) {
        for key in qualified_keys(grant) {
            let entry = map.entry(key).or_default();
            *entry = entry.or(grant.flags);
        }
    }
    map
}

fn qualified_keys(grant: &Grant) -> Vec<String> {
    let mut keys = vec![format!("{}{KEY_QUALIFIER}{}", grant.page_slug, grant.obj_key)];
    if !grant.section.is_empty() {
        keys.push(format!("{}{KEY_QUALIFIER}{}{KEY_QUALIFIER}{}", grant.page_slug, grant.section, grant.obj_key));
    }
    keys
}

/// O mapa do MASTER: todo objeto ativo, tudo liberado (`buildMasterPermissionMap` e o qualificado).
pub fn master_maps(objects: &[Grant]) -> (PermissionMap, PermissionMap) {
    let all: Vec<Grant> = objects.iter().map(|g| Grant { flags: Flags::ALL, ..g.clone() }).collect();
    (bare_map(&all), qualified_map(&all))
}

/// A decisao de `check()` sobre os mapas (o MASTER e o visitante ja sairam antes): o mapa
/// simples primeiro (um `obj_key` que contem `::` de verdade resolve aqui); o qualificado so
/// quando o simples nao tem a chave e ela e qualificada; o resto nega (a chave desconhecida).
pub fn decide(bare: &PermissionMap, qualified: impl FnOnce() -> Option<PermissionMap>, key: &str, action: &str) -> bool {
    if let Some(flags) = bare.get(key) {
        return flags.get(action);
    }
    if key.contains(KEY_QUALIFIER) {
        return qualified().and_then(|map| map.get(key).copied()).is_some_and(|f| f.get(action));
    }
    false
}

/// `decomposeQualifiedKey`: (obj_key, pagina, secao). Um `obj_key` cadastrado com `::` no nome
/// (`literal`) nunca e decomposto.
pub fn decompose(key: &str, literal: bool) -> (String, Option<String>, Option<String>) {
    if !key.contains(KEY_QUALIFIER) || literal {
        return (key.to_owned(), None, None);
    }
    let parts: Vec<&str> = key.split(KEY_QUALIFIER).collect();
    if parts.len() >= 3 {
        return (parts[2..].join(KEY_QUALIFIER), Some(parts[0].to_owned()), Some(parts[1].to_owned()));
    }
    (parts[1].to_owned(), Some(parts[0].to_owned()), None)
}

/// O `actionPermission` no formato do ACL do proprio ptah (`objeto:acao`, `agenda:update`):
/// com o modulo ligado ele e resolvido pelo RBAC; qualquer outro valor e um Gate.
pub fn acl_ability(ability: &str) -> Option<(String, &'static str)> {
    let (key, verb) = ability.rsplit_once(':')?;
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')) {
        return None;
    }
    let verb = ACTIONS.iter().copied().find(|a| *a == verb)?;
    Some((key.to_owned(), verb))
}

/// `roleNamesMatch`: igual depois de minusculas e sem espacos nas pontas — nada mais solto
/// ("Vendas Externas" nao e "vendas-externas").
pub fn role_names_match(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim().to_lowercase(), b.trim().to_lowercase());
    !a.is_empty() && a == b
}

/// O rotulo curto de uma empresa (`Company::getLabelDisplay`): a sigla em maiusculas, senao as
/// iniciais (ate 4) do nome, senao as 4 primeiras letras.
pub fn label_display(label: Option<&str>, name: &str) -> String {
    if let Some(label) = label.map(str::trim).filter(|l| !l.is_empty()) {
        return label.to_uppercase();
    }
    let mut initials = String::new();
    for word in name.split_whitespace() {
        if initials.chars().count() >= 4 {
            break;
        }
        initials.extend(word.chars().next().into_iter().flat_map(char::to_uppercase));
    }
    if initials.is_empty() { name.chars().take(4).collect::<String>().to_uppercase() } else { initials }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(page: &str, section: &str, key: &str, flags: Flags) -> Grant {
        Grant { obj_key: key.into(), section: section.into(), page_slug: page.into(), flags }
    }

    const R: Flags = Flags { create: false, read: true, update: false, delete: false };
    const C: Flags = Flags { create: true, read: false, update: false, delete: false };

    #[test]
    fn so_as_acoes_marcadas_e_o_ou_entre_papeis() {
        // grants_only_the_actions_marked_true + multiple_roles_combine_with_or_logic
        let map = bare_map(&[grant("vendas", "main", "vendas.pedido", R), grant("vendas", "main", "vendas.pedido", C)]);
        let f = map["vendas.pedido"];
        assert!(f.read && f.create && !f.update && !f.delete);
        assert!(decide(&map, || None, "vendas.pedido", "create"));
        assert!(!decide(&map, || None, "vendas.pedido", "delete"));
        // Uma chave que ninguem cadastrou nega (o MASTER sai antes, no service).
        assert!(!decide(&map, || None, "nao.existe", "read"));
    }

    #[test]
    fn acao_fora_da_lista_e_recusada() {
        // invalid_action_is_rejected_without_touching_the_query
        assert_eq!(action("READ"), Some("read"));
        assert_eq!(action(" delete "), Some("delete"));
        assert_eq!(action("manage"), None);
        assert_eq!(action("read; drop table"), None);
        assert!(!Flags::ALL.get("manage"));
    }

    #[test]
    fn chave_qualificada() {
        // bare_key_still_ors_grants_across_colliding_pages / qualified_key_disambiguates_a_grant_only_on_one_page
        let grants = [grant("vendas", "main", "exportar", R), grant("estoque", "toolbar", "exportar", Flags::default())];
        let bare = bare_map(&grants);
        let qualified = qualified_map(&grants);
        assert!(decide(&bare, || Some(qualified.clone()), "exportar", "read"), "o simples faz OU entre as paginas");
        // O simples nao tem `vendas::exportar`: cai no qualificado.
        assert!(decide(&bare, || Some(qualified.clone()), "vendas::exportar", "read"));
        assert!(!decide(&bare, || Some(qualified.clone()), "estoque::exportar", "read"));
        // three_part_key_disambiguates_by_section_within_the_same_page
        assert!(!decide(&bare, || Some(qualified.clone()), "estoque::toolbar::exportar", "read"));
        assert!(decide(&bare, || Some(qualified.clone()), "vendas::main::exportar", "read"));
        // nonexistent_page_in_the_qualified_key_denies
        assert!(!decide(&bare, || Some(qualified.clone()), "financeiro::exportar", "read"));
        // an_obj_key_containing_the_qualifier_literally_resolves_via_the_bare_map_first
        let literal = bare_map(&[grant("x", "main", "a::b", R)]);
        let mut asked = false;
        assert!(decide(&literal, || {
            asked = true;
            None
        }, "a::b", "read"));
        assert!(!asked, "o qualificado nem e consultado");
        // master_passes_the_qualified_key_too
        let (mb, mq) = master_maps(&grants);
        assert!(decide(&mb, || Some(mq.clone()), "estoque::toolbar::exportar", "delete"));
    }

    #[test]
    fn decompor_a_chave() {
        assert_eq!(decompose("vendas.exportar", false), ("vendas.exportar".into(), None, None));
        assert_eq!(decompose("vendas::exportar", false), ("exportar".into(), Some("vendas".into()), None));
        assert_eq!(decompose("vendas::toolbar::a::b", false), ("a::b".into(), Some("vendas".into()), Some("toolbar".into())));
        assert_eq!(decompose("a::b", true), ("a::b".into(), None, None), "literal primeiro");
    }

    #[test]
    fn action_permission_do_acl() {
        assert_eq!(acl_ability("agenda:update"), Some(("agenda".into(), "update")));
        assert_eq!(acl_ability("vendas.pedidos:read"), Some(("vendas.pedidos".into(), "read")));
        assert_eq!(acl_ability("orders.invoice"), None, "um nome de Gate");
        assert_eq!(acl_ability("x:manage"), None);
        assert_eq!(acl_ability("a b:read"), None);
    }

    #[test]
    fn nomes_de_papel() {
        // match_is_case_insensitive_and_trimmed_but_separators_are_significant
        assert!(role_names_match(" Vendas ", "vendas"));
        assert!(!role_names_match("Vendas Externas", "vendas-externas"));
        assert!(!role_names_match("", ""));
    }

    #[test]
    fn sigla_da_empresa() {
        assert_eq!(label_display(Some("acme"), "Acme Corp"), "ACME");
        assert_eq!(label_display(None, "Acme Corp"), "AC");
        assert_eq!(label_display(Some("  "), "uma empresa de testes grande"), "UEDT");
        assert_eq!(label_display(None, ""), "");
    }
}
