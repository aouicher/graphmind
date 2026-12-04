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

In a graphmind-registered project (`graphmind which` exits 0), explore code with graphmind FIRST, before grep/rg/find, Glob, reading whole files or spawning Explore agents. The MCP tools are `mcp__graphmind__gm_*` (load them with ToolSearch when they are deferred); without MCP, the CLI column does the same.

| When you need | MCP tool | CLI |
|---|---|---|
| A symbol, by name or intent | `gm_search` | `graphmind search "<query>"` |
| One symbol's source + callers + callees (over Read) | `gm_fn` | `graphmind fn <name>` |
| Where a symbol is and who calls it, without source | `gm_query` | `graphmind query <name>` |
| A file's structure, before reading it | `gm_outline` | `graphmind outline <file>` |
| The project's main files, to get oriented | `gm_map` | `graphmind map` |
| What a file uses / what depends on it | `gm_deps` / `gm_impact` | `graphmind deps <file>` / `graphmind impact <file>` |
| Who handles a domain event (e.g. `order_created`) | `gm_listeners` | `graphmind listeners <event>` |
| How a function is reached, from its entry points | `gm_who_calls_chain` | `graphmind who-calls <name>` |
| Blast radius, before changing a function | `gm_fn_impact` | `graphmind fn-impact <name>` |
| Impact of the current diff, before a commit or PR | `gm_diff_impact` | `graphmind diff-impact` |
| Dead code, import cycles, look-alike code (refactoring) | `gm_dead_code`, `gm_cycles`, `gm_similar` | `graphmind dead-code`, `graphmind cycles`, `graphmind similar <name>` |
| A symbol in another registered project | `gm_cross_query` | `graphmind cross query <name>` |
| A past decision or convention | `gm_memory_search` | `graphmind memory search "<query>"` |

Grep stays right for string literals, config values, env vars, logs and non-code files. A grep for a code symbol is refused by the graphmind hook; if graphmind can't answer, re-run it with `# graphmind-tried` appended (Grep tool: `|graphmind-tried` appended to the pattern).

graphmind's git hooks rebuild the graph after each commit, merge and checkout: code changed in this session and not yet committed is not in it. Read that code directly, or run `graphmind build` after a large change.

When you delegate code work to a sub-agent, tell it to use these tools. In another git worktree, pass `project=<absolute path of the worktree>`. Outside a registered project, use `gm_list_projects` and pass `project=<slug>` for questions about a registered project; for an unregistered folder, use your normal tools (and suggest `graphmind init`). The user can also type `/gm <query>`.

**Memory**: when a durable decision, convention or bug emerges, save it with `gm_memory_add` (type decision, convention, pattern or bug) project-scoped by default: outside a registered project, pass `project=<slug>` when the fact is about one, `global=true` only for cross-project or personal facts. When the user corrects a decision, update its fact (`gm_memory_update`) instead of adding another. A fact marked ⚠ names code that changed or is gone: read the code, then rewrite the fact (`gm_memory_update`), or, if it is still true, confirm it (`confirm=true`). Put the code names a fact is about in backticks: graphmind anchors it to that code. `priority` only for the few facts every session needs. Skip task progress and anything derivable from code or git."#;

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

    /// The 0.3.16 block, frozen like 0.3.15's: the fingerprint is the one 0.3.16 recorded in an
    /// installed ~/.claude/CLAUDE.md (`<!-- GM:HASH:3743442127dcc384 -->`).
    const BLOCK_0_3_16: &str = include_str!("fixtures/gm_block_0.3.16.md");
    const BLOCK_0_3_16_FINGERPRINT: &str = "3743442127dcc384";

    #[test]
    fn an_installed_0_3_16_block_is_replaced_unless_edited() {
        let installed = format!(
            "<!-- GM:START -->\n<!-- GM:HASH:{BLOCK_0_3_16_FINGERPRINT} -->\n<!-- GM:VERSION:0.3.16 -->\n\n{BLOCK_0_3_16}\n\n<!-- GM:END -->"
        );
        assert_eq!(gm_fingerprint(&gm_block_body(&installed)), BLOCK_0_3_16_FINGERPRINT);
        assert!(!gm_block_edited(&installed), "an unedited 0.3.16 block is replaced");
        assert!(gm_block_edited(&installed.replace("FIRST", "first")), "an edited one is kept");
        assert_ne!(gm_block_body(&installed), gm_block_body(&gm_block()), "the current text differs from 0.3.16");
    }

    /// The 0.3.17 to 0.3.20 block, frozen like 0.3.15's: the fingerprint is the one recorded in an
    /// installed ~/.claude/CLAUDE.md (`<!-- GM:HASH:d4795e7760edd400 -->`).
    const BLOCK_0_3_20: &str = include_str!("fixtures/gm_block_0.3.20.md");
    const BLOCK_0_3_20_FINGERPRINT: &str = "d4795e7760edd400";

    #[test]
    fn an_installed_0_3_20_block_is_replaced_unless_edited() {
        let installed = format!(
            "<!-- GM:START -->\n<!-- GM:HASH:{BLOCK_0_3_20_FINGERPRINT} -->\n<!-- GM:VERSION:0.3.20 -->\n\n{BLOCK_0_3_20}\n\n<!-- GM:END -->"
        );
        assert_eq!(gm_fingerprint(&gm_block_body(&installed)), BLOCK_0_3_20_FINGERPRINT);
        assert!(!gm_block_edited(&installed), "an unedited 0.3.20 block is replaced");
        assert!(gm_block_edited(&installed.replace("FIRST", "first")), "an edited one is kept");
        assert_ne!(gm_block_body(&installed), gm_block_body(&gm_block()), "the current text differs from 0.3.20");
    }

    /// Auto-setup rewrites installed blocks only when `SETUP_VERSION` goes up (or the hooks
    /// change): a new block text without a bump would reach nobody who upgrades. When this fails,
    /// bump `SETUP_VERSION` (with its line in the history above it), then record the new pair.
    #[test]
    fn a_new_block_text_comes_with_a_setup_version_bump() {
        let current = (graphmind_config::SETUP_VERSION, gm_fingerprint(&gm_block_body(&gm_block())));
        assert_eq!(current, (11, "0d1c951c3efea599".to_string()), "the block changed: bump SETUP_VERSION");
    }

    /// The block routes code exploration to the MCP tools, not the `/gm` skill, and keeps
    /// priority for the few facts every session needs.
    #[test]
    fn the_block_routes_to_mcp_tools() {
        let block = gm_block();
        for tool in ["gm_search", "gm_fn", "gm_outline", "gm_fn_impact", "gm_diff_impact", "gm_listeners", "gm_deps", "gm_map"] {
            assert!(block.contains(tool), "{tool}");
        }
        assert!(!block.contains("Skill(skill"));
        assert!(!block.contains("MUST"));
        assert!(block.contains("only for the few facts every session needs"));
    }

    /// Every `gm_*` name the block gives is a tool the MCP server defines, so a renamed or removed
    /// tool can't leave agents calling something that doesn't exist.
    #[test]
    fn every_tool_the_block_names_exists() {
        const SERVER: &str = include_str!("../../../../graphmind-mcp/src/server.rs");
        let block = gm_block();
        let mut named = 0;
        for (i, _) in block.match_indices("`gm_") {
            let name: String = block[i + 1..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            assert!(SERVER.contains(&format!("make_tool(\"{name}\"")), "the block names {name}, which the MCP server doesn't define");
            named += 1;
        }
        assert!(named >= 15, "{named} tools named");
    }

    /// The block stays short: it is read at the start of every session in every project.
    #[test]
    fn the_block_stays_short() {
        let words = GM_INSTRUCTIONS.split_whitespace().count();
        assert!(words <= 550, "{words} words");
    }
}
