use graphmind_db::queries::GraphQueries;
use graphmind_db::schema::init_database;
use graphmind_memory::cross_links::CrossLinkStore;
use graphmind_memory::store::MemoryStore;
use serde_json::Value;

use crate::formatting::{err_text, format_local_time, text_content};

/// Memory entries listed by `gm_context`.
const LIMIT_CONTEXT_MEMORY: usize = 10;
use crate::graph_helpers::{resolve_project, with_graph};
use crate::render::{self, GraphState};

pub(crate) fn handle_list_projects(_args: &Value) -> Value {
    let projects = graphmind_config::Registry::list();
    let mut lines = vec![format!(">> {} registered projects:\n", projects.len())];
    for p in &projects {
        let last = p.last_build.as_deref().map(format_local_time).unwrap_or_else(|| "never".to_string());
        lines.push(format!("  {} — {} (built: {})", p.slug, p.path, last));
    }
    text_content(&lines.join("\n"))
}

pub(crate) fn handle_status(args: &Value) -> Value {
    with_graph(args, |gq, proj| {
        let stats = gq.stats();
        let langs = gq.language_breakdown();

        let symbols = stats.symbols;
        let edges = stats.edges;
        let files = stats.files;

        let lang_str: String = langs
            .iter()
            .map(|l| format!("{} ({})", l.language, l.count))
            .collect::<Vec<_>>()
            .join(", ");

        let last_build = proj.last_build.as_deref().map(format_local_time).unwrap_or_else(|| "never".to_string());
        let last_build = last_build.as_str();

        let mut text = format!(
            ">> Project: {}\n  Path: {}\n  Last build: {}\n  Graph: {} symbols, {} edges, {} files\n  Languages: {}",
            proj.slug, proj.path, last_build, symbols, edges, files, lang_str
        );
        if let Some(notice) = super::update_notice() {
            text.push('\n');
            text.push_str(&notice);
        }
        text_content(&text)
    })
}

pub(crate) fn handle_context(args: &Value) -> Value {
    let project_slug = args.get("project").and_then(|v| v.as_str());
    let proj = match resolve_project(project_slug) {
        Ok(p) => p,
        Err(e) => return err_text(&e),
    };

    let db_path = graphmind_config::paths::graph_db_path(&proj.slug);
    let conn = db_path.exists().then(|| init_database(&db_path.to_string_lossy()));
    let graph = conn.as_ref().map(|c| {
        c.as_ref().map(|c| {
            let gq = GraphQueries::new(c);
            (gq.stats(), gq.language_breakdown())
        })
    });
    let state = match &graph {
        None => GraphState::Missing,
        Some(Err(_)) => GraphState::Unreadable,
        Some(Ok((stats, langs))) => GraphState::Ready(stats, langs),
    };

    let store = MemoryStore::new(&graphmind_config::paths::memory_dir());
    let recent_memory: Vec<_> = store
        .list(Some(&graphmind_config::Registry::memory_key(&proj.slug)))
        .into_iter()
        .take(LIMIT_CONTEXT_MEMORY)
        .collect();
    let cl_store = CrossLinkStore::new(&graphmind_config::paths::cross_links_path());
    let cross_links = cl_store.find_by_project(&proj.slug);

    text_content(&render::context(
        &proj.slug,
        &proj.path,
        state,
        &recent_memory,
        &cross_links,
        super::update_notice().as_deref(),
    ))
}
