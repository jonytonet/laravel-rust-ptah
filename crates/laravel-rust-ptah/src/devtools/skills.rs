//! `ptah:skills`: as skills de agente do ptah no formato do Laravel for Rust (`.agents/skills/
//! <nome>/SKILL.md`, carregadas sob demanda) e o bloco do ptah no `AGENTS.md` do app — o
//! equivalente da tag `ptah-skills` e das guidelines Boost do PHP. As skills sao do pacote (o PHP
//! publica com `vendor:publish --tag=ptah-skills`): uma que ja existe e difere fica como esta (o
//! `vendor:publish` sem `--force`), e o comando avisa; `--force` a troca. O bloco do `AGENTS.md` fica entre
//! marcadores e e sempre o desta versao.

use std::path::Path;

use laravel::console::{Console, command};

pub const AGENTS_BLOCK: &str = include_str!("../../resources/agents/AGENTS.md");

pub const SKILLS: [(&str, &str); 3] = [
    ("ptah-development", include_str!("../../resources/agents/skills/ptah-development/SKILL.md")),
    ("ptah-scaffold", include_str!("../../resources/agents/skills/ptah-scaffold/SKILL.md")),
    ("ptah-config", include_str!("../../resources/agents/skills/ptah-config/SKILL.md")),
];

const BEGIN: &str = "<!-- ptah:begin (laravel ptah:skills rewrites this block) -->";
const END: &str = "<!-- ptah:end -->";

fn normalized(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// O `AGENTS.md` com o bloco do ptah desta versao (no lugar do anterior, ou no fim).
pub(crate) fn with_block(current: &str) -> String {
    let block = format!("{BEGIN}\n{}{END}\n", normalized(AGENTS_BLOCK));
    let current = normalized(current);
    match (current.find(BEGIN), current.find(END)) {
        (Some(start), Some(end)) if end > start => format!("{}{block}{}", &current[..start], current[end + END.len()..].trim_start_matches('\n')),
        _ => {
            let sep = if current.is_empty() { "" } else if current.ends_with("\n\n") { "" } else if current.ends_with('\n') { "\n" } else { "\n\n" };
            format!("{current}{sep}{block}")
        }
    }
}

/// O que falta ou esta velho no app (o `ptah:upgrade-check` usa): skills e o bloco.
pub(crate) fn stale(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for (name, content) in SKILLS {
        let file = root.join(".agents").join("skills").join(name).join("SKILL.md");
        if std::fs::read_to_string(&file).map(|c| normalized(&c)).ok().as_deref() != Some(&normalized(content)) {
            out.push(format!(".agents/skills/{name}/SKILL.md"));
        }
    }
    let agents = std::fs::read_to_string(root.join("AGENTS.md")).unwrap_or_default();
    if normalized(&agents) != with_block(&agents) {
        out.push("AGENTS.md (ptah block)".into());
    }
    out
}

/// Publica as skills de agente do ptah em .agents/skills e o bloco do ptah no AGENTS.md.
#[command("ptah:skills")]
pub async fn skills(
    /// Troca tambem as skills do ptah que foram editadas no app.
    #[arg(long)]
    force: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let root = super::base_path();
    for (name, content) in SKILLS {
        let file = root.join(".agents").join("skills").join(name).join("SKILL.md");
        let rel = format!(".agents/skills/{name}/SKILL.md");
        match std::fs::read_to_string(&file).map(|c| normalized(&c)) {
            Ok(current) if current == normalized(content) => console.line(format!("  up to date  {rel}")),
            Ok(_) if !force => {
                console.warn(format!("{rel} differs from this version's (edited, or from an older ptah): left as is; --force replaces it."));
            }
            existing => {
                crate::forge::write(&file, content)?;
                console.line(format!("  {}  {rel}", if existing.is_ok() { "updated" } else { "created" }));
            }
        }
    }
    let agents = root.join("AGENTS.md");
    let current = std::fs::read_to_string(&agents).unwrap_or_default();
    let updated = with_block(&current);
    if normalized(&current) == updated {
        console.line("  up to date  AGENTS.md (ptah block)");
    } else {
        crate::forge::write(&agents, &updated)?;
        console.line(format!("  {}  AGENTS.md (ptah block)", if current.is_empty() { "created" } else { "updated" }));
    }
    // O CLAUDE.md do esqueleto importa o AGENTS.md (`@AGENTS.md`): nada a fazer nele.
    console.info(format!("Agent skills of laravel-rust-ptah {} published.", env!("CARGO_PKG_VERSION")));
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bloco_do_agents_md_idempotente() {
        let first = with_block("# App\n\nNotes.\n");
        assert!(first.starts_with("# App\n\nNotes.\n\n<!-- ptah:begin"));
        assert!(first.ends_with("<!-- ptah:end -->\n"));
        assert_eq!(with_block(&first), first, "rodar de novo nao muda nada");
        let edited = first.replace("## Ptah (laravel-rust-ptah)", "## Ptah velho") + "\n## Depois\n";
        let again = with_block(&edited);
        assert!(again.contains("## Ptah (laravel-rust-ptah)") && !again.contains("Ptah velho") && again.ends_with("## Depois\n"));
        assert!(with_block("").starts_with(BEGIN));
        for (name, content) in SKILLS {
            assert!(content.starts_with(&format!("---\nname: {name}\ndescription: ")), "{name}");
        }
    }
}
