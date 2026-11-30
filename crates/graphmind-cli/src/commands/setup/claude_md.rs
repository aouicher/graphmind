//! The graphmind instruction block in ~/.claude/CLAUDE.md for `graphmind setup` and `uninstall`:
//! install or update it, leave a block the person edited (or a file that can't be read) as is,
//! and remove exactly the block on uninstall.

use super::{home_dir, Outcome};
use colored::Colorize;
use std::fs;

/// Install or update the graphmind block in ~/.claude/CLAUDE.md. A block the person edited is
/// kept (`Outcome::Kept`); a CLAUDE.md that can't be read, backed up or written is left unchanged
/// (`Outcome::LeftAlone`). A backup is made only when the file changes.
#[doc(hidden)]
pub fn install_claude_md_block() -> Outcome {
    let claude_md = home_dir().join(".claude").join("CLAUDE.md");
    let left_alone = |reason: String| {
        println!("    {} {reason}", "⊘".yellow());
        Outcome::LeftAlone(reason)
    };

    let content = match fs::read_to_string(&claude_md) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        // Writing now would replace the person's file with just the block.
        Err(e) => return left_alone(format!("can't read {} ({e}); left unchanged", claude_md.display())),
    };
    let block = gm_block_marked();

    let new_content = if let Some(start) = content.find("<!-- GM:START -->") {
        // Replace existing block in place — use char-safe slicing via find (returns byte indices on valid UTF-8 boundaries)
        let end = content.find("<!-- GM:END -->")
            .map(|i| i + "<!-- GM:END -->".len())
            .unwrap_or(content.len());
        if gm_block_edited(&content[start..end]) {
            let reason = "graphmind block in CLAUDE.md was edited; left as you set it (delete the block to get the current one)";
            println!("    {} {reason}", "→".cyan());
            return Outcome::Kept(reason.to_string());
        }
        format!("{}{}{}", &content[..start], block, &content[end..])
    } else if let Some(omc_start) = content.find("<!-- OMC:START -->") {
        // Insert before OMC block — highest attention weight position
        format!("{}{}\n\n{}", &content[..omc_start], block, &content[omc_start..])
    } else {
        // No existing block — prepend before other content
        format!("{}\n\n{}", block, content)
    };

    if new_content == content {
        println!("    {} instruction block already current", "✓".green());
        return Outcome::Unchanged;
    }
    if claude_md.exists() {
        if let Err(reason) = graphmind_config::back_up(&claude_md) {
            return left_alone(reason);
        }
    } else if let Some(parent) = claude_md.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            return left_alone(format!("can't create {} ({e})", parent.display()));
        }
    }
    match graphmind_config::write_atomic(&claude_md, new_content.as_bytes()) {
        Ok(()) => {
            println!("    {} instruction block installed", "✓".green());
            Outcome::Written
        }
        Err(e) => left_alone(format!("failed to write {} ({e}); left unchanged", claude_md.display())),
    }
}

#[doc(hidden)]
pub fn uninstall_claude_md_block() {
    let claude_md = home_dir().join(".claude").join("CLAUDE.md");
    if !claude_md.exists() {
        return;
    }

    let content = fs::read_to_string(&claude_md).unwrap_or_default();
    let Some(start) = content.find("<!-- GM:START -->") else {
        return;
    };

    if let Err(reason) = graphmind_config::back_up(&claude_md) {
        println!("    {} {reason}", "⊘".yellow());
        return;
    }

    let end = content.find("<!-- GM:END -->")
        .map(|i| i + "<!-- GM:END -->".len())
        .unwrap_or(content.len());

    let mut new_content = format!("{}{}", &content[..start], &content[end..]);

    // Collapse any run of 3+ consecutive newlines into exactly 2.
    while new_content.contains("\n\n\n") {
        new_content = new_content.replace("\n\n\n", "\n\n");
    }

    match graphmind_config::write_atomic(&claude_md, new_content.as_bytes()) {
        Ok(()) => println!("    {} instruction block removed", "✓".green()),
        Err(e) => println!("    {} failed to write CLAUDE.md: {e}", "✗".red()),
    }
}

/// The instructions of the GM block, shared by the global block (setup) and the per-project
/// section (`graphmind sync`).
pub(crate) const GM_INSTRUCTIONS: &str = r#"## Mandatory: Code exploration via graphmind

In any graphmind-registered project, ALWAYS use `/gm` as the FIRST step for ANY code exploration, architecture understanding, or symbol lookup. This applies to:
- Answering questions about how something works
- Finding symbols, callers, dependencies, outlines
- Understanding code before making changes
- Exploring architecture or blast radius

**Do NOT** spawn Explore agents, use grep/find/Glob for code structure, or delegate code search to sub-agents until `/gm` has been tried first.

To **read** a symbol's source code, use `/gm-fn <symbol>` — it returns full source + callers + callees in one call. Prefer it over Read when you already know the symbol name.

Only fall back to grep for: string literals, config values, env vars, non-code patterns.

Invoke: `Skill(skill: "gm", args: "<your query>")`

Outside a registered project (`graphmind which` prints nothing and exits with code 1), use `/gm` for questions about a registered project: it lists the registered projects (`graphmind list`) and targets the one the question is about with `--slug`. For a question about the current folder when it is not registered, use your normal tools (and suggest `graphmind init` to index it).

**Auto-memory — mandatory behavior**: You MUST proactively save knowledge to graphmind memory **during** and after every session, without waiting for the user to ask. Save immediately when something is decided or discovered — do not wait for the end of the session.

Categories and commands:
- Architectural decisions → `graphmind memory add "<decision>" --type decision`
- Patterns/conventions → `--type pattern` or `--type convention`
- Bugs found or fixed → `--type bug`
- Only the few facts every session needs → add `--priority` (injected every session, so each extra one crowds out the others)
- Cross-project or user-level facts → add `--global`

In a registered project: save without `--global` by default (project-scoped).
Outside a registered project: save with `--slug <project>` when the fact is about that project; use `--global` only for cross-project or personal facts.

Be selective — only facts useful in a future session. Skip task details and temporary state."#;

fn gm_block() -> String {
    let version = env!("CARGO_PKG_VERSION");
    format!("<!-- GM:START -->\n<!-- GM:VERSION:{version} -->\n\n{GM_INSTRUCTIONS}\n\n<!-- GM:END -->")
}

/// `gm_fingerprint(gm_block_body(..))` of every earlier stock block text, oldest first, from the
/// history of `gm_block`: 0.2.77 to 0.3.2, written before blocks carried a fingerprint, then the
/// text that invokes `Skill(skill: "gm")` without the outside-a-project line. A block without a
/// fingerprint is replaced only when its whole text is one of these: any other text was written
/// or edited by the person.
const STOCK_BLOCK_FINGERPRINTS: [&str; 8] = [
    "f3ddd91a594a5fd8",
    "6e566843a79d888f",
    "762c74aa1f1dca65",
    "badc817d7e6bb45b",
    "52a140c2072244b5",
    "c5869b2212e82172",
    "cd767b14b681f9cf",
    "a3525aa0ac26eaef",
];

/// Lines of a GM block without its marker comments (START, VERSION, HASH, END).
fn gm_block_body(block: &str) -> String {
    block
        .lines()
        .filter(|l| !l.trim_start().starts_with("<!-- GM:"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// FNV-1a: a fingerprint that is stable across Rust versions (DefaultHasher isn't).
fn gm_fingerprint(text: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// The GM block as written by this version, with a fingerprint of its text so a later setup can
/// tell whether the person has edited it.
fn gm_block_marked() -> String {
    let block = gm_block();
    let hash = gm_fingerprint(&gm_block_body(&block));
    block.replacen("<!-- GM:START -->", &format!("<!-- GM:START -->\n<!-- GM:HASH:{hash} -->"), 1)
}

/// True when the existing block's text is not what graphmind wrote: it doesn't match its
/// fingerprint or, for a block from before fingerprints, isn't one of the stock texts.
fn gm_block_edited(existing: &str) -> bool {
    let fingerprint = gm_fingerprint(&gm_block_body(existing));
    let recorded = existing
        .lines()
        .find_map(|l| l.trim().strip_prefix("<!-- GM:HASH:")?.strip_suffix(" -->"));
    match recorded {
        Some(recorded) => recorded != fingerprint,
        None => !STOCK_BLOCK_FINGERPRINTS.contains(&fingerprint.as_str()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block written by the version that told agents to use `--priority` for critical facts is
    /// unedited: setup replaces it with the current text, while a block the person changed is kept.
    #[test]
    fn a_block_with_the_previous_priority_line_is_replaced_unless_edited() {
        assert!(gm_block().contains("Only the few facts every session needs → add `--priority`"));
        let previous_line = "- Critical always-needed facts → add `--priority` (injected every session)";
        let previous = gm_block().replace(
            "- Only the few facts every session needs → add `--priority` (injected every session, so each extra one crowds out the others)",
            previous_line,
        );
        assert!(previous.contains(previous_line), "the previous line is in the block");
        // The fingerprint 0.3.12 recorded in the blocks it wrote.
        assert_eq!(gm_fingerprint(&gm_block_body(&previous)), "9f04d679619395e4");
        let marked = |block: &str| {
            let hash = gm_fingerprint(&gm_block_body(block));
            block.replacen("<!-- GM:START -->", &format!("<!-- GM:START -->\n<!-- GM:HASH:{hash} -->"), 1)
        };

        assert!(!gm_block_edited(&marked(&previous)));
        assert!(gm_block_edited(&marked(&previous).replace("Be selective", "Be very selective")));
        assert!(!gm_block_edited(&gm_block_marked()));
    }
}
