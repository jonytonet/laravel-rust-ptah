//! `ptah:config:relabel` (o ConfigRelabelCommand do ptah PHP): refaz os `colsNomeLogico` pelo
//! humanizador do forge. Por padrao so quando o rotulo atual e a mesma palavra sem acento
//! ("Situacao" → "Situação"); `--all` troca todo rotulo diferente (pede confirmacao).

use laravel::console::{Console, command};
use serde_json::Value;

use crate::crud_store::{self, StoredConfig};

/// Uma troca: indice da coluna, campo, de, para.
pub(crate) type Change = (usize, String, String, String);

/// O plano de uma linha (`buildPlan`).
pub(crate) fn plan_for(config: &Value, all: bool) -> Vec<Change> {
    let mut changes = Vec::new();
    for (index, col) in config.get("cols").and_then(Value::as_array).into_iter().flatten().enumerate() {
        // Uma acao de linha (`colsTipo: action`, campo `id`) tem o rotulo do botao: o humanizador
        // a renomearia para "Id" (o PHP tambem pula desde a 1.67.3).
        if crud_store::php_empty(col.get("colsNomeFisico")) || col.get("colsTipo").and_then(Value::as_str) == Some("action") {
            continue;
        }
        let field = crate::config::scalar_text(&col["colsNomeFisico"]);
        let current = col.get("colsNomeLogico").map(crate::config::scalar_text).unwrap_or_default();
        let new = crate::forge::humanize(&field);
        if current == new {
            continue;
        }
        if !all && super::ascii(&current) != super::ascii(&new) {
            continue;
        }
        changes.push((index, field, current, new));
    }
    changes
}

/// Redoes the column labels with the humanizer (accents by default; --all changes everything).
#[command("ptah:config:relabel")]
pub async fn relabel(
    /// Shows the changes without saving.
    #[arg(long)]
    dry_run: bool,
    /// Changes every label that differs from the humanizer (overrides the accent heuristic).
    #[arg(long)]
    all: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let rows = crud_store::all().await?;
    if rows.is_empty() {
        console.info("No crud_configs found — nothing to relabel.");
        return Ok(0);
    }
    let plan: Vec<(StoredConfig, Vec<Change>)> = rows.into_iter().map(|r| {
        let changes = plan_for(&r.config, all);
        (r, changes)
    }).filter(|(_, c)| !c.is_empty()).collect();
    if plan.is_empty() {
        console.info("Nothing to relabel — every colsNomeLogico is already up to date (or custom; run --all to override).");
        return Ok(0);
    }
    for (row, changes) in &plan {
        console.line(format!("  {}{}", row.model, if row.route.is_empty() { String::new() } else { format!(" @{}", row.route) }));
        console.table(["Field", "Before", "After"], changes.iter().map(|(_, f, from, to)| [f.clone(), from.clone(), to.clone()]));
    }
    if dry_run {
        console.new_line();
        console.info("Dry-run: no changes were persisted.");
        return Ok(0);
    }
    if !console.confirm("Apply the relabeling above?").default(false).await? {
        console.warn("Aborted — no changes were persisted.");
        return Ok(0);
    }
    // Tudo ou nada: o PHP grava numa transacao; aqui todas as configs sao validadas antes da
    // primeira gravacao (uma recusada nao deixa o conjunto pela metade).
    let mut updated: Vec<(String, String, Value)> = Vec::new();
    for (row, changes) in &plan {
        let mut config = row.config.clone();
        for (index, _, _, to) in changes {
            config["cols"][*index]["colsNomeLogico"] = Value::String(to.clone());
        }
        if let Err(e) = crud_store::validate(&config, &row.model).await? {
            console.error(format!("{} — nothing was persisted.", e.message));
            return Ok(1);
        }
        updated.push((row.model.clone(), row.route.clone(), config));
    }
    for (model, route, config) in &updated {
        crud_store::write(model, config, route).await?;
    }
    console.new_line();
    console.info(format!("Relabeled {} config(s).", updated.len()));
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn so_acentos_por_padrao() {
        let config = json!({"cols": [
            {"colsNomeFisico": "situacao", "colsNomeLogico": "Situacao"},
            {"colsNomeFisico": "descricao", "colsNomeLogico": "Meu Título"},
            {"colsNomeFisico": "preco", "colsNomeLogico": "Preço"},
            {"colsNomeLogico": "sem campo"},
            {"colsNomeFisico": "id", "colsTipo": "action", "colsNomeLogico": "Ver"}
        ]});
        let plan = plan_for(&config, false);
        assert_eq!(plan, vec![(0, "situacao".to_owned(), "Situacao".to_owned(), "Situação".to_owned())]);
        // --all troca o rotulo customizado, mas nunca o da coluna de acao.
        let all = plan_for(&config, true);
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|(_, field, _, _)| field != "id"));
    }
}
