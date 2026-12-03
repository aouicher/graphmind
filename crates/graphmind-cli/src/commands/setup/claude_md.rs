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

In any graphmind-registered project, code exploration goes through the graphmind MCP tools FIRST, before grep/rg/find, Glob, reading whole files or spawning Explore agents:

| Need | Tool |
|------|------|
| Find a symbol by name or intent | `gm_search` |
| Read one symbol: source + callers + callees | `gm_fn` (prefer it over Read when you know the name) |
| Structure of a file before reading it | `gm_outline` |
| Who reaches this function | `gm_who_calls_chain`, `gm_query` |
| Blast radius before changing a function or file | `gm_fn_impact`, `gm_impact` |
| Impact of the current diff, before a commit or PR | `gm_diff_impact` |
| A symbol in another registered project | `gm_cross_query` |

Grep stays right for string literals, config values, env vars, logs and non-code files. In a registered project, a grep for a code symbol is refused by the graphmind hook; if graphmind can't answer, re-run it with `# graphmind-tried` appended (Grep tool: `|graphmind-tried` appended to the pattern).

When you delegate code work to a sub-agent, tell it to use these tools. In another git worktree, pass `project=<absolute path of the worktree>`.

Outside a registered project (`graphmind which` prints nothing and exits with code 1), use `gm_list_projects` and pass `project=<slug>` for questions about a registered project. For the current folder when it is not registered, use your normal tools (and suggest `graphmind init` to index it). The user can also type `/gm <query>`.

**Memory**: when a durable decision, convention or bug emerges, save it with `gm_memory_add` (type decision, convention, pattern or bug), project-scoped by default, `global=true` for cross-project or personal facts. When the user corrects a decision, update its fact (`gm_memory_update`) instead of adding another. `priority` only for the few facts every session needs. Skip task progress and anything derivable from code or git."#;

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

    /// The 0.3.15 block, frozen: its text and the fingerprint 0.3.15 recorded in the blocks it
    /// wrote (`<!-- GM:HASH:a15c7a118b6aeb98 -->`). If `gm_fingerprint` or `gm_block_body` ever
    /// change, every installed block would read as edited and setup would keep it: this fails
    /// first. The fixture is not the current text, so it is never updated with it.
    const BLOCK_0_3_15: &str = include_str!("fixtures/gm_block_0.3.15.md");
    const BLOCK_0_3_15_FINGERPRINT: &str = "a15c7a118b6aeb98";

    /// A block graphmind wrote (its text matches its recorded fingerprint) is replaced by the
    /// current text; a block the person changed is kept. Checked on the real 0.3.15 block.
    #[test]
    fn an_installed_0_3_15_block_is_replaced_unless_edited() {
        let installed = format!(
            "<!-- GM:START -->\n<!-- GM:HASH:{BLOCK_0_3_15_FINGERPRINT} -->\n<!-- GM:VERSION:0.3.15 -->\n\n{BLOCK_0_3_15}\n\n<!-- GM:END -->"
        );
        assert_eq!(gm_fingerprint(&gm_block_body(&installed)), BLOCK_0_3_15_FINGERPRINT);
        assert!(!gm_block_edited(&installed), "an unedited 0.3.15 block is replaced");
        assert!(gm_block_edited(&installed.replace("ALWAYS use `/gm`", "prefer `/gm`")), "an edited one is kept");
        assert_ne!(gm_block_body(&installed), gm_block_body(&gm_block()), "the current text differs from 0.3.15");
        assert!(!gm_block_edited(&gm_block_marked()));
    }

    /// The block routes code exploration to the MCP tools, not the `/gm` skill, and keeps
    /// priority for the few facts every session needs.
    #[test]
    fn the_block_routes_to_mcp_tools() {
        let block = gm_block();
        for tool in ["gm_search", "gm_fn", "gm_outline", "gm_fn_impact", "gm_diff_impact"] {
            assert!(block.contains(tool), "{tool}");
        }
        assert!(!block.contains("Skill(skill"));
        assert!(!block.contains("MUST"));
        assert!(block.contains("only for the few facts every session needs"));
    }
}
