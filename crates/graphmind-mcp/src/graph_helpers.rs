use graphmind_config::ProjectConfig;
use graphmind_db::queries::GraphQueries;
use graphmind_db::schema::init_database;
use graphmind_memory::anchoring::Checkout;
use graphmind_memory::recall;
use graphmind_memory::store::MemoryEntry;
use serde_json::{json, Value};

use crate::formatting::{cap_text, compact_symbol_line, err_text, json_text, one_line, push_source, text_content, LIMIT_EDGES, LIMIT_MATCHES, MAX_TEXT_BYTES};
use graphmind_db::paths::is_test_or_doc;

pub(crate) fn with_graph<F>(args: &Value, f: F) -> Value
where
    F: FnOnce(&GraphQueries, &ProjectConfig) -> Value,
{
    let project_slug = args.get("project").and_then(|v| v.as_str());
    let proj = match resolve_project(project_slug) {
        Ok(p) => p,
        Err(e) => return err_text(&e),
    };
    let db_path = graphmind_config::paths::graph_db_path(&proj.slug);
    if !db_path.exists() {
        return err_text(&format!(
            "No graph database for project '{}'. Run `graphmind build` first.",
            proj.slug
        ));
    }
    let db_path_str = db_path.to_string_lossy().to_string();
    let conn = match init_database(&db_path_str) {
        Ok(c) => c,
        Err(e) => return err_text(&format!("Failed to open graph db: {e}")),
    };
    let gq = GraphQueries::new(&conn);
    f(&gq, &proj)
}

/// Resolves the project a tool call targets: the `project` argument (a slug, or a
/// directory path such as the worktree an agent works in), else [`default_project`].
/// Never "the first registered project": with one project per worktree that would
/// answer from whichever one the map happens to list first. The error is the text to
/// return: an unknown `project`, or no project for the default.
pub(crate) fn resolve_project(explicit: Option<&str>) -> Result<ProjectConfig, String> {
    if explicit.is_none_or(str::is_empty) {
        return default_project();
    }
    graphmind_config::try_resolve_project_slug(&[explicit])
        .map_err(|e| unknown_project_message(&e))?
        .and_then(|slug| graphmind_config::Registry::get(&slug))
        .ok_or_else(no_project_message)
}

/// The project of a call without `project`: `CLAUDE_PROJECT_DIR`, then the client's roots, then
/// the server's working directory.
fn default_project() -> Result<ProjectConfig, String> {
    if let Some(slug) = env_project() {
        warn_if_env_shadows_a_worktree(&slug);
        return registered(&slug);
    }
    if let Some(slug) = root_project()? {
        return registered(&slug);
    }
    cwd_project().ok_or_else(no_project_message).and_then(|slug| registered(&slug))
}

fn registered(slug: &str) -> Result<ProjectConfig, String> {
    graphmind_config::Registry::get(slug).ok_or_else(no_project_message)
}

/// Whether `CLAUDE_PROJECT_DIR` names the project, so the client's roots need not be asked for.
pub(crate) fn env_decides_project() -> bool {
    env_project().is_some()
}

/// The project of `CLAUDE_PROJECT_DIR`. Like every `resolve_path`, it registers (and seeds) a
/// worktree of a registered repo that is not registered yet.
fn env_project() -> Option<String> {
    std::env::var("CLAUDE_PROJECT_DIR").ok().and_then(|dir| graphmind_config::resolve_path(&dir))
}

/// `CLAUDE_PROJECT_DIR` is fixed when the server starts: a session that later moves into a worktree
/// of the same repo keeps answering from the env's project, so say so once per call on stderr.
fn warn_if_env_shadows_a_worktree(env_slug: &str) {
    let Some(env) = graphmind_config::Registry::get(env_slug) else { return };
    for dir in crate::roots::client_roots() {
        let root = graphmind_config::Registry::find_without_linking(std::path::Path::new(&dir));
        if root.is_some_and(|p| p.family() == env.family() && p.slug != env.slug) {
            eprintln!("graphmind: CLAUDE_PROJECT_DIR picks '{env_slug}' although the client's root {dir} is another checkout of it; pass project=<path> to target that one");
            return;
        }
    }
}

/// A client root in a registered project, for [`root_project`].
struct RootHit {
    family: String,
    project_path: std::path::PathBuf,
    dir: String,
    /// The root is the registered primary itself, not one of its worktrees.
    is_primary: bool,
}

/// The project of the client's roots, whose list can carry extra directories and has no stable
/// order: `Ok(None)` when none is in a registered repo, an error when they are in several. A
/// worktree and its primary are one repo, and so is a project nested in another's directory (the
/// outer one answers). Within one repo the pick does not depend on the order of the roots: a
/// worktree beats the primary (the root the user is on is the more specific one), then the
/// smaller path. Nothing is linked until the repo is settled, and then only the picked root.
fn root_project() -> Result<Option<String>, String> {
    // Projects registered before `repo_id` existed would not be recognized as a repo's worktree.
    graphmind_config::Registry::backfill_repo_ids();
    let hits: Vec<RootHit> = crate::roots::client_roots()
        .into_iter()
        .filter_map(|dir| {
            let path = std::path::Path::new(&dir);
            let project = graphmind_config::Registry::find_without_linking(path)?;
            let is_primary = graphmind_config::Registry::find_by_path(&dir).is_some_and(|p| p.primary.is_none());
            Some(RootHit { family: project.family().to_string(), project_path: project.path.into(), dir, is_primary })
        })
        .collect();
    let mut picks: std::collections::BTreeMap<&str, &RootHit> = std::collections::BTreeMap::new();
    for hit in hits.iter().filter(|h| !hits.iter().any(|o| o.family != h.family && h.project_path.starts_with(&o.project_path))) {
        let best = picks.entry(&hit.family).or_insert(hit);
        if (hit.is_primary, &hit.dir) < (best.is_primary, &best.dir) {
            *best = hit;
        }
    }
    match picks.len() {
        0 => Ok(None),
        1 => Ok(picks.values().next().and_then(|hit| graphmind_config::resolve_path(&hit.dir))),
        _ => Err(ambiguous_roots_message(picks.values().map(|h| (h.dir.as_str(), h.family.as_str())))),
    }
}

/// The working directory's project, else the only registered one outside a git checkout.
fn cwd_project() -> Option<String> {
    graphmind_config::try_resolve_project_slug(&[None]).ok().flatten()
}

fn ambiguous_roots_message<'a>(repos: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let named: Vec<String> = repos.map(|(dir, slug)| format!("{dir} ({slug})")).collect();
    let env = match std::env::var("CLAUDE_PROJECT_DIR") {
        Ok(dir) if !dir.is_empty() => format!(" CLAUDE_PROJECT_DIR={dir} is not in a registered project."),
        _ => String::new(),
    };
    format!(
        "The client's roots are in several projects: {}.{env} Pass project=<absolute path of the checkout or worktree you are working in, or a slug>.",
        named.join(", ")
    )
}

/// The registered project the `project` argument names (a slug or a directory path),
/// for tools that work without one: `Ok(None)` when it is absent or empty, and the
/// unknown-project error response when it names no registered project or worktree.
pub(crate) fn explicit_project(args: &Value) -> Result<Option<String>, Value> {
    let Some(project) = args.get("project").and_then(Value::as_str).filter(|p| !p.is_empty()) else {
        return Ok(None);
    };
    graphmind_config::try_resolve_project_slug(&[Some(project)])
        .map_err(|e| err_text(&unknown_project_message(&e)))
}

pub(crate) fn no_project_message() -> String {
    let mut slugs = all_project_slugs();
    if slugs.is_empty() {
        return "No project found. Register one with `graphmind init`.".to_string();
    }
    slugs.sort();
    let cwd = std::env::current_dir().map_or_else(|_| "unknown".to_string(), |d| d.display().to_string());
    format!(
        "No project matches CLAUDE_PROJECT_DIR, the client's roots or this server's working directory ({cwd}). Pass project=<absolute path of the checkout you are working in, or a slug>. Registered: {}",
        slugs.join(", ")
    )
}

/// Error text for a `project` argument that names no registered project: the CLI's
/// wording followed by the registered slugs, since an MCP client cannot run `graphmind list`.
pub(crate) fn unknown_project_message(unknown: &graphmind_config::UnknownProject) -> String {
    let mut slugs = all_project_slugs();
    slugs.sort();
    let registered = if slugs.is_empty() { "none".to_string() } else { slugs.join(", ") };
    format!("{unknown} Registered: {registered}")
}

pub(crate) fn all_project_slugs() -> Vec<String> {
    graphmind_config::Registry::list()
        .into_iter()
        .map(|p| p.slug)
        .collect()
}

pub(crate) fn compact_edges(gq: &GraphQueries, edges: &[graphmind_db::queries::SymbolWithEdge]) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    edges.iter().filter(|e| seen.insert((e.name.clone(), e.file.clone(), e.line_start))).map(|e| {
        let snippet = e.content.as_deref().map(|c| {
            c.lines().take(3).collect::<Vec<_>>().join("\n")
        });
        let as_row = graphmind_db::queries::SymbolRow {
            id: e.id, name: e.name.clone(), kind: e.kind.clone(),
            file: e.file.clone(), line_start: e.line_start, line_end: e.line_end,
            signature: e.signature.clone(), doc: e.doc.clone(), content: e.content.clone(),
        };
        let qualified = gq.resolve_qualified_name(&as_row);
        let mut entry = json!({
            "name": e.name,
            "qualified_name": qualified,
            "kind": e.kind,
            "file": e.file,
            "line_start": e.line_start,
            "edge_kind": e.edge_kind,
        });
        let obj = entry.as_object_mut().unwrap();
        if let Some(ref sig) = e.signature {
            if !sig.is_empty() { obj.insert("signature".into(), json!(sig)); }
        }
        if let Some(ref s) = snippet {
            if !s.is_empty() { obj.insert("snippet".into(), json!(s)); }
        }
        entry
    }).collect()
}

pub(crate) fn qualify_definitions(gq: &GraphQueries, symbols: &[graphmind_db::queries::SymbolRow], include_content: bool) -> Vec<Value> {
    symbols.iter().map(|s| {
        let qualified = gq.resolve_qualified_name(s);
        let mut entry = json!({
            "name": s.name,
            "qualified_name": qualified,
            "kind": s.kind,
            "file": s.file,
            "line_start": s.line_start,
            "line_end": s.line_end,
        });
        let obj = entry.as_object_mut().unwrap();
        if let Some(ref sig) = s.signature {
            if !sig.is_empty() { obj.insert("signature".into(), json!(sig)); }
        }
        if let Some(ref doc) = s.doc {
            if !doc.is_empty() { obj.insert("doc".into(), json!(doc)); }
        }
        if include_content {
            if let Some(ref content) = s.content {
                obj.insert("content".into(), json!(content));
            }
        }
        entry
    }).collect()
}

pub(crate) struct SymbolQueryOptions<'a> {
    pub file: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub limit: usize,
    pub offset: usize,
    pub include_content: bool,
    pub format: &'a str,
    /// How many matching definitions to show; the rest are only counted.
    pub max_matches: usize,
    /// The project's facts, to show those anchored on a single definition.
    pub memory: Option<MemoryContext<'a>>,
}

/// The facts of one project and the checkout their anchors are judged against.
pub(crate) struct MemoryContext<'a> {
    pub entries: &'a [MemoryEntry],
    pub key: &'a str,
    pub checkout: &'a Checkout,
}

/// Facts shown under a single definition, and the length of each.
const MEMORY_FACTS: usize = 3;
const MEMORY_FACT_CHARS: usize = 160;


impl<'a> Default for SymbolQueryOptions<'a> {
    fn default() -> Self {
        Self {
            file: None,
            kind: None,
            limit: LIMIT_EDGES,
            offset: 0,
            include_content: false,
            format: "compact",
            max_matches: LIMIT_MATCHES,
            memory: None,
        }
    }
}

/// What a symbol query found: the shown definitions and the edges of the name.
struct SymbolAnswer {
    definitions: Vec<Value>,
    total_matches: usize,
    call_callers: Vec<Value>,
    import_callers: Vec<Value>,
    call_callees: Vec<Value>,
    import_callees: Vec<Value>,
}

fn collect_answer(gq: &GraphQueries, symbol: &str, opts: &SymbolQueryOptions<'_>) -> Option<SymbolAnswer> {
    let mut symbols = gq.find_symbol_filtered(symbol, opts.file, opts.kind);
    if symbols.is_empty() {
        return None;
    }
    // Written code first, then by path: which matches are shown must not depend on row order.
    symbols.sort_by_cached_key(|s| (is_test_or_doc(&s.file), s.file.clone(), s.line_start));
    let total_matches = symbols.len();
    let shown = &symbols[..total_matches.min(opts.max_matches)];
    let is_import = |v: &Value| v.get("edge_kind").and_then(|k| k.as_str()) == Some("imports");
    let (import_callers, call_callers) =
        compact_edges(gq, &gq.callers_filtered(symbol, opts.file)).into_iter().partition(is_import);
    let (import_callees, call_callees) =
        compact_edges(gq, &gq.callees_filtered(symbol, opts.file)).into_iter().partition(is_import);
    Some(SymbolAnswer {
        definitions: qualify_definitions(gq, shown, opts.include_content),
        total_matches,
        call_callers,
        import_callers,
        call_callees,
        import_callees,
    })
}

fn not_found(slug: &str, symbol: &str) -> Value {
    json_text(&json!({
        "symbol": symbol,
        "message": format!("Symbol not found in {slug}. project=\"*\" searches every registered project."),
    }))
}

/// The compact text answer for `symbol`, or `None` when the project has no such symbol.
/// Capped at [`MAX_TEXT_BYTES`]; the more-matches footer is added after the cap so it survives.
pub(crate) fn symbol_query_text(gq: &GraphQueries, slug: &str, symbol: &str, opts: &SymbolQueryOptions<'_>) -> Option<String> {
    collect_answer(gq, symbol, opts).map(|a| answer_text(slug, symbol, opts, &a))
}

/// `Memory (n):` and the facts anchored on the definition, when the answer is one definition: the
/// decisions to read before changing it, flagged like a recalled fact when its code changed. Kept
/// next to the definition, ahead of the edges the size cap cuts from.
fn push_memory(lines: &mut Vec<String>, opts: &SymbolQueryOptions<'_>, a: &SymbolAnswer) {
    // One shown definition and no hidden match: the name is not ambiguous.
    let (Some(m), [d], 1) = (&opts.memory, a.definitions.as_slice(), a.total_matches) else { return };
    let field = |k: &str| d.get(k).and_then(|v| v.as_str()).unwrap_or_default();
    let all = recall::facts_on_symbol(m.entries, m.key, field("name"), field("file"));
    if all.is_empty() {
        return;
    }
    let facts = &all[..all.len().min(MEMORY_FACTS)];
    let suffixes = recall::suffixes_in(facts.iter().copied(), m.checkout, m.key);
    let more = if all.len() > facts.len() { format!(" of {}; gm_memory_search for the rest", all.len()) } else { String::new() };
    lines.push(format!("\nMemory ({}{more}):", facts.len()));
    for e in facts {
        let suffix = suffixes.get(&e.id).map_or("", String::as_str);
        // A fact is data written by anyone: no control character may reach the answer.
        let text: String = one_line(&e.content, MEMORY_FACT_CHARS).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        lines.push(format!("  [{}] {text}{suffix} ({})", e.entry_type, e.id.get(..8).unwrap_or(&e.id)));
    }
}

fn answer_text(slug: &str, symbol: &str, opts: &SymbolQueryOptions<'_>, a: &SymbolAnswer) -> String {
    let (limit, offset) = (opts.limit, opts.offset);
    let hidden_matches = a.total_matches - a.definitions.len();
    let footer = if hidden_matches > 0 {
        format!("\n\n… {hidden_matches} more matching symbols not shown (narrow with file= or kind=). Callers and callees cover all {} definitions of the name.", a.total_matches)
    } else {
        String::new()
    };
    let mut lines = vec![format!("# {symbol} [{slug}]")];
    for d in &a.definitions {
        lines.push(compact_symbol_line(d));
        if opts.include_content {
            push_source(&mut lines, d.get("content").and_then(|v| v.as_str()));
        }
    }
    push_memory(&mut lines, opts, a);
    let sections = [
        ("Callers", &a.call_callers, offset),
        ("Imported by", &a.import_callers, 0),
        ("Callees", &a.call_callees, offset),
        ("Imports", &a.import_callees, 0),
    ];
    for (title, all, skip) in sections {
        let shown: Vec<_> = all.iter().skip(skip).take(limit).collect();
        if shown.is_empty() {
            continue;
        }
        let trunc = if all.len() > limit { format!(" (showing {limit}/{})", all.len()) } else { String::new() };
        lines.push(format!("\n{title}{trunc}:"));
        lines.extend(shown.into_iter().map(compact_symbol_line));
    }
    cap_text(&lines.join("\n"), MAX_TEXT_BYTES - footer.len()) + &footer
}

fn answer_json(slug: &str, symbol: &str, opts: &SymbolQueryOptions<'_>, a: &SymbolAnswer) -> Value {
    let (limit, offset) = (opts.limit, opts.offset);
    let page = |all: &[Value], skip: usize| all.iter().skip(skip).take(limit).cloned().collect::<Vec<_>>();
    let mut result = json!({
        "project": slug,
        "symbol": symbol,
        "definitions": a.definitions,
        "callers": page(&a.call_callers, offset),
        "callees": page(&a.call_callees, offset),
        "imported_by": page(&a.import_callers, 0),
        "imports": page(&a.import_callees, 0),
    });
    let obj = result.as_object_mut().unwrap();
    if a.total_matches > a.definitions.len() {
        obj.insert("matches_truncated".into(), json!(true));
        obj.insert("total_matches".into(), json!(a.total_matches));
    }
    if a.call_callers.len() > limit {
        obj.insert("callers_truncated".into(), json!(true));
        obj.insert("total_callers".into(), json!(a.call_callers.len()));
    }
    if a.call_callees.len() > limit {
        obj.insert("callees_truncated".into(), json!(true));
        obj.insert("total_callees".into(), json!(a.call_callees.len()));
    }
    result
}

pub(crate) fn query_symbol_filtered(gq: &GraphQueries, slug: &str, symbol: &str, opts: &SymbolQueryOptions<'_>) -> Value {
    let Some(answer) = collect_answer(gq, symbol, opts) else {
        return not_found(slug, symbol);
    };
    if opts.format == "compact" {
        return text_content(&answer_text(slug, symbol, opts, &answer));
    }
    json_text(&answer_json(slug, symbol, opts, &answer))
}
