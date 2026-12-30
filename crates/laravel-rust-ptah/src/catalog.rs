//! As tabelas e colunas reais do banco (`information_schema`, schema `public`):
//! a lista que decide o que pode virar identificador SQL. Nada que vem da
//! config ou do cliente vira nome de tabela ou coluna sem passar por aqui —
//! relacoes, `joins`, `colsSource`, totais, quebras e o searchdropdown.
//!
//! Uma por requisicao: cada tabela e lida uma vez e lembrada ate o fim dela.

use std::collections::HashMap;

use laravel::db::{self, col};

/// `^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)?$` (SqlIdentifier do PHP).
pub fn is_safe(identifier: &str) -> bool {
    let mut parts = identifier.split('.');
    let first = parts.next().unwrap_or_default();
    let second = parts.next();
    if parts.next().is_some() {
        return false;
    }
    let ok = |part: &str| {
        let mut chars = part.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    ok(first) && second.is_none_or(ok)
}

/// Um nome simples (sem ponto).
pub fn is_plain(identifier: &str) -> bool {
    is_safe(identifier) && !identifier.contains('.')
}

#[derive(Debug, Default, Clone)]
pub struct Catalog {
    tables: HashMap<String, Option<Vec<(String, String)>>>,
}

impl Catalog {
    /// Ja conhecendo a tabela da tela (a config acabou de ler as colunas dela).
    pub fn with(table: &str, columns: Vec<(String, String)>) -> Self {
        let mut catalog = Self::default();
        catalog.tables.insert(table.to_owned(), Some(columns));
        catalog
    }

    /// As colunas (nome, tipo) de uma tabela; None quando ela nao existe.
    pub async fn columns(&mut self, table: &str) -> laravel::Result<Option<&[(String, String)]>> {
        if !is_plain(table) {
            return Ok(None);
        }
        if !self.tables.contains_key(table) {
            let found: Vec<(String, String)> = if crate::dialect::mysql() {
                crate::dialect::describe(table).await?.into_iter().map(|c| (c.name, c.data_type)).collect()
            } else { db::table("information_schema.columns")
                .select(["column_name", "data_type"])
                .filter(col("table_schema").eq("public") & col("table_name").eq(table.to_owned()))
                .order_by(col("ordinal_position").asc())
                .get::<(String, String)>()
                .await? };
            self.tables.insert(table.to_owned(), (!found.is_empty()).then_some(found));
        }
        Ok(self.tables.get(table).and_then(|t| t.as_deref()))
    }

    pub async fn has_table(&mut self, table: &str) -> laravel::Result<bool> {
        Ok(self.columns(table).await?.is_some())
    }

    /// O tipo de `tabela.coluna`, so quando as duas existem.
    pub async fn column_type(&mut self, table: &str, column: &str) -> laravel::Result<Option<String>> {
        Ok(self
            .columns(table)
            .await?
            .and_then(|cols| cols.iter().find(|(name, _)| name.eq_ignore_ascii_case(column)).map(|(_, kind)| kind.clone())))
    }

    pub async fn has_column(&mut self, table: &str, column: &str) -> laravel::Result<bool> {
        Ok(self.column_type(table, column).await?.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identificador_seguro() {
        assert!(is_safe("customers.name"));
        assert!(is_safe("_x1"));
        assert!(!is_safe("a.b.c"));
        assert!(!is_safe("name; drop table x"));
        assert!(!is_safe("1abc"));
        assert!(!is_safe(""));
        assert!(!is_plain("a.b"));
    }
}
