//! Compact text answers for the graph tools that used to return raw JSON embedding source:
//! name, kind, `file:line` and signature per symbol, source only on request, bounded size.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use graphmind_db::queries::{LanguageCount, Stats, SymbolRow, SymbolWithEdge};
use graphmind_memory::cross_links::CrossLink;
use graphmind_memory::store::MemoryEntry;
use serde::Serialize;

use crate::formatting::{
    cap_text, one_line, push_source, symbol_line, CONTEXT_MAX_BYTES, MAX_TEXT_BYTES, SIGNATURE_CHARS,
};
use graphmind_db::paths::is_test_or_doc;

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

/// `gm_impact`: the files that transitively depend on `file`, by path so a cut list is stable.
pub(crate) fn impact(file: &str, depth: usize, impacted: &[String], limit: usize) -> String {
    let mut impacted = impacted.to_vec();
    impacted.sort();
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
        lines.extend(more_note(symbols.len().saturating_sub(limit), "matches"));
        lines.push(String::new());
    }
    cap_text(lines.join("\n").trim_end(), MAX_TEXT_BYTES)
}

fn enum_name<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

/// Characters of a memory entry shown by `gm_context`; `gm_memory_search` has the rest.
const MEMORY_PREVIEW_CHARS: usize = 240;
const CONTEXT_MAX_LINKS: usize = 15;

/// What `gm_context` knows about the project's graph.
pub(crate) enum GraphState<'a> {
    Missing,
    Unreadable,
    Ready(&'a Stats, &'a [LanguageCount]),
}

/// `gm_context`: session bootstrap, bounded by [`CONTEXT_MAX_BYTES`]. The update notice comes
/// right after the header so the cut never drops it.
pub(crate) fn context(
    slug: &str,
    path: &str,
    graph: GraphState<'_>,
    memory: &[MemoryEntry],
    links: &[CrossLink],
    update_notice: Option<&str>,
) -> String {
    let mut lines = vec![format!(">> context [{slug}]\n  Path: {path}")];
    lines.extend(update_notice.map(|n| format!("  {n}")));
    match graph {
        GraphState::Ready(stats, langs) => {
            lines.push(format!("  Graph: {} symbols, {} edges, {} files", stats.symbols, stats.edges, stats.files));
            let langs: Vec<String> = langs.iter().map(|l| format!("{} ({})", l.language, l.count)).collect();
            lines.push(format!("  Languages: {}", langs.join(", ")));
        }
        GraphState::Missing => lines.push("  Graph: none (run `graphmind build`)".to_string()),
        GraphState::Unreadable => lines.push("  Graph: unreadable (the database failed to open)".to_string()),
    }
    if !memory.is_empty() {
        lines.push(format!("\nRecent memory ({}):", memory.len()));
        for m in memory {
            let id: String = m.id.chars().take(8).collect();
            let star = if m.is_priority() { "★ " } else { "" };
            let tags = if m.tags.is_empty() { String::new() } else { format!(" #{}", m.tags.join(" #")) };
            lines.push(format!(
                "  {star}{id} [{}] {}{tags}",
                enum_name(&m.entry_type),
                one_line(&m.content, MEMORY_PREVIEW_CHARS)
            ));
        }
    }
    if !links.is_empty() {
        lines.push(format!("\nCross links ({}):", links.len()));
        for l in links.iter().take(CONTEXT_MAX_LINKS) {
            lines.push(format!("  {} -> {} [{}] {}", l.from, l.to, enum_name(&l.link_type), one_line(&l.reason, SIGNATURE_CHARS)));
        }
        lines.extend(more_note(links.len().saturating_sub(CONTEXT_MAX_LINKS), "links (gm_cross_links)"));
    }
    cap_text(&lines.join("\n"), CONTEXT_MAX_BYTES)
}

/// Strongly connected components of size > 1 (Kosaraju, iterative), each sorted, biggest first.
fn cycle_groups(edges: &BTreeSet<(&str, &str)>) -> Vec<Vec<String>> {
    let mut out: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut back: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (a, b) in edges {
        out.entry(a).or_default().push(b);
        back.entry(b).or_default().push(a);
        out.entry(b).or_default();
        back.entry(a).or_default();
    }
    // First pass: finishing order on the graph.
    let mut order: Vec<&str> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for &start in out.keys() {
        if !seen.insert(start) {
            continue;
        }
        let mut stack = vec![(start, 0usize)];
        while let Some((node, i)) = stack.pop() {
            if let Some(&next) = out[node].get(i) {
                stack.push((node, i + 1));
                if seen.insert(next) {
                    stack.push((next, 0));
                }
            } else {
                order.push(node);
            }
        }
    }
    // Second pass: components on the reversed graph, latest finisher first.
    let mut assigned: HashSet<&str> = HashSet::new();
    let mut groups: Vec<Vec<String>> = Vec::new();
    for &root in order.iter().rev() {
        if !assigned.insert(root) {
            continue;
        }
        let (mut group, mut stack) = (vec![root], vec![root]);
        while let Some(node) = stack.pop() {
            for &prev in &back[node] {
                if assigned.insert(prev) {
                    group.push(prev);
                    stack.push(prev);
                }
            }
        }
        if group.len() > 1 {
            group.sort_unstable();
            groups.push(group.into_iter().map(str::to_owned).collect());
        }
    }
    groups.sort_by(|x, y| y.len().cmp(&x.len()).then_with(|| x.cmp(y)));
    groups
}

/// The shortest cycle through the first file of `group`, as `a -> b -> ... -> a`.
fn example_cycle(group: &[String], edges: &BTreeSet<(&str, &str)>) -> String {
    let members: HashSet<&str> = group.iter().map(String::as_str).collect();
    let start = group[0].as_str();
    let mut parent: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue = VecDeque::from([start]);
    while let Some(node) = queue.pop_front() {
        for (_, next) in edges.range((node, "")..).take_while(|(from, _)| *from == node) {
            if !members.contains(next) {
                continue;
            }
            if *next == start {
                let mut path = vec![start, node];
                let mut at = node;
                while at != start {
                    at = parent[at];
                    path.push(at);
                }
                path.reverse();
                path.dedup();
                return path.join(" -> ");
            }
            if !parent.contains_key(next) {
                parent.insert(next, node);
                queue.push_back(next);
            }
        }
    }
    group.join(" -> ")
}

/// `gm_cycles`: groups of files that depend on each other, with one concrete cycle each. Tests
/// and docs are left out unless asked. `edges` are (importing file, imported file) pairs.
pub(crate) fn cycles(edges: &[(String, String)], include_tests: bool, limit: usize) -> String {
    let edges: BTreeSet<(&str, &str)> = edges
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .filter(|(a, b)| a != b && (include_tests || !(is_test_or_doc(a) || is_test_or_doc(b))))
        .collect();
    let groups = cycle_groups(&edges);
    let scope = if include_tests { "" } else { " (tests and docs excluded; include_tests=true adds them)" };
    if groups.is_empty() {
        return format!(">> no dependency cycles{scope}");
    }
    let mut lines = vec![format!(">> {} dependency cycle groups{scope}", groups.len())];
    for (i, group) in groups.iter().take(limit).enumerate() {
        lines.push(format!("\nGroup {}: {} files", i + 1, group.len()));
        lines.push(format!("  files: {}", group.join(", ")));
        lines.push(format!("  e.g. {}", example_cycle(group, &edges)));
    }
    lines.extend(more_note(groups.len().saturating_sub(limit), "groups"));
    cap_text(&lines.join("\n"), MAX_TEXT_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn cycles_find_loops_of_any_length_and_group_them() {
        let e = edges(&[
            ("src/a.ts", "src/b.ts"),
            ("src/b.ts", "src/c.ts"),
            ("src/c.ts", "src/a.ts"),
            ("src/x.ts", "src/y.ts"),
            ("src/y.ts", "src/x.ts"),
            ("src/a.ts", "src/z.ts"),
            ("src/a.ts", "tests/a.test.ts"),
            ("tests/a.test.ts", "src/a.ts"),
            ("README.md", "docs/guide.md"),
            ("docs/guide.md", "README.md"),
        ]);
        let expected = "\
>> 2 dependency cycle groups (tests and docs excluded; include_tests=true adds them)

Group 1: 3 files
  files: src/a.ts, src/b.ts, src/c.ts
  e.g. src/a.ts -> src/b.ts -> src/c.ts -> src/a.ts

Group 2: 2 files
  files: src/x.ts, src/y.ts
  e.g. src/x.ts -> src/y.ts -> src/x.ts";
        assert_eq!(cycles(&e, false, 20), expected);

        let all = cycles(&e, true, 20);
        assert!(all.starts_with(">> 3 dependency cycle groups\n"), "{all}");
        assert!(all.contains("tests/a.test.ts") && all.contains("README.md"), "{all}");
    }

    #[test]
    fn cycles_limit_caps_groups() {
        let pairs: Vec<(String, String)> = (0..5)
            .flat_map(|i| {
                let (a, b) = (format!("src/f{i}a.rs"), format!("src/f{i}b.rs"));
                [(a.clone(), b.clone()), (b, a)]
            })
            .collect();
        let out = cycles(&pairs, false, 2);
        assert!(out.contains("+3 more groups"), "{out}");
        assert_eq!(out.matches("\nGroup ").count(), 2, "{out}");
    }

    #[test]
    fn no_cycles_says_so() {
        assert_eq!(
            cycles(&edges(&[("a.rs", "b.rs")]), false, 20),
            ">> no dependency cycles (tests and docs excluded; include_tests=true adds them)"
        );
    }

    #[test]
    fn impact_is_sorted_then_capped_with_a_footer() {
        let files: Vec<String> = [7, 2, 9, 0, 5, 1, 8, 3, 6, 4].iter().map(|i| format!("src/f{i}.rs")).collect();
        let out = impact("src/lib.rs", 5, &files, 3);
        assert_eq!(
            out,
            ">> impact src/lib.rs (depth 5): 10 files\n\n  src/f0.rs\n  src/f1.rs\n  src/f2.rs\n  … +7 more files (raise limit)"
        );
    }
}
