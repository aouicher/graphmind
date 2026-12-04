use graphmind_db::queries::GraphQueries;
use graphmind_db::schema::init_database;
use serde_json::{json, Value};

use crate::formatting::{compact_edge_line, compact_symbol_line, err_text, json_text, text_content};
use crate::graph_helpers::{all_project_slugs, compact_edges, explicit_project, resolve_project};
use crate::search_helpers::{fuse_fts_and_semantic, load_embed_engine, FusedResult};

/// Which projects a search covers.
enum Scope {
    /// `project` names one: only that one.
    One(String),
    /// `project="*"`: every registered project.
    All,
    /// No `project`: the project of this server's working directory, then every project when
    /// it has no match. Outside any registered project: every project.
    Current,
}

fn scope(args: &Value) -> Result<Scope, Value> {
    if args.get("project").and_then(Value::as_str) == Some("*") {
        return Ok(Scope::All);
    }
    Ok(match explicit_project(args)? {
        Some(slug) => Scope::One(slug),
        None => Scope::Current,
    })
}

/// Generated code (GraphQL/OpenAPI/protobuf output, bundles): its type names match almost any
/// query and would push the code people wrote out of a limited result list.
pub(crate) fn is_generated(file: &str) -> bool {
    let lower = file.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    name.starts_with("generated.")
        || name.contains(".generated.")
        || name.contains("_generated.")
        || name.ends_with(".pb.go")
        || name.ends_with("_pb2.py")
        || name.ends_with(".min.js")
        || lower.contains("/__generated__/")
        || lower.contains("/generated/")
}

/// Runs `search` on each project in `slugs` and keeps `limit` results in all: each project's
/// own ranking with generated code last, interleaved across projects rank by rank so that
/// one large project can't fill the list.
fn search_projects(slugs: &[String], limit: usize, search: impl Fn(&str) -> Vec<Value>) -> Vec<(String, Vec<Value>)> {
    let mut per_project: Vec<(String, Vec<Value>)> = Vec::new();
    for slug in slugs {
        let mut hits = search(slug);
        if hits.is_empty() {
            continue;
        }
        // Stable: keeps the ranking inside each group.
        hits.sort_by_key(|h| is_generated(h.get("file").and_then(Value::as_str).unwrap_or("")));
        per_project.push((slug.clone(), hits));
    }
    let mut kept: Vec<(String, Vec<Value>)> = per_project.iter().map(|(s, _)| (s.clone(), Vec::new())).collect();
    let mut total = 0;
    let mut rank = 0;
    while total < limit {
        let mut any = false;
        for (i, (_, hits)) in per_project.iter().enumerate() {
            if let Some(h) = hits.get(rank) {
                any = true;
                if total < limit {
                    kept[i].1.push(h.clone());
                    total += 1;
                }
            }
        }
        if !any {
            break;
        }
        rank += 1;
    }
    kept.retain(|(_, hits)| !hits.is_empty());
    kept
}

pub(crate) fn handle_search(args: &Value) -> Value {
    let raw_query = match args.get("query").and_then(|v| v.as_str()) {
        Some(q) => q,
        None => return err_text("Missing required parameter: query"),
    };
    let fts_query = graphmind_db::queries::fts_prefix_query(raw_query);
    if fts_query.is_empty() {
        return err_text("Empty search query after filtering");
    }
    let query = &fts_query;
    let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(20);
    let kind_raw = args.get("kind").and_then(|v| v.as_str());
    let kind_normalized: Option<String> = kind_raw.map(|k| {
        let mut c = k.chars();
        match c.next() {
            Some(first) => first.to_uppercase().to_string() + &c.as_str().to_lowercase(),
            None => String::new(),
        }
    });
    let kind_filter = kind_normalized.as_deref();
    let include_content = args
        .get("include_content")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let format = args
        .get("format")
        .and_then(|v| v.as_str())
        .unwrap_or("compact");
    let scope = match scope(args) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let code_only = args.get("code_only").and_then(|v| v.as_bool()).unwrap_or(false);
    let exclude_languages: &[&str] = if code_only { graphmind_db::builder::DOC_LANGUAGES } else { &[] };

    // Load embedding engine if configured
    let embed_engine = load_embed_engine();

    let search_one = |slug: &str| -> Vec<Value> {
        let db_path = graphmind_config::paths::graph_db_path(slug);
        if !db_path.exists() {
            return Vec::new();
        }
        let db_path_str = db_path.to_string_lossy().to_string();
        let conn = match init_database(&db_path_str) {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        let gq = GraphQueries::new(&conn);
        let fts_results: Vec<_> = gq
            .search_symbols_filtered(query, limit * 3, kind_filter, exclude_languages)
            .into_iter()
            .take(limit as usize)
            .collect();

        // Semantic search via embeddings (if available)
        let merged = if let Some(ref engine) = embed_engine {
            let emb_db_path = graphmind_config::paths::embedding_db_path(slug);
            if emb_db_path.exists() {
                let semantic_results = graphmind_embeddings::search::semantic_search_excluding(
                    &emb_db_path,
                    raw_query,
                    &|text| engine.embed_query(text).ok(),
                    limit as usize,
                    kind_filter,
                    &gq.files_in_languages(exclude_languages),
                );
                fuse_fts_and_semantic(&fts_results, &semantic_results, limit as usize, |file, name| {
                    gq.symbols_in_file(file).into_iter().find(|s| s.name == name)
                })
            } else {
                fts_results
                    .into_iter()
                    .map(|s| FusedResult::from_symbol(s, None))
                    .collect()
            }
        } else {
            fts_results
                .into_iter()
                .map(|s| FusedResult::from_symbol(s, None))
                .collect()
        };

        merged
            .iter()
            .map(|r| {
                let mut entry = json!({
                    "name": r.name,
                    "kind": r.kind,
                    "file": r.file,
                    "line_start": r.line_start,
                    "score": r.score,
                });
                let obj = entry.as_object_mut().unwrap();
                if let Some(ref sig) = r.signature {
                    if !sig.is_empty() {
                        obj.insert("signature".into(), json!(sig));
                    }
                }
                if let Some(ref snippet) = r.snippet {
                    if !snippet.is_empty() {
                        obj.insert("snippet".into(), json!(snippet));
                    }
                }
                if include_content {
                    if let Some(ref content) = r.content {
                        obj.insert("content".into(), json!(content));
                    }
                }
                entry
            })
            .collect()
    };

    let limit_total = limit.max(1) as usize;
    let mut note = String::new();
    let found = match scope {
        Scope::One(slug) => search_projects(&[slug], limit_total, search_one),
        Scope::All => search_projects(&all_project_slugs(), limit_total, search_one),
        Scope::Current => match resolve_project(None) {
            Ok(current) => {
                let here = search_projects(std::slice::from_ref(&current.slug), limit_total, search_one);
                if here.is_empty() {
                    let others: Vec<String> = all_project_slugs().into_iter().filter(|s| *s != current.slug).collect();
                    let there = search_projects(&others, limit_total, search_one);
                    if !there.is_empty() {
                        note = format!("(no match in {}: results from other registered projects)\n", current.slug);
                    }
                    there
                } else {
                    here
                }
            }
            Err(_) => search_projects(&all_project_slugs(), limit_total, search_one),
        },
    };
    let several_projects = found.len() > 1 || !note.is_empty();
    let all_results: Vec<Value> = found
        .into_iter()
        .map(|(slug, symbols)| json!({ "project": slug, "symbols": symbols }))
        .collect();

    let total_count: usize = all_results
        .iter()
        .map(|r| {
            r.get("symbols")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0)
        })
        .sum();

    // Auto-expand: if exactly 1 result, add callers/callees (like gm_fn)
    if total_count == 1 {
        if let Some(first_project) = all_results.first() {
            let slug = first_project
                .get("project")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if let Some(symbols) = first_project.get("symbols").and_then(|v| v.as_array()) {
                if let Some(sym) = symbols.first() {
                    let sym_name = sym.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let sym_file = sym.get("file").and_then(|v| v.as_str());
                    if !sym_name.is_empty() {
                        let db_path = graphmind_config::paths::graph_db_path(slug);
                        if let Ok(conn) = init_database(&db_path.to_string_lossy()) {
                            let gq = GraphQueries::new(&conn);
                            let callers = gq.callers_filtered(sym_name, sym_file);
                            let callees = gq.callees_filtered(sym_name, sym_file);
                            let compact_callers = compact_edges(&gq, &callers);
                            let compact_callees = compact_edges(&gq, &callees);

                            if format == "compact" {
                                let mut lines = vec![format!(
                                    ">> 1 result for \"{}\" (auto-expanded):\n{}",
                                    raw_query, note
                                )];
                                lines.push(compact_symbol_line(sym));
                                if !compact_callers.is_empty() {
                                    lines.push(format!(
                                        "\n  Callers ({}):",
                                        compact_callers.len()
                                    ));
                                    for c in compact_callers.iter().take(10) {
                                        lines.push(format!("    ← {}", compact_edge_line(c)));
                                    }
                                    if compact_callers.len() > 10 {
                                        lines.push(format!(
                                            "    ... and {} more",
                                            compact_callers.len() - 10
                                        ));
                                    }
                                }
                                if !compact_callees.is_empty() {
                                    lines.push(format!(
                                        "\n  Callees ({}):",
                                        compact_callees.len()
                                    ));
                                    for c in compact_callees.iter().take(10) {
                                        lines.push(format!("    → {}", compact_edge_line(c)));
                                    }
                                    if compact_callees.len() > 10 {
                                        lines.push(format!(
                                            "    ... and {} more",
                                            compact_callees.len() - 10
                                        ));
                                    }
                                }
                                return text_content(&lines.join("\n"));
                            } else {
                                let mut result = all_results.into_iter().next().unwrap();
                                let obj = result.as_object_mut().unwrap();
                                obj.insert(
                                    "callers".into(),
                                    json!(compact_callers.iter().take(15).collect::<Vec<_>>()),
                                );
                                obj.insert(
                                    "callees".into(),
                                    json!(compact_callees.iter().take(15).collect::<Vec<_>>()),
                                );
                                return json_text(&json!({
                                    "query": raw_query,
                                    "auto_expanded": true,
                                    "results": [result],
                                }));
                            }
                        }
                    }
                }
            }
        }
    }

    if format == "compact" {
        let mut lines = vec![format!(
            ">> {} result(s) for \"{}\":\n{}",
            total_count, raw_query, note
        )];
        for r in &all_results {
            if several_projects {
                lines.push(format!("[{}]", r.get("project").and_then(|v| v.as_str()).unwrap_or("?")));
            }
            if let Some(symbols) = r.get("symbols").and_then(|v| v.as_array()) {
                for s in symbols {
                    lines.push(compact_symbol_line(s));
                }
            }
        }
        if total_count >= limit_total {
            lines.push(format!(
                "\n(first {} matches — narrow with file=, kind= or a more specific query; limit= for more)",
                total_count
            ));
        } else if total_count > 1 {
            lines.push(format!(
                "\n({} matches — specify file= to narrow)",
                total_count
            ));
        }
        text_content(&lines.join("\n"))
    } else {
        json_text(&json!({
            "query": raw_query,
            "results": all_results,
        }))
    }
}

pub(crate) fn handle_listeners(args: &Value) -> Value {
    let event = match args.get("event").and_then(|v| v.as_str()) {
        Some(e) => e,
        None => return err_text("Missing required parameter: event"),
    };
    let scope = match scope(args) {
        Ok(s) => s,
        Err(e) => return e,
    };
    // Without `project`: this server's project, then every project if it has no listener.
    let current = match scope {
        Scope::Current => resolve_project(None).ok().map(|p| p.slug),
        _ => None,
    };
    let slugs = match scope {
        Scope::One(slug) => vec![slug],
        Scope::All => all_project_slugs(),
        Scope::Current => match &current {
            Some(slug) => vec![slug.clone()],
            None => all_project_slugs(),
        },
    };
    let all_results = listeners_in(&slugs, event);
    let all_results = match (&current, all_results.is_empty()) {
        (Some(here), true) => {
            let others: Vec<String> = all_project_slugs().into_iter().filter(|s| s != here).collect();
            listeners_in(&others, event)
        }
        _ => all_results,
    };
    format_listeners(event, &all_results)
}

fn listeners_in(slugs: &[String], event: &str) -> Vec<Value> {
    let mut all_results: Vec<Value> = Vec::new();

    for slug in slugs {
        let db_path = graphmind_config::paths::graph_db_path(slug);
        if !db_path.exists() {
            continue;
        }
        let db_path_str = db_path.to_string_lossy().to_string();
        let conn = match init_database(&db_path_str) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let gq = GraphQueries::new(&conn);
        let listeners = gq.find_listeners(event);
        if !listeners.is_empty() {
            let compact: Vec<Value> = listeners
                .iter()
                .map(|s| {
                    let qualified = gq.resolve_qualified_name(s);
                    let snippet = s
                        .content
                        .as_deref()
                        .map(|c| c.lines().take(3).collect::<Vec<_>>().join("\n"));
                    let mut entry = json!({
                        "name": s.name,
                        "qualified_name": qualified,
                        "kind": s.kind,
                        "file": s.file,
                        "line_start": s.line_start,
                    });
                    let obj = entry.as_object_mut().unwrap();
                    if let Some(ref sig) = s.signature {
                        if !sig.is_empty() {
                            obj.insert("signature".into(), json!(sig));
                        }
                    }
                    if let Some(ref snip) = snippet {
                        if !snip.is_empty() {
                            obj.insert("snippet".into(), json!(snip));
                        }
                    }
                    entry
                })
                .collect();
            all_results.push(json!({
                "project": slug,
                "listeners": compact
            }));
        }
    }

    all_results
}

fn format_listeners(event: &str, all_results: &[Value]) -> Value {
    let mut lines = vec![format!(">> Listeners for \"{}\":\n", event)];
    for r in all_results {
        let proj = r.get("project").and_then(|v| v.as_str()).unwrap_or("?");
        if let Some(listeners) = r.get("listeners").and_then(|v| v.as_array()) {
            for l in listeners {
                let name = l.get("name").and_then(|v| v.as_str()).unwrap_or("?");
                let kind = l.get("kind").and_then(|v| v.as_str()).unwrap_or("?");
                let file = l.get("file").and_then(|v| v.as_str()).unwrap_or("?");
                let line = l.get("line_start").and_then(|v| v.as_i64()).unwrap_or(0);
                let sig = l.get("signature").and_then(|v| v.as_str()).unwrap_or("");
                if sig.is_empty() {
                    lines.push(format!("  {name} [{kind}] {file}:{line} ({proj})"));
                } else {
                    lines.push(format!(
                        "  {name} [{kind}] {file}:{line} ({proj})\n    ({sig})"
                    ));
                }
            }
        }
    }
    if lines.len() == 1 {
        lines.push("  (none found)".to_string());
    }
    text_content(&lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_files() {
        for f in ["src/graphql/generated.ts", "app/__generated__/types.ts", "api/user.pb.go", "x/user_pb2.py", "schema.generated.ts", "lib/generated/client.rb", "dist/app.min.js"] {
            assert!(is_generated(f), "{f}");
        }
        for f in ["src/services/funding.ts", "app/models/generator.rb", "src/generate_report.py"] {
            assert!(!is_generated(f), "{f}");
        }
    }

    /// The limit covers the whole answer, projects take turns rank by rank, and generated code
    /// comes after the rest inside each project.
    #[test]
    fn search_projects_interleaves_and_limits() {
        let hit = |file: &str| json!({ "file": file });
        let found = search_projects(&["a".into(), "b".into(), "c".into()], 4, |slug| match slug {
            "a" => vec![hit("a/generated.ts"), hit("a/one.ts"), hit("a/two.ts")],
            "b" => vec![hit("b/one.ts")],
            _ => vec![],
        });
        let files: Vec<(String, Vec<&str>)> = found
            .iter()
            .map(|(s, hits)| (s.clone(), hits.iter().map(|h| h["file"].as_str().unwrap()).collect()))
            .collect();
        assert_eq!(files, vec![("a".to_string(), vec!["a/one.ts", "a/two.ts", "a/generated.ts"]), ("b".to_string(), vec!["b/one.ts"])]);
        let two = search_projects(&["a".into(), "b".into()], 2, |slug| vec![hit(&format!("{slug}/x.ts")), hit(&format!("{slug}/y.ts"))]);
        assert_eq!(two.iter().map(|(_, h)| h.len()).sum::<usize>(), 2);
        assert_eq!(two.len(), 2, "each project gets its best hit before anyone gets a second");
    }
}
