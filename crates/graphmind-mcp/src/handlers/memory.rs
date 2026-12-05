use graphmind_embeddings::search::reindex_memory;
use graphmind_memory::anchoring::{anchor_fact, Checkout};
use graphmind_memory::reanchor::{apply_edit, Edit};
use graphmind_memory::recall;
use graphmind_memory::anchors::Anchor;
use graphmind_memory::search::search as memory_search;
use graphmind_memory::store::{AddOptions, MemorySource, MemoryStore, MemoryType, default_ttl_for_type};
use serde_json::Value;
use std::path::Path;

use crate::formatting::{err_text, text_content};
use crate::graph_helpers::{explicit_project, resolve_project};
use crate::search_helpers::load_memory_embed_engine;

/// The key the `project` argument's memory is stored under: the primary project's for a
/// linked worktree, else the slug (see `Registry::memory_key`). `Ok(None)` without a
/// `project`; the unknown-project error response when it names no registered project.
fn memory_project(args: &Value) -> Result<Option<String>, Value> {
    Ok(explicit_project(args)?.map(|slug| graphmind_config::Registry::memory_key(&slug)))
}

pub(crate) fn handle_memory_search(args: &Value) -> Value {
    let query = match args.get("query").and_then(|v| v.as_str()) {
        Some(q) => q,
        None => return err_text("Missing required parameter: query"),
    };
    let limit = args
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(20) as usize;
    let project_slug = match memory_project(args) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let project_slug = project_slug.as_deref();

    let store = MemoryStore::new(&graphmind_config::paths::memory_dir());
    let all_entries = store.list(project_slug);

    // FTS results
    let fts_results = memory_search(&all_entries, query, limit * 3);

    // Semantic results (if embedding engine configured)
    let emb_db_path = graphmind_config::paths::memory_embedding_db_path();
    // A vector whose text no longer matches the entry (edited without re-indexing) is ignored, so a
    // stale vector degrades to FTS instead of ranking the entry by its old wording.
    let current: std::collections::HashMap<&str, &str> =
        all_entries.iter().map(|e| (e.id.as_str(), e.content.as_str())).collect();
    let semantic_ids: Vec<String> = if emb_db_path.exists() {
        if let Some(engine) = load_memory_embed_engine() {
            graphmind_embeddings::search::semantic_search_memory(
                &emb_db_path,
                query,
                &|text| engine.embed_query(text).ok(),
                limit * 3,
            )
            .into_iter()
            .filter(|r| current.get(r.symbol_name.as_str()) == Some(&r.text.as_str()))
            .map(|r| r.symbol_name) // symbol_name = entry id
            .collect()
        } else {
            vec![]
        }
    } else {
        vec![]
    };

    // RRF fusion: merge FTS and semantic by entry id
    use std::collections::HashMap;
    let k = 60.0_f64;
    let mut scores: HashMap<String, (usize, f64)> = HashMap::new(); // id -> (fts_idx, score)

    // Index FTS results by id for quick lookup
    let fts_id_order: Vec<&str> = fts_results.iter().map(|e| e.id.as_str()).collect();
    for (i, id) in fts_id_order.iter().enumerate() {
        scores.entry(id.to_string()).or_insert((i, 0.0)).1 += 1.0 / (k + i as f64 + 1.0);
    }
    for (i, id) in semantic_ids.iter().enumerate() {
        scores.entry(id.clone()).or_insert((usize::MAX, 0.0)).1 += 1.0 / (k + i as f64 + 1.0);
    }

    // Build entry map for lookup
    let entry_map: HashMap<&str, &graphmind_memory::store::MemoryEntry> =
        all_entries.iter().map(|e| (e.id.as_str(), e)).collect();

    let mut ranked: Vec<(&graphmind_memory::store::MemoryEntry, f64)> = scores
        .iter()
        .filter_map(|(id, (_, score))| entry_map.get(id.as_str()).map(|e| (*e, *score)))
        .collect();
    // Ties broken by id: hash order would otherwise change the result from call to call.
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
    ranked.truncate(limit);

    // Fall back to pure FTS if no semantic
    let results: Vec<&graphmind_memory::store::MemoryEntry> = if semantic_ids.is_empty() {
        fts_results.iter().take(limit).collect()
    } else {
        ranked.into_iter().map(|(e, _)| e).collect()
    };

    let suffixes = recall::suffixes(results.iter().copied(), || project_checkout(args));
    let mut lines = vec![format!(">> {} memory results for \"{}\":\n", results.len(), query)];
    for r in &results {
        let preview: String = r.content.lines().next().unwrap_or("").chars().take(100).collect();
        let r_type = r.entry_type.to_string();
        let suffix = suffixes.get(&r.id).map_or("", String::as_str);
        lines.push(format!("  [{r_type}] {preview}{suffix} (id: {})", r.id.get(..8).unwrap_or(&r.id)));
    }
    // A deliberate search: count the recalls, so high-signal entries get auto-promoted
    let ids: Vec<&str> = results.iter().map(|r| r.id.as_str()).collect();
    store.record_recalls(&ids, project_slug);
    text_content(&lines.join("\n"))
}

pub(crate) fn handle_memory_update(args: &Value) -> Value {
    let Some(id) = args.get("id").and_then(|v| v.as_str()) else {
        return err_text("Missing required parameter: id");
    };
    let project = match memory_project(args) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let changes = graphmind_memory::store::MemoryUpdate {
        content: args.get("content").and_then(|v| v.as_str()).map(String::from),
        tags: args.get("tags").and_then(|v| v.as_array()).map(|arr| {
            arr.iter().filter_map(|v| v.as_str().map(String::from)).collect()
        }),
        entry_type: match args.get("type").and_then(|v| v.as_str()).map(str::parse::<MemoryType>).transpose() {
            Ok(t) => t,
            Err(e) => return err_text(&e),
        },
        priority: args.get("priority").and_then(|v| v.as_bool()),
        anchors: None,
    };
    let content_changed = changes.content.is_some();
    let confirm = args.get("confirm").and_then(Value::as_bool).unwrap_or(false);
    let store = MemoryStore::new(&graphmind_config::paths::memory_dir());
    let mut changes = changes;
    let content = changes.content.clone();
    let edit = match Edit::from_request(content.as_deref(), confirm) {
        Ok(edit) => edit,
        Err(why) => return err_text(&why),
    };
    let pair = edit.as_ref().and_then(|_| project_checkout(args));
    let keyed = pair.as_ref().map(|(c, key)| (c, key.as_str()));
    let hint = |name: &str| format!("anchors=[\"{name}@<file>\"]");
    let report = match apply_edit(&store, id, project.as_deref(), edit, keyed, &mut changes, hint) {
        Ok(report) => report,
        Err(why) => return err_text(&why),
    };
    match store.update(id, project.as_deref(), changes) {
        Ok(entry) => {
            // Keep the semantic index in step with the new text (best-effort).
            if content_changed {
                if let Some(engine) = load_memory_embed_engine() {
                    reindex_memory(&graphmind_config::paths::memory_embedding_db_path(), engine.as_ref(), &entry.id, &entry.content);
                }
            }
            text_content(&std::iter::once(format!("Memory updated: {}", entry.id)).chain(report).collect::<Vec<_>>().join("\n"))
        }
        Err(e) => err_text(&format!("{e}: {id}")),
    }
}

/// The checkout the facts this call recalls or edits are judged against, with the memory key of its
/// project: what the graph tools would answer from (`project=`, else the default project). `None`
/// when no project resolves.
fn project_checkout(args: &Value) -> Option<(Checkout, String)> {
    let proj = resolve_project(args.get("project").and_then(Value::as_str)).ok()?;
    let checkout = Checkout::open(Path::new(&proj.path), &graphmind_config::paths::graph_db_path(&proj.slug));
    Some((checkout, graphmind_config::Registry::memory_key(&proj.slug)))
}

/// The checkout the facts this call saves are anchored against: the project the graph tools would
/// answer from (never `memory_project`, which gives a memory key, not a directory). `None` when
/// the facts are global or saved without `project=` (they land in the global file, about no one
/// checkout), or when no project resolves.
fn anchor_checkout(args: &Value, project: &Option<String>, global: bool) -> Option<Checkout> {
    if global || project.is_none() {
        return None;
    }
    let proj = resolve_project(args.get("project").and_then(Value::as_str)).ok()?;
    Some(Checkout::open(Path::new(&proj.path), &graphmind_config::paths::graph_db_path(&proj.slug)))
}

/// The anchors of a fact saved here, with the report lines to show after it.
fn anchor(checkout: Option<&Checkout>, content: &str, explicit: &[String]) -> (Vec<Anchor>, Vec<String>) {
    let Some(checkout) = checkout else { return (Vec::new(), Vec::new()) };
    let anchoring = anchor_fact(content, explicit, checkout);
    let report = anchoring.report(|name| format!("anchors=[\"{name}@<file>\"]"));
    (anchoring.anchors, report)
}

/// The strings of an array argument (`tags`, `anchors`), none when absent.
fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default()
}

pub(crate) fn handle_memory_add(args: &Value) -> Value {
    let content = match args.get("content").and_then(|v| v.as_str()) {
        Some(c) => c,
        None => return err_text("Missing required parameter: content"),
    };
    let project = match memory_project(args) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let global = args.get("global").and_then(|v| v.as_bool()).unwrap_or(false);
    let tags = strings(args.get("tags"));

    let entry_type_str = args.get("type").and_then(|v| v.as_str()).unwrap_or("context");
    let entry_type = match entry_type_str.parse::<MemoryType>() {
        Ok(t) => t,
        Err(e) => return err_text(&e),
    };

    let priority = args.get("priority").and_then(|v| v.as_bool()).unwrap_or(false);

    let ttl_days = default_ttl_for_type(&entry_type);
    let (anchors, report) = anchor(anchor_checkout(args, &project, global).as_ref(), content, &strings(args.get("anchors")));
    let store = MemoryStore::new(&graphmind_config::paths::memory_dir());
    let entry = match store.add(
        content,
        AddOptions {
            project,
            global,
            entry_type,
            tags,
            priority,
            ttl_days,
            confidence: 1.0,
            source: MemorySource::Manual,
            anchors,
        },
    ) {
        Ok(entry) => entry,
        Err(e) => return err_text(&e.to_string()),
    };

    // Vectorize and store embedding for semantic search (best-effort)
    if let Some(engine) = load_memory_embed_engine() {
        reindex_memory(&graphmind_config::paths::memory_embedding_db_path(), engine.as_ref(), &entry.id, content);
    }

    let prio_str = if priority { " ★priority" } else { "" };
    let saved = format!("✓ Saved to memory (id: {}, type: {}{})", entry.id, entry_type_str, prio_str);
    text_content(&std::iter::once(saved).chain(report).collect::<Vec<_>>().join("\n"))
}

/// gm_session_analyze — batch save multiple facts with dedup.
/// Claude passes an array of facts; the tool deduplicates against existing entries
/// and saves only new ones. Returns a summary: N saved, M skipped.
pub(crate) fn handle_session_analyze(args: &Value) -> Value {
    let facts = match args.get("facts").and_then(|v| v.as_array()) {
        Some(f) => f,
        None => return err_text("Missing required parameter: facts (array)"),
    };
    let project = match memory_project(args) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let global = args.get("global").and_then(|v| v.as_bool()).unwrap_or(false);

    // Check every fact's type first, so one typo doesn't leave a batch half-saved.
    for fact in facts {
        if let Err(e) = fact.get("type").and_then(|v| v.as_str()).unwrap_or("context").parse::<MemoryType>() {
            return err_text(&e);
        }
    }

    let store = MemoryStore::new(&graphmind_config::paths::memory_dir());
    let existing = store.list(project.as_deref());

    let emb_db_path = graphmind_config::paths::memory_embedding_db_path();
    let engine = load_memory_embed_engine();

    let checkout = anchor_checkout(args, &project, global);

    let mut saved = 0usize;
    let mut skipped = 0usize;
    let mut saved_ids: Vec<String> = Vec::new();

    for fact in facts {
        let content = match fact.get("content").and_then(|v| v.as_str()) {
            Some(c) if !c.trim().is_empty() => c,
            _ => { skipped += 1; continue; }
        };

        // Jaccard dedup against existing entries
        let is_duplicate = existing.iter().any(|e| {
            let tokens_a: std::collections::HashSet<&str> = e.content.split_whitespace().collect();
            let tokens_b: std::collections::HashSet<&str> = content.split_whitespace().collect();
            if tokens_a.is_empty() && tokens_b.is_empty() { return true; }
            let inter = tokens_a.intersection(&tokens_b).count();
            let union = tokens_a.union(&tokens_b).count();
            if union == 0 { return false; }
            (inter as f64 / union as f64) > 0.80
        });

        if is_duplicate { skipped += 1; continue; }

        let type_str = fact.get("type").and_then(|v| v.as_str()).unwrap_or("context");
        let Ok(entry_type) = type_str.parse::<MemoryType>() else { continue }; // checked above
        let priority = fact.get("priority").and_then(|v| v.as_bool()).unwrap_or(false);
        let tags = strings(fact.get("tags"));
        let ttl_days = default_ttl_for_type(&entry_type);
        let (anchors, report) = anchor(checkout.as_ref(), content, &strings(fact.get("anchors")));

        let entry = match store.add(content, AddOptions {
            project: project.clone(),
            global,
            entry_type,
            tags,
            priority,
            ttl_days,
            confidence: 1.0,
            source: MemorySource::Consolidate,
            anchors,
        }) {
            Ok(entry) => entry,
            Err(e) => return err_text(&e.to_string()),
        };

        // Vectorize (best-effort)
        if let Some(ref eng) = engine {
            reindex_memory(&emb_db_path, eng.as_ref(), &entry.id, content);
        }

        saved_ids.push(format!("  + {} [{}]", entry.id.get(..8).unwrap_or(&entry.id), type_str));
        saved_ids.extend(report.iter().map(|line| format!("    {line}")));
        saved += 1;
    }

    text_content(&format!(
        "✓ Session analyzed: {} saved, {} skipped (duplicates)\n{}",
        saved,
        skipped,
        saved_ids.join("\n")
    ))
}

pub(crate) fn handle_memory_list(args: &Value) -> Value {
    let project_slug = match memory_project(args) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let project_slug = project_slug.as_deref();
    let limit = args
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(20) as usize;

    let store = MemoryStore::new(&graphmind_config::paths::memory_dir());
    let entries = store.list(project_slug);
    let truncated: Vec<_> = entries.into_iter().take(limit).collect();
    let suffixes = recall::suffixes(&truncated, || project_checkout(args));
    let mut lines = vec![format!(">> {} memory entries:\n", truncated.len())];
    for e in &truncated {
        let preview: String = e.content.lines().next().unwrap_or("").chars().take(80).collect();
        let e_type = e.entry_type.to_string();
        let suffix = suffixes.get(&e.id).map_or("", String::as_str);
        lines.push(format!("  [{e_type}] {preview}{suffix} (id: {})", e.id));
    }
    text_content(&lines.join("\n"))
}
