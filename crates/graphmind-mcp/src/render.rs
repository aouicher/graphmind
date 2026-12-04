//! Compact text answers for the graph tools that used to return raw JSON embedding source:
//! name, kind, `file:line` and signature per symbol, source only on request, bounded size.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use graphmind_db::queries::{CyclePair, LanguageCount, Stats, SymbolRow, SymbolWithEdge};
use graphmind_memory::cross_links::CrossLink;
use graphmind_memory::store::MemoryEntry;
use serde::Serialize;

use crate::formatting::{cap_text, one_line, MAX_TEXT_BYTES};

/// Source lines shown per symbol when `include_content` is set.
const MAX_SOURCE_LINES: usize = 40;

fn symbol_line(name: &str, kind: &str, file: &str, line: i64, signature: Option<&str>) -> String {
    let sig = one_line(signature.unwrap_or(""), 120);
    if sig.is_empty() {
        format!("  {name} [{kind}] {file}:{line}")
    } else {
        format!("  {name} [{kind}] {file}:{line}\n    ({sig})")
    }
}

fn push_source(lines: &mut Vec<String>, content: Option<&str>) {
    let Some(content) = content.filter(|c| !c.is_empty()) else { return };
    let all: Vec<&str> = content.lines().collect();
    let shown = all[..all.len().min(MAX_SOURCE_LINES)].join("\n");
    let more = if all.len() > MAX_SOURCE_LINES {
        format!("\n// ... ({} lines total)", all.len())
    } else {
        String::new()
    };
    lines.push(format!("```\n{shown}{more}\n```"));
}

fn more_note(hidden: usize, what: &str) -> Option<String> {
    (hidden > 0).then(|| format!("  … +{hidden} more {what} (raise limit)"))
}

/// `gm_fn_impact`: the callers of a symbol, one line each, and the files they sit in.
pub(crate) fn fn_impact(symbol: &str, callers: &[SymbolWithEdge], limit: usize, include_content: bool) -> String {
    let mut seen = HashSet::new();
    let unique: Vec<&SymbolWithEdge> = callers
        .iter()
        .filter(|c| seen.insert((c.name.as_str(), c.file.as_str(), c.line_start)))
        .collect();
    let files: BTreeSet<&str> = unique.iter().map(|c| c.file.as_str()).collect();
    let mut lines = vec![format!(">> fn_impact {symbol}: {} callers in {} files\n", unique.len(), files.len())];
    for c in unique.iter().take(limit) {
        lines.push(symbol_line(&c.name, &c.kind, &c.file, c.line_start, c.signature.as_deref()));
        if include_content {
            push_source(&mut lines, c.content.as_deref());
        }
    }
    lines.extend(more_note(unique.len().saturating_sub(limit), "callers"));
    if !files.is_empty() {
        lines.push(format!("\nAffected files ({}):", files.len()));
        lines.extend(files.iter().take(limit).map(|f| format!("  {f}")));
        lines.extend(more_note(files.len().saturating_sub(limit), "files"));
    }
    cap_text(&lines.join("\n"), MAX_TEXT_BYTES)
}

/// `gm_impact`: the files that transitively depend on `file`.
pub(crate) fn impact(file: &str, depth: usize, impacted: &[String], limit: usize) -> String {
    let mut lines = vec![format!(">> impact {file} (depth {depth}): {} files\n", impacted.len())];
    lines.extend(impacted.iter().take(limit).map(|f| format!("  {f}")));
    lines.extend(more_note(impacted.len().saturating_sub(limit), "files"));
    cap_text(&lines.join("\n"), MAX_TEXT_BYTES)
}

/// `gm_cross_query`: per project, the symbols named `symbol`, `limit` at most each.
pub(crate) fn cross_query(
    symbol: &str,
    results: &[(String, Vec<SymbolRow>)],
    projects_searched: usize,
    limit: usize,
    include_content: bool,
) -> String {
    let mut lines = vec![format!(
        ">> cross query {symbol}: {} of {projects_searched} projects match\n",
        results.len()
    )];
    for (project, symbols) in results {
        lines.push(format!("# {project} ({} matches)", symbols.len()));
        for s in symbols.iter().take(limit) {
            lines.push(symbol_line(&s.name, &s.kind, &s.file, s.line_start, s.signature.as_deref()));
            if include_content {
                push_source(&mut lines, s.content.as_deref());
            }
        }
        lines.extend(more_note(symbols.len().saturating_sub(limit), "matches (narrow with gm_fn project= and file=)"));
        lines.push(String::new());
    }
    cap_text(lines.join("\n").trim_end(), MAX_TEXT_BYTES)
}

fn enum_name<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

/// Characters of a memory entry shown by `gm_context`; `gm_memory_search` has the rest.
const MEMORY_PREVIEW_CHARS: usize = 240;
const CONTEXT_MAX_BYTES: usize = 8_000;
const CONTEXT_MAX_LINKS: usize = 15;

/// `gm_context`: session bootstrap, bounded by [`CONTEXT_MAX_BYTES`].
pub(crate) fn context(
    slug: &str,
    path: &str,
    graph: Option<(&Stats, &[LanguageCount])>,
    memory: &[MemoryEntry],
    links: &[CrossLink],
    update_notice: Option<&str>,
) -> String {
    let mut lines = vec![format!(">> context [{slug}]\n  Path: {path}")];
    match graph {
        Some((stats, langs)) => {
            lines.push(format!("  Graph: {} symbols, {} edges, {} files", stats.symbols, stats.edges, stats.files));
            let langs: Vec<String> = langs.iter().map(|l| format!("{} ({})", l.language, l.count)).collect();
            lines.push(format!("  Languages: {}", langs.join(", ")));
        }
        None => lines.push("  Graph: none (run `graphmind build`)".to_string()),
    }
    if !memory.is_empty() {
        lines.push(format!("\nRecent memory ({}):", memory.len()));
        for m in memory {
            let id: String = m.id.chars().take(8).collect();
            lines.push(format!("  {id} [{}] {}", enum_name(&m.entry_type), one_line(&m.content, MEMORY_PREVIEW_CHARS)));
        }
    }
    if !links.is_empty() {
        lines.push(format!("\nCross links ({}):", links.len()));
        for l in links.iter().take(CONTEXT_MAX_LINKS) {
            lines.push(format!("  {} -> {} [{}] {}", l.from, l.to, enum_name(&l.link_type), one_line(&l.reason, 120)));
        }
        lines.extend(more_note(links.len().saturating_sub(CONTEXT_MAX_LINKS), "links (gm_cross_links)"));
    }
    if let Some(notice) = update_notice {
        lines.push(format!("\n{notice}"));
    }
    cap_text(&lines.join("\n"), CONTEXT_MAX_BYTES)
}

fn is_test_or_doc(path: &str) -> bool {
    let lower = path.to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let doc_ext = [".md", ".mdx", ".txt", ".rst", ".adoc"].iter().any(|e| name.ends_with(e));
    let test_dir = lower
        .split('/')
        .any(|seg| matches!(seg, "tests" | "test" | "__tests__" | "spec" | "specs" | "__mocks__"));
    let test_name = name.starts_with("test_")
        || [".test.", ".spec.", "_test.", "_spec."].iter().any(|m| name.contains(m));
    doc_ext || test_dir || test_name
}

fn find(parent: &mut BTreeMap<String, String>, x: &str) -> String {
    let p = parent.get(x).cloned().unwrap_or_else(|| x.to_string());
    if p == x {
        return p;
    }
    let root = find(parent, &p);
    parent.insert(x.to_string(), root.clone());
    root
}

/// `gm_cycles`: mutual file pairs grouped into cycles, tests and docs left out unless asked.
pub(crate) fn cycles(pairs: &[CyclePair], include_tests: bool, limit: usize) -> String {
    let mut edges: BTreeSet<(&str, &str)> = BTreeSet::new();
    for p in pairs {
        let (a, b) = (p.from_file.as_str(), p.to_file.as_str());
        if a == b || (!include_tests && (is_test_or_doc(a) || is_test_or_doc(b))) {
            continue;
        }
        edges.insert(if a < b { (a, b) } else { (b, a) });
    }
    let mut parent: BTreeMap<String, String> = BTreeMap::new();
    for (a, b) in &edges {
        let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
        parent.insert(ra, rb);
    }
    let mut groups: BTreeMap<String, Vec<(&str, &str)>> = BTreeMap::new();
    for (a, b) in &edges {
        groups.entry(find(&mut parent, a)).or_default().push((a, b));
    }
    // Biggest groups first: they are the tangles worth looking at.
    let mut groups: Vec<Vec<(&str, &str)>> = groups.into_values().collect();
    groups.sort_by(|x, y| y.len().cmp(&x.len()).then_with(|| x[0].cmp(&y[0])));

    let scope = if include_tests { "" } else { " (tests and docs excluded; include_tests=true adds them)" };
    if groups.is_empty() {
        return format!(">> no import cycles{scope}");
    }
    let mut lines = vec![format!(">> {} import cycles in {} groups{scope}\n", edges.len(), groups.len())];
    for group in groups.iter().take(limit) {
        let files: BTreeSet<&str> = group.iter().flat_map(|(a, b)| [*a, *b]).collect();
        if group.len() > 1 {
            lines.push(format!("Tangle of {} files:", files.len()));
        }
        lines.extend(group.iter().map(|(a, b)| format!("  {a} -> {b} -> {a}")));
    }
    lines.extend(more_note(groups.len().saturating_sub(limit), "groups"));
    cap_text(&lines.join("\n"), MAX_TEXT_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(a: &str, b: &str) -> CyclePair {
        CyclePair { from_file: a.into(), to_file: b.into() }
    }

    #[test]
    fn cycles_group_mutual_pairs_and_drop_tests_and_docs() {
        let pairs = [
            pair("src/a.ts", "src/b.ts"),
            pair("src/b.ts", "src/a.ts"),
            pair("src/b.ts", "src/c.ts"),
            pair("src/c.ts", "src/b.ts"),
            pair("src/x.ts", "src/y.ts"),
            pair("src/y.ts", "src/x.ts"),
            pair("src/a.ts", "tests/a.test.ts"),
            pair("tests/a.test.ts", "src/a.ts"),
            pair("README.md", "docs/guide.md"),
            pair("docs/guide.md", "README.md"),
        ];
        let out = cycles(&pairs, false, 20);
        assert!(out.contains("3 import cycles in 2 groups"), "{out}");
        assert!(out.contains("Tangle of 3 files"), "{out}");
        assert!(out.contains("src/a.ts -> src/b.ts -> src/a.ts"), "{out}");
        assert!(out.contains("src/x.ts -> src/y.ts -> src/x.ts"), "{out}");
        assert!(!out.contains("test") || out.contains("tests and docs excluded"), "{out}");
        assert!(!out.contains("README"), "{out}");
        // Each mutual pair is one cycle, not two.
        assert_eq!(out.matches("src/x.ts -> src/y.ts").count(), 1, "{out}");

        let all = cycles(&pairs, true, 20);
        assert!(all.contains("tests/a.test.ts"), "{all}");
        assert!(all.contains("README.md"), "{all}");
    }

    #[test]
    fn cycles_limit_caps_groups() {
        let mut pairs = Vec::new();
        for i in 0..5 {
            pairs.push(pair(&format!("src/f{i}a.rs"), &format!("src/f{i}b.rs")));
            pairs.push(pair(&format!("src/f{i}b.rs"), &format!("src/f{i}a.rs")));
        }
        let out = cycles(&pairs, false, 2);
        assert!(out.contains("+3 more groups"), "{out}");
    }

    #[test]
    fn no_cycles_says_so() {
        assert!(cycles(&[], false, 20).starts_with(">> no import cycles"));
    }

    #[test]
    fn impact_is_capped_with_a_footer() {
        let files: Vec<String> = (0..10).map(|i| format!("src/f{i}.rs")).collect();
        let out = impact("src/lib.rs", 5, &files, 3);
        assert!(out.starts_with(">> impact src/lib.rs (depth 5): 10 files"));
        assert!(out.contains("+7 more files"));
        assert_eq!(out.matches("src/f").count(), 3);
    }
}
