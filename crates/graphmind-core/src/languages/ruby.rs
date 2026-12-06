use crate::extractor::{CallSite, Symbol, SymbolKind};
use crate::resolver::ResolvedImport;
use tree_sitter::Node;

pub fn extract_symbols(root: Node, source: &str) -> Vec<Symbol> {
    crate::extractor::run_collect(root, source, collect_symbols)
}

pub fn extract_call_sites(root: Node, source: &str) -> Vec<CallSite> {
    let mut sites = Vec::new();
    collect_call_sites(root, source, &mut sites, None);
    sites
}

pub fn extract_imports(root: Node, source: &str, file_path: &str) -> Vec<ResolvedImport> {
    let mut imports = Vec::new();
    collect_imports(root, source, file_path, &mut imports);
    imports
}

fn collect_symbols(node: Node, source: &str, symbols: &mut Vec<Symbol>) {
    let name = |field: &str| node.child_by_field_name(field).map(|n| node_text(n, source));
    let found = match node.kind() {
        "method" => name("name").map(|n| (n, SymbolKind::Function, Some(build_ruby_signature(node, source)))),
        "singleton_method" => {
            name("name").map(|n| (format!("self.{n}"), SymbolKind::Function, Some(build_ruby_signature(node, source))))
        }
        "class" => name("name").map(|n| (n, SymbolKind::Class, superclass_signature(node, source))),
        "module" => name("name").map(|n| (n, SymbolKind::Interface, None)),
        // `TAG = ...` in a class, a module, a block or the file: Ruby forbids it inside a method.
        "assignment" => node
            .child_by_field_name("left")
            .filter(|l| l.kind() == "constant")
            .map(|l| (node_text(l, source), SymbolKind::Constant, None)),
        _ => None,
    };
    if let Some((name, kind, signature)) = found {
        symbols.push(Symbol {
            name,
            kind,
            line_start: node.start_position().row as u32 + 1,
            line_end: end_row(node) as u32 + 1,
            signature,
            doc: extract_ruby_comment(node, source),
        });
    }

    for i in 0..node.named_child_count() {
        if let Some(child) = node.named_child(i) {
            collect_symbols(child, source, symbols);
        }
    }
}

fn collect_call_sites(
    node: Node,
    source: &str,
    sites: &mut Vec<CallSite>,
    current_fn: Option<&str>,
) {
    let fn_name = match node.kind() {
        "method" | "singleton_method" => node.child_by_field_name("name").map(|n| node_text(n, source)),
        _ => None,
    };
    let active_fn = fn_name.as_deref().or(current_fn);

    if node.kind() == "call" {
        if let Some(method_node) = node.child_by_field_name("method") {
            let callee = node_text(method_node, source);
            let receiver = node.child_by_field_name("receiver")
                .map(|r| crate::extractor::extract_receiver_name(r, source));
            let kind = crate::extractor::classify_call_kind(&callee).to_string();
            if let Some(caller) = active_fn {
                sites.push(CallSite {
                    caller: caller.to_string(),
                    callee,
                    receiver,
                    line: node.start_position().row as u32 + 1,
                    kind,
                });
            }
        }
    }

    for i in 0..node.named_child_count() {
        if let Some(child) = node.named_child(i) {
            collect_call_sites(child, source, sites, active_fn);
        }
    }
}

fn collect_imports(node: Node, source: &str, file_path: &str, imports: &mut Vec<ResolvedImport>) {
    // require "foo" / require_relative "foo"
    if node.kind() == "call" {
        if let Some(method) = node.child_by_field_name("method") {
            let method_name = node_text(method, source);
            if method_name == "require" || method_name == "require_relative" {
                if let Some(args) = node.child_by_field_name("arguments") {
                    if let Some(arg) = args.named_child(0) {
                        let raw = node_text(arg, source);
                        let module = raw.trim_matches('"').trim_matches('\'').to_string();
                        imports.push(ResolvedImport {
                            source: module.clone(),
                            specifiers: vec![module],
                            line: node.start_position().row as u32 + 1,
                            is_default: true,
                            from_file: file_path.to_string(),
                        });
                    }
                }
            }
        }
    }

    for i in 0..node.named_child_count() {
        if let Some(child) = node.named_child(i) {
            collect_imports(child, source, file_path, imports);
        }
    }
}

fn build_ruby_signature(node: Node, source: &str) -> String {
    if let Some(params) = node.child_by_field_name("parameters") {
        node_text(params, source)
    } else {
        String::new()
    }
}

fn superclass_signature(node: Node, source: &str) -> Option<String> {
    node.child_by_field_name("superclass")
        .map(|s| format!("< {}", node_text(s, source)))
}

/// The last row of `node`, past the body of a heredoc it opens (`SQL = <<~SQL`), which tree-sitter
/// places after the statement.
fn end_row(node: Node) -> usize {
    match node.next_named_sibling().filter(|n| n.kind() == "heredoc_body") {
        Some(body) => body.end_position().row,
        None => node.end_position().row,
    }
}

fn extract_ruby_comment(node: Node, source: &str) -> Option<String> {
    let prev = node.prev_sibling().or_else(|| first_statement_comment(node))?;
    if prev.kind() == "comment" {
        let text = node_text(prev, source);
        if text.starts_with('#') {
            return Some(text);
        }
    }
    None
}

/// The comment above the first statement of a body (class, module, block), which tree-sitter places
/// before the body; none for one ending the line that opens it (`class Wallet # rubocop:disable ...`).
fn first_statement_comment(node: Node) -> Option<Node> {
    let body = node.parent().filter(|p| p.kind() == "body_statement")?;
    let comment = body.prev_sibling()?;
    (comment.start_position().row != body.parent()?.start_position().row).then_some(comment)
}

fn node_text(node: Node, source: &str) -> String {
    source[node.start_byte()..node.end_byte()].to_string()
}
