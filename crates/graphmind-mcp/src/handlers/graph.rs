use graphmind_db::paths::indexed_project_file;
use graphmind_memory::anchoring::Checkout;
use graphmind_memory::store::MemoryStore;
use std::path::Path;
use graphmind_db::queries::GraphQueries;
use graphmind_db::schema::init_database;
use serde_json::{json, Value};

use super::file_page::{page, PageRequest, MAX_FILE_BYTES};
use crate::formatting::{
    cap_text, err_text, json_text, text_content, usize_arg, LIMIT_CYCLES, LIMIT_EDGES, LIMIT_FN_IMPACT,
    LIMIT_IMPACT, LIMIT_MATCHES, MAX_TEXT_BYTES,
};
use crate::graph_helpers::{
    all_project_slugs, query_symbol_filtered, symbol_query_text, with_graph, MemoryContext, SymbolQueryOptions,
};
use crate::render;

pub(crate) fn handle_query(args: &Value) -> Value {
    handle_symbol_query(args, false)
}

pub(crate) fn handle_fn(args: &Value) -> Value {
    handle_symbol_query(args, true)
}

fn handle_symbol_query(args: &Value, default_include_content: bool) -> Value {
    let symbol = match args.get("symbol").and_then(|v| v.as_str()) {
        Some(s) => s,
        None => return err_text("Missing required parameter: symbol"),
    };
    let has_limit = args.get("limit").is_some();
    let limit = usize_arg(args, "limit", LIMIT_EDGES);
    // `limit` also caps the matching definitions when given; common names match hundreds.
    let max_matches = if has_limit { limit } else { LIMIT_MATCHES };
    let project_slug = args.get("project").and_then(|v| v.as_str());
    let include_content = args
        .get("include_content")
        .and_then(|v| v.as_bool())
        .unwrap_or(default_include_content);
    let format = args.get("format").and_then(|v| v.as_str()).unwrap_or("compact");

    let opts = SymbolQueryOptions {
        file: args.get("file").and_then(|v| v.as_str()),
        kind: args.get("kind").and_then(|v| v.as_str()),
        limit,
        offset: args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
        include_content,
        format,
        max_matches,
        memory: None,
    };

    if project_slug != Some("*") {
        return with_graph(args, |gq, proj| {
            let key = graphmind_config::Registry::memory_key(&proj.slug);
            let entries = MemoryStore::new(&graphmind_config::paths::memory_dir()).list_project(&key);
            let checkout = Checkout::open(Path::new(&proj.path), &graphmind_config::paths::graph_db_path(&proj.slug));
            let memory = MemoryContext { entries: &entries, key: &key, checkout: &checkout };
            query_symbol_filtered(gq, &proj.slug, symbol, &SymbolQueryOptions { memory: Some(memory), ..opts })
        });
    }

    // Every project, as compact text whatever `format` says (several JSON documents would not
    // parse), under one size cap.
    let mut answers: Vec<String> = Vec::new();
    for slug in &all_project_slugs() {
        let db_path = graphmind_config::paths::graph_db_path(slug);
        if !db_path.exists() {
            continue;
        }
        let Ok(conn) = init_database(&db_path.to_string_lossy()) else { continue };
        answers.extend(symbol_query_text(&GraphQueries::new(&conn), slug, symbol, &opts));
    }
    if answers.is_empty() {
        return json_text(&json!({ "symbol": symbol, "message": "Symbol not found in any project." }));
    }
    text_content(&cap_text(&answers.join("\n\n"), MAX_TEXT_BYTES))
}

pub(crate) fn handle_deps(args: &Value) -> Value {
    let file = match args.get("file").and_then(|v| v.as_str()) {
        Some(s) => s,
        None => return err_text("Missing required parameter: file"),
    };
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(30) as usize;
    with_graph(args, |gq, _proj| {
        let deps = gq.file_deps(file);
        let reverse = gq.file_reverse_deps(file);
        let all_symbols = gq.symbols_in_file(file);

        let mut lines = vec![format!(">> deps: {}\n", file)];

        if !deps.is_empty() {
            lines.push(format!("  Imports ({}):", deps.len()));
            for d in deps.iter().take(limit) {
                lines.push(format!("    → {} [{}] ({}x)", d.file, d.kind, d.count));
            }
            if deps.len() > limit {
                lines.push(format!("    ... +{} more", deps.len() - limit));
            }
        }

        if !reverse.is_empty() {
            lines.push(format!("\n  Imported by ({}):", reverse.len()));
            for d in reverse.iter().take(limit) {
                lines.push(format!("    ← {} [{}] ({}x)", d.file, d.kind, d.count));
            }
            if reverse.len() > limit {
                lines.push(format!("    ... +{} more", reverse.len() - limit));
            }
        }

        if !all_symbols.is_empty() {
            lines.push(format!("\n  Symbols ({}):", all_symbols.len()));
            for s in all_symbols.iter().take(limit) {
                let sig = s.signature.as_deref().unwrap_or("");
                let sig_part = if sig.is_empty() {
                    String::new()
                } else {
                    format!("({})", sig)
                };
                lines.push(format!(
                    "    {} {}{} :{}",
                    s.kind, s.name, sig_part, s.line_start
                ));
            }
            if all_symbols.len() > limit {
                lines.push(format!("    ... +{} more", all_symbols.len() - limit));
            }
        }

        text_content(&lines.join("\n"))
    })
}

pub(crate) fn handle_impact(args: &Value) -> Value {
    let file = match args.get("file").and_then(|v| v.as_str()) {
        Some(s) => s,
        None => return err_text("Missing required parameter: file"),
    };
    let depth = args
        .get("depth")
        .and_then(|v| v.as_u64())
        .unwrap_or(5) as usize;
    let limit = usize_arg(args, "limit", LIMIT_IMPACT);
    with_graph(args, |gq, _proj| {
        let impacted = gq.impact(file, depth);
        text_content(&render::impact(file, depth, &impacted, limit))
    })
}

pub(crate) fn handle_file(args: &Value) -> Value {
    let file = match args.get("file").and_then(|v| v.as_str()) {
        Some(s) => s,
        None => return err_text("Missing required parameter: file"),
    };
    let request = match PageRequest::from_args(args) {
        Ok(r) => r,
        Err(e) => return err_text(&e),
    };
    with_graph(args, |gq, proj| {
        let path = match indexed_project_file(std::path::Path::new(&proj.path), file, |p| gq.is_indexed_file(p)) {
            Ok(path) => path,
            Err(e) => {
                // An unindexed path gets a pointer to the tools that report indexed ones.
                let rel = file.strip_prefix("./").unwrap_or(file);
                let hint = if gq.is_indexed_file(rel) { "" } else { " gm_outline and gm_search report indexed paths." };
                return err_text(&format!("{e}{hint}"));
            }
        };
        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) => return err_text(&format!("Cannot read {file}: {e}")),
        };
        let window = match page(&content, &request, MAX_FILE_BYTES) {
            Ok(p) => p,
            Err(e) => return err_text(&format!("{file}: {e}")),
        };
        let note = window.continuation_note().unwrap_or_default();
        text_content(&format!(
            "# {file} [{slug}]\n\n```\n{text}\n```{note}",
            text = window.text,
            slug = proj.slug
        ))
    })
}

pub(crate) fn handle_fn_impact(args: &Value) -> Value {
    let symbol = match args.get("symbol").and_then(|v| v.as_str()) {
        Some(s) => s,
        None => return err_text("Missing required parameter: symbol"),
    };
    let file_filter = args.get("file").and_then(|v| v.as_str());
    let limit = usize_arg(args, "limit", LIMIT_FN_IMPACT);
    let include_content = args.get("include_content").and_then(|v| v.as_bool()).unwrap_or(false);
    with_graph(args, |gq, _proj| {
        let callers = gq.callers_filtered(symbol, file_filter);
        text_content(&render::fn_impact(symbol, &callers, limit, include_content))
    })
}

pub(crate) fn handle_map(args: &Value) -> Value {
    let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(20);
    with_graph(args, |gq, proj| {
        let top = gq.top_connected(limit);
        let mut lines = vec![format!(
            ">> {} top connected files [{}]:\n",
            top.len(),
            proj.slug
        )];
        for entry in &top {
            lines.push(format!("  {} ({} connections)", entry.file, entry.connections));
        }
        text_content(&lines.join("\n"))
    })
}

pub(crate) fn handle_cycles(args: &Value) -> Value {
    let include_tests = args.get("include_tests").and_then(|v| v.as_bool()).unwrap_or(false);
    let limit = usize_arg(args, "limit", LIMIT_CYCLES);
    with_graph(args, |gq, _proj| {
        text_content(&render::cycles(&gq.file_dependency_edges(), include_tests, limit))
    })
}
