//! `actionVisibleWhen` quando a regra e uma funcao do app (`"@App\CrudActions\PodeBaixarTitulo"`).
//!
//! No PHP e uma classe invocavel (`__invoke(Model $row): bool`). No Rust o app registra uma
//! funcao no provider com o MESMO nome, e a config importada do PHP funciona sem mudar:
//!
//! ```ignore
//! PtahServiceProvider::new().action_visibility("App\\CrudActions\\Financial\\PodeBaixarTitulo", |row| {
//!     row.get("status").and_then(|v| v.as_str()) == Some("aberto")
//! })
//! ```
//!
//! O nome e casado sem o `@` inicial, sem `\` nas pontas, com `/` valendo `\` e sem diferenciar
//! maiusculas. Funcao nao registrada (ou que entra em panico): a acao fica escondida (falha
//! fechada), com um aviso por nome.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Map, Value};

/// A funcao de uma visibilidade: recebe a linha (sem as colunas negadas e escondidas).
pub type ActionVisibility = Arc<dyn Fn(&Map<String, Value>) -> bool + Send + Sync>;

type Registry = Vec<(String, ActionVisibility)>;

static FUNCTIONS: OnceLock<Registry> = OnceLock::new();
static WARNED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

pub(crate) fn set(functions: Registry) {
    let _ = FUNCTIONS.set(functions);
}

/// O nome como o registro compara: sem `@`, `/` vira `\`, sem `\` nas pontas, em minusculas.
pub(crate) fn normalize(name: &str) -> String {
    let name = name.trim();
    let name = name.strip_prefix('@').unwrap_or(name).replace('/', "\\");
    name.trim().trim_matches('\\').to_lowercase()
}

/// A funcao registrada para esse nome.
pub(crate) fn find(name: &str) -> Option<ActionVisibility> {
    let key = normalize(name);
    FUNCTIONS.get()?.iter().find(|(n, _)| *n == key).map(|(_, f)| f.clone())
}

/// Roda a funcao nomeada (`@Nome`). Nao registrada ou em panico: `false`, com um aviso por nome.
pub(crate) fn call(name: &str, row: &Map<String, Value>) -> bool {
    let Some(function) = find(name) else {
        warn_once(name, "ptah: actionVisibleWhen function is not registered; the action stays hidden (register it with PtahServiceProvider::action_visibility)");
        return false;
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| function(row))) {
        Ok(visible) => visible,
        Err(_) => {
            warn_once(name, "ptah: actionVisibleWhen function panicked; the action stays hidden");
            false
        }
    }
}

/// Uma funcao do `actionVisibleWhen` da config que nenhuma registrada atende (o `ptah:check`).
pub(crate) fn unregistered(name: &str) -> bool {
    find(name).is_none()
}

fn warn_once(name: &str, message: &str) {
    let mut guard = WARNED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.get_or_insert_with(HashSet::new).insert(normalize(name)) {
        tracing::warn!(name = normalize(name), "{message}");
    }
}

/// As funcoes dos testes (o registro e um so por processo).
#[cfg(test)]
pub(crate) fn install_for_tests() {
    let open: ActionVisibility = Arc::new(|row: &Map<String, Value>| row.get("status").and_then(Value::as_str) == Some("open"));
    let boom: ActionVisibility = Arc::new(|_: &Map<String, Value>| panic!("boom"));
    let _ = FUNCTIONS.set(vec![(normalize(r"App\CrudActions\Financial\CanPay"), open), (normalize(r"Acts\Boom"), boom)]);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn row(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn normalize_names() {
        assert_eq!(normalize(r"@\App\X\Y"), normalize(r"App\X\Y"));
        assert_eq!(normalize("@App/X/Y"), r"app\x\y");
    }

    #[test]
    fn registered_unregistered_and_panicking() {
        install_for_tests();
        assert!(call(r"@App\CrudActions\Financial\CanPay", &row(json!({"status": "open"}))));
        assert!(call(r"@\app\crudactions\financial\canpay", &row(json!({"status": "open"}))));
        assert!(!call(r"@App\CrudActions\Financial\CanPay", &row(json!({"status": "paid"}))));
        assert!(!call(r"@App\Nope", &row(json!({"status": "open"}))));
        assert!(!call(r"@Acts\Boom", &row(json!({}))));
        assert!(unregistered("@App\\Nope") && !unregistered(r"@App\CrudActions\Financial\CanPay"));
    }
}
