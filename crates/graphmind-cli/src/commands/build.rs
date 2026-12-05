use graphmind_config::{paths, Registry};
use super::resolve_project_slug;
use graphmind_config::config::{EmbeddingMode, load_config};
use colored::Colorize;
use std::cell::OnceCell;
use graphmind_db::builder::{language_by_name, script_language_of_file, BuildOptions, BuildResult, GraphBuilder};
use graphmind_db::queries::{GraphQueries, SymbolRow};
use graphmind_db::schema::init_database;
use graphmind_embeddings::factory::create_engine;
use graphmind_embeddings::engine::EmbeddingEngine;
use graphmind_embeddings::store::EmbeddingStore;
use graphmind_embeddings::sync::{self, EmbedInput, symbol_text};
use notify_debouncer_mini::{new_debouncer, DebouncedEventKind};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::Duration;

pub fn build(slug: Option<&str>, all: bool, full: bool, reset: bool, watch: bool) {
    if watch && all {
        let projects = Registry::list();
        if projects.is_empty() {
            eprintln!("{} No projects registered", "Error:".red().bold());
            std::process::exit(1);
        }
        let handles: Vec<_> = projects
            .into_iter()
            .map(|p| {
                std::thread::spawn(move || watch_project(&p.slug))
            })
            .collect();
        for h in handles {
            let _ = h.join();
        }
        return;
    }

    if watch {
        let slug = match resolve_project_slug(&[slug]) {
            Some(s) => s,
            None => {
                eprintln!("{} No project specified", "Error:".red().bold());
                std::process::exit(1);
            }
        };
        watch_project(&slug);
        return;
    }

    if all {
        super::register::forget_gone_worktrees();
        let projects = Registry::list();
        if projects.is_empty() {
            eprintln!("{} No projects registered", "Error:".red().bold());
            std::process::exit(1);
        }
        // A failed project doesn't stop the others; the exit code says whether any failed.
        let failed: Vec<&str> = projects
            .iter()
            .filter(|p| !build_single(&p.slug, full, reset, true))
            .map(|p| p.slug.as_str())
            .collect();
        if !failed.is_empty() {
            eprintln!(
                "{} {} of {} builds failed: {}",
                "Error:".red().bold(),
                failed.len(),
                projects.len(),
                failed.join(", ")
            );
            std::process::exit(1);
        }
        return;
    }

    let slug = match resolve_project_slug(&[slug]) {
        Some(s) => s,
        None => {
            eprintln!(
                "{} No project specified and none could be resolved. Use 'graphmind register' first.",
                "Error:".red().bold()
            );
            std::process::exit(1);
        }
    };

    if !build_single(&slug, full, reset, false) {
        std::process::exit(1);
    }
}

/// `graphmind build --changed <old-head> <new-head>` — invoked by the
/// post-checkout hook after a branch switch. Rebuilds only the files that
/// differ between the two refs, reusing the same incremental machinery the
/// file-watcher uses (`build_changed_files`).
pub fn build_changed_between(slug: Option<&str>, old_head: &str, new_head: &str) {
    let slug = match resolve_project_slug(&[slug]) {
        Some(s) => s,
        None => {
            eprintln!("{} No project specified and none could be resolved", "Error:".red().bold());
            std::process::exit(1);
        }
    };

    let project = match Registry::get(&slug) {
        Some(p) => p,
        None => {
            eprintln!("{} Project \"{}\" not found", "Error:".red().bold(), slug);
            std::process::exit(1);
        }
    };
    if skip_temp(&project) {
        return;
    }

    let output = graphmind_config::git_identity::git_command(Path::new(&project.path))
        .args(["diff", "--name-only", old_head, new_head])
        .output();

    let rel_paths: Vec<String> = match output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect(),
        _ => {
            eprintln!("{} git diff failed between {} and {}", "Error:".red().bold(), old_head, new_head);
            std::process::exit(1);
        }
    };

    if rel_paths.is_empty() {
        return;
    }

    let project_path = PathBuf::from(&project.path);
    let changed_paths: Vec<PathBuf> = rel_paths.iter().map(|p| project_path.join(p)).collect();

    let result = build_changed_files(&slug, &changed_paths);
    if !result.errors.is_empty() {
        eprintln!("{} Build of {} failed (see the errors above)", "Error:".red().bold(), slug);
        std::process::exit(1);
    }
    println!(
        "{} {} file{} | {} symbols | {} edges | {}ms",
        "OK".green().bold(),
        result.files_processed,
        if result.files_processed == 1 { "" } else { "s" },
        result.symbols_found.to_string().green(),
        result.edges_created.to_string().green(),
        result.duration_ms
    );

    let global_config = load_config();
    if global_config.embedding.mode != EmbeddingMode::Disabled {
        run_embedding_for_files(&slug, &rel_paths, &global_config.embedding);
    }
}

/// Stamps a finished build on the project, with the branch it was built from
/// (worktree metadata shown by `list`) and its repo identity if it predates it.
fn record_build(slug: &str, project_path: &str, lang_names: &[String]) {
    let path = Path::new(project_path);
    let branch = graphmind_config::git_identity::current_branch(path);
    let repo_id = Registry::get(slug)
        .filter(|p| p.repo_id.is_none())
        .and_then(|_| graphmind_config::git_identity::repo_id(path));
    Registry::update_project(slug, |p| {
        p.last_build = Some(chrono::Utc::now().to_rfc3339());
        p.languages = lang_names.to_vec();
        p.branch = branch;
        if repo_id.is_some() {
            p.repo_id = repo_id;
        }
    });
}

/// Builds one project and reports the outcome; false when the build failed (the reason is
/// printed). Callers decide the exit code.
/// A project in a temporary folder (see `paths::is_temp_checkout`) is never built or embedded:
/// says so and returns true, so `build --all` doesn't count it as a failure.
fn skip_temp(project: &graphmind_config::config::ProjectConfig) -> bool {
    if !graphmind_config::paths::is_temp_checkout(Path::new(&project.path)) {
        return false;
    }
    println!(
        "{} Skipped {}: it is in a temporary folder ({}), which graphmind never builds or embeds",
        ">>".dimmed(),
        project.slug,
        project.path
    );
    true
}

fn build_single(slug: &str, full: bool, reset: bool, is_all: bool) -> bool {
    let project = match Registry::get(slug) {
        Some(p) => p,
        None => {
            eprintln!("{} Project {} not found", "Error:".red().bold(), slug);
            return false;
        }
    };

    if skip_temp(&project) {
        return true;
    }

    let _build_lock = graphmind_config::lock_build(slug);

    println!(
        "{} Building {} at {}",
        ">>".cyan().bold(),
        slug.cyan(),
        project.path.dimmed()
    );

    let db_path = paths::graph_db_path(slug);
    let cache_dir = paths::cache_dir_path(slug);
    let db_path_str = db_path.to_string_lossy().to_string();
    let cache_dir_str = cache_dir.to_string_lossy().to_string();

    if !reset && graphmind_db::schema::schema_needs_reset(&db_path_str) {
        println!(
            "{} Graph schema is outdated. Run {} to reindex.",
            "Warning:".yellow().bold(),
            "graphmind build --reset".bold()
        );
    }

    if reset {
        std::fs::remove_file(&db_path).ok();
        std::fs::remove_dir_all(&cache_dir).ok();
        println!("{} DB and cache cleared", ">>".cyan().bold());
    }

    // A worktree's first build starts from its primary's graph: only the files that
    // differ between the two checkouts get parsed.
    if !reset && !db_path.exists() {
        if let Some(primary) = &project.primary {
            if graphmind_config::seed_graph(slug, primary) {
                println!("{} Seeded from {}'s graph", ">>".cyan().bold(), primary.cyan());
            }
        }
    }

    let mut builder = GraphBuilder::new(&db_path_str, &cache_dir_str);

    let mut options = BuildOptions {
        full: full || reset,
        reset,
        ..BuildOptions::default()
    };
    for e in &project.exclude {
        if !options.exclude.contains(e) {
            options.exclude.push(e.clone());
        }
    }

    let config = Registry::get_config();
    for e in &config.global_exclude {
        if !options.exclude.contains(e) {
            options.exclude.push(e.clone());
        }
    }

    let result = builder.build(&project.path, &options);
    if !result.errors.is_empty() {
        eprintln!("{} Build of {} failed (see the errors above)", "Error:".red().bold(), slug);
        return false;
    }

    // Collect stats for meta.json
    let queries = GraphQueries::new(builder.database());
    let stats = queries.stats();
    let langs = queries.language_breakdown();

    let lang_names: Vec<String> = langs.iter().map(|l| l.language.clone()).collect();

    // Update project config with build info
    record_build(slug, &project.path, &lang_names);

    // Write meta.json
    let meta = json!({
        "slug": slug,
        "path": project.path,
        "last_build": chrono::Utc::now().to_rfc3339(),
        "stats": {
            "symbols": stats.symbols,
            "edges": stats.edges,
            "files": stats.files,
        },
        "languages": langs.iter().map(|l| json!({
            "language": l.language,
            "count": l.count,
        })).collect::<Vec<_>>(),
        "build_result": {
            "files_processed": result.files_processed,
            "symbols_found": result.symbols_found,
            "edges_created": result.edges_created,
            "skipped": result.skipped,
            "deleted": result.deleted,
            "duration_ms": result.duration_ms,
        }
    });
    let meta_path = paths::meta_path(slug);
    std::fs::write(meta_path, serde_json::to_string_pretty(&meta).unwrap_or_default()).ok();

    // Embedding step
    let global_config = load_config();
    if global_config.embedding.mode != EmbeddingMode::Disabled {
        // Failures are reported above and retried on the next build; the graph itself is fine,
        // so they don't fail the build (it runs from git hooks).
        run_embedding_step(slug, &queries, &global_config.embedding, None);
    }

    println!(
        "{} {} | {} symbols | {} edges | {} files processed | {} skipped | {} deleted | {}ms",
        "OK".green().bold(),
        slug.cyan(),
        result.symbols_found.to_string().green(),
        result.edges_created.to_string().green(),
        result.files_processed.to_string().green(),
        result.skipped.to_string().yellow(),
        result.deleted.to_string().red(),
        result.duration_ms
    );

    if reset && !is_all {
        let stale_others: Vec<_> = Registry::list()
            .into_iter()
            .filter(|p| {
                if p.slug == slug { return false; }
                let db = paths::graph_db_path(&p.slug);
                graphmind_db::schema::schema_needs_reset(db.to_str().unwrap_or(""))
            })
            .collect();
        if !stale_others.is_empty() {
            println!();
            println!(
                "  {} {} other project(s) may need a reset too.",
                "Note:".yellow().bold(),
                stale_others.len()
            );
            println!(
                "  Run {} to reindex all projects.",
                "graphmind build --reset --all".bold()
            );
        }
    }
    true
}

/// Outcome of an embedding step, for the exit code of `graphmind embed`.
#[derive(Default)]
struct EmbedOutcome {
    failed: usize,
}

/// Open the engine and store, and re-index if the model changed. `None` (after a warning) when
/// embeddings can't run at all.
fn open_embedding(
    slug: &str,
    config: &graphmind_config::config::EmbeddingConfig,
) -> Option<(Box<dyn EmbeddingEngine>, EmbeddingStore, String)> {
    let engine = match create_engine(config) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{} Embeddings: {}", "Warning:".yellow().bold(), e);
            return None;
        }
    };

    let emb_db_path = paths::embedding_db_path(slug);
    let store = match EmbeddingStore::open(&emb_db_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{} Embedding store: {}", "Warning:".yellow().bold(), e);
            return None;
        }
    };

    // Check model compatibility — re-index if model changed
    let current_model = format!("{}:{}", engine.provider_name(), engine.model_id());
    if let Some(stored_model) = store.get_meta("model") {
        if stored_model != current_model {
            println!(
                "{} Embedding model changed ({} → {}), re-indexing...",
                ">>".cyan().bold(),
                stored_model.dimmed(),
                current_model.cyan()
            );
            store.clear().ok();
        }
    }
    store.set_meta("model", &current_model).ok();
    Some((engine, store, current_model))
}

fn embed_inputs(symbols: &[SymbolRow]) -> Vec<EmbedInput> {
    symbols
        .iter()
        .filter(|s| s.content.is_some() || s.signature.is_some())
        .map(|s| EmbedInput {
            symbol_name: s.name.clone(),
            symbol_kind: s.kind.clone(),
            file: s.file.clone(),
            text: symbol_text(&s.kind, &s.name, &s.file, s.signature.as_deref(), s.content.as_deref()),
        })
        .collect()
}

/// Bring the store in line with `wanted` (only rows of `scope` files, if given): drop stale
/// rows, embed new or edited symbols, and report what could not be embedded.
fn sync_embeddings(
    engine: &dyn EmbeddingEngine,
    store: &EmbeddingStore,
    model: &str,
    wanted: Vec<EmbedInput>,
    scope: Option<&[String]>,
    config: &graphmind_config::config::EmbeddingConfig,
    cancel: Option<Arc<AtomicBool>>,
) -> EmbedOutcome {
    let plan = sync::plan(store, wanted, scope);
    if let Err(e) = store.delete_ids(&plan.stale_ids) {
        eprintln!("{} Embedding cleanup: {}", "Warning:".yellow().bold(), e);
    }
    if plan.to_embed.is_empty() {
        return EmbedOutcome::default();
    }

    let files: std::collections::HashSet<_> = plan.to_embed.iter().map(|i| &i.file).collect();
    println!(
        "{} Embedding {} symbols across {} files...",
        ">>".cyan().bold(),
        plan.to_embed.len(),
        files.len()
    );

    let summary = sync::embed_and_store(
        engine,
        store,
        &plan.to_embed,
        config.effective_batch_size(),
        cancel.as_deref(),
        |s| {
            println!(
                "{} Embedded {}/{} symbols ({})",
                "OK".green().bold(),
                s.embedded,
                s.requested,
                model.dimmed()
            );
        },
    );

    if summary.cancelled {
        eprintln!("Embedding cancelled.");
    }
    if summary.failed > 0 {
        eprintln!(
            "{} {} of {} symbols were not embedded: {}",
            "Warning:".yellow().bold(),
            summary.failed,
            summary.requested,
            summary.first_error.as_deref().unwrap_or("unknown error")
        );
        eprintln!(
            "  They are retried on the next build. For a slow local model server, raise \
             embedding.request_timeout_secs or lower embedding.batch_size in ~/.graphmind/config.json."
        );
    }
    EmbedOutcome { failed: summary.failed }
}

fn run_embedding_step(
    slug: &str,
    queries: &GraphQueries,
    config: &graphmind_config::config::EmbeddingConfig,
    cancel: Option<Arc<AtomicBool>>,
) -> EmbedOutcome {
    let Some((engine, store, model)) = open_embedding(slug, config) else {
        return EmbedOutcome { failed: 1 };
    };
    let wanted = embed_inputs(&queries.all_symbols());
    sync_embeddings(engine.as_ref(), &store, &model, wanted, None, config, cancel)
}

pub fn embed_only(slug: Option<&str>, all: bool) {
    let global_config = load_config();
    if global_config.embedding.mode == EmbeddingMode::Disabled {
        eprintln!("{} Embeddings are disabled. Configure in ~/.graphmind/config.json", "Error:".red().bold());
        std::process::exit(1);
    }

    if all {
        super::register::forget_gone_worktrees();
        let projects = Registry::list();
        if projects.is_empty() {
            eprintln!("{} No projects registered", "Error:".red().bold());
            std::process::exit(1);
        }
        let mut count = 0;
        let mut failed = 0;
        for p in &projects {
            let db_path = paths::graph_db_path(&p.slug);
            if db_path.exists() {
                failed += embed_single(&p.slug, &global_config.embedding).failed;
                count += 1;
            }
        }
        if count == 0 {
            println!("{} No projects with a graph found. Run 'graphmind build' first.", "!".yellow());
        }
        if failed > 0 {
            std::process::exit(1);
        }
        return;
    }

    let slug = match resolve_project_slug(&[slug]) {
        Some(s) => s,
        None => {
            eprintln!("{} No project specified", "Error:".red().bold());
            std::process::exit(1);
        }
    };

    let db_path = paths::graph_db_path(&slug);
    if !db_path.exists() {
        eprintln!("{} No graph for {}. Run 'graphmind build' first.", "Error:".red().bold(), slug);
        std::process::exit(1);
    }

    if embed_single(&slug, &global_config.embedding).failed > 0 {
        std::process::exit(1);
    }
}

fn embed_single(slug: &str, emb_config: &graphmind_config::config::EmbeddingConfig) -> EmbedOutcome {
    if Registry::get(slug).is_some_and(|p| skip_temp(&p)) {
        return EmbedOutcome::default();
    }
    let db_path = paths::graph_db_path(slug);
    let db_path_str = db_path.to_string_lossy().to_string();
    let db = graphmind_db::schema::init_database(&db_path_str).unwrap_or_else(|e| {
        eprintln!("{} Failed to open database: {}", "Error:".red().bold(), e);
        std::process::exit(1);
    });
    let queries = GraphQueries::new(&db);
    run_embedding_step(slug, &queries, emb_config, None)
}

fn build_changed_files(slug: &str, changed_paths: &[PathBuf]) -> BuildResult {
    let project = match Registry::get(slug) {
        Some(p) => p,
        None => return BuildResult::default(),
    };
    if graphmind_config::paths::is_temp_checkout(Path::new(&project.path)) {
        return BuildResult::default();
    }

    let _build_lock = graphmind_config::lock_build(slug);

    let project_path = PathBuf::from(&project.path);
    let rel_paths: Vec<String> = changed_paths
        .iter()
        .filter_map(|p| p.strip_prefix(&project_path).ok().map(|r| r.to_string_lossy().to_string()))
        .collect();

    if rel_paths.is_empty() {
        return BuildResult::default();
    }

    let db_path = paths::graph_db_path(slug);
    let cache_dir = paths::cache_dir_path(slug);
    let mut builder = GraphBuilder::new(
        &db_path.to_string_lossy(),
        &cache_dir.to_string_lossy(),
    );

    let mut options = BuildOptions {
        only_files: Some(rel_paths),
        ..BuildOptions::default()
    };
    for e in &project.exclude {
        if !options.exclude.contains(e) {
            options.exclude.push(e.clone());
        }
    }
    let config = Registry::get_config();
    for e in &config.global_exclude {
        if !options.exclude.contains(e) {
            options.exclude.push(e.clone());
        }
    }

    let result = builder.build(&project.path, &options);
    if !result.errors.is_empty() {
        return result;
    }

    // Update registry + meta.json
    let queries = GraphQueries::new(builder.database());
    let stats = queries.stats();
    let langs = queries.language_breakdown();
    let lang_names: Vec<String> = langs.iter().map(|l| l.language.clone()).collect();

    record_build(slug, &project.path, &lang_names);

    let meta = json!({
        "slug": slug,
        "path": project.path,
        "last_build": chrono::Utc::now().to_rfc3339(),
        "stats": { "symbols": stats.symbols, "edges": stats.edges, "files": stats.files },
        "languages": langs.iter().map(|l| json!({"language": l.language, "count": l.count})).collect::<Vec<_>>(),
        "build_result": {
            "files_processed": result.files_processed,
            "symbols_found": result.symbols_found,
            "edges_created": result.edges_created,
            "skipped": result.skipped,
            "deleted": result.deleted,
            "duration_ms": result.duration_ms,
        }
    });
    std::fs::write(paths::meta_path(slug), serde_json::to_string_pretty(&meta).unwrap_or_default()).ok();

    result
}

fn run_embedding_for_files(
    slug: &str,
    changed_rel_paths: &[String],
    config: &graphmind_config::config::EmbeddingConfig,
) {
    if changed_rel_paths.is_empty() {
        return;
    }

    let Some((engine, store, model)) = open_embedding(slug, config) else {
        return;
    };

    let graph_db_path = paths::graph_db_path(slug);
    let db = match init_database(&graph_db_path.to_string_lossy()) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{} Graph DB: {}", "Warning:".yellow().bold(), e);
            return;
        }
    };
    let queries = GraphQueries::new(&db);

    let symbols: Vec<_> = changed_rel_paths
        .iter()
        .flat_map(|file| queries.symbols_in_file(file))
        .collect();
    let wanted = embed_inputs(&symbols);
    sync_embeddings(engine.as_ref(), &store, &model, wanted, Some(changed_rel_paths), config, None);
}

/// Directory names `build --watch` ignores anywhere inside the project.
const EXCLUDED_DIRS: [&str; 20] = [
    "node_modules", "dist", "build", "out", ".git", ".next", ".nuxt",
    ".turbo", "coverage", "__pycache__", ".venv", "venv", "env",
    "vendor", "target", "tmp", "log", "cdk.out", ".terraform", ".serverless",
];

/// Whether `path` lies in an excluded directory of the project at `root`. Only the folders
/// between the root and the file count, whole names only: a project that itself sits under
/// `/tmp` or a `build` folder is still watched, and a file named `build` isn't excluded. A path
/// outside the root counts as excluded, since the rebuild would drop it anyway.
fn in_excluded_dir(path: &Path, root: &Path) -> bool {
    // Event paths and `root` are both canonical (the registry canonicalizes the project path).
    let Ok(rel) = path.strip_prefix(root) else { return true };
    rel.parent().is_some_and(|dir| {
        dir.components().any(|c| EXCLUDED_DIRS.iter().any(|name| c.as_os_str() == *name))
    })
}

/// Whether a changed path makes `build --watch` rebuild: a file the builder indexes by name
/// (extension or known name such as `Dockerfile`), or an extensionless file that is a shell
/// script by its `#!` line as the builder reads it, or that the graph holds (`was_indexed`): a
/// deleted file can't be read any more, and one that lost its `#!` line must leave the graph.
/// Dotfiles, which the build skips, and paths in an excluded directory of the project at `root`
/// never count.
fn is_watched(path: &Path, root: &Path, was_indexed: impl Fn(&Path) -> bool) -> bool {
    if in_excluded_dir(path, root) {
        return false;
    }
    let is_dotfile = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
    if is_dotfile {
        return false;
    }
    if path.file_name().is_some_and(|n| language_by_name(&n.to_string_lossy()).is_some()) {
        return true;
    }
    if path.extension().is_some() {
        return false;
    }
    script_language_of_file(path).is_some() || was_indexed(path)
}

fn watch_project(slug: &str) {
    let project = match Registry::get(slug) {
        Some(p) => p,
        None => {
            eprintln!("{} Project {} not found", "Error:".red().bold(), slug);
            std::process::exit(1);
        }
    };
    if skip_temp(&project) {
        return;
    }

    println!(
        "{} Watching {} at {}",
        ">>".cyan().bold(),
        slug.cyan(),
        project.path.dimmed()
    );

    // Initial full build
    if !build_single(slug, false, false, false) {
        std::process::exit(1);
    }

    let (tx, rx) = mpsc::channel();
    let mut debouncer = new_debouncer(Duration::from_millis(500), tx)
        .expect("Failed to create file watcher");

    debouncer
        .watcher()
        .watch(Path::new(&project.path), notify::RecursiveMode::Recursive)
        .expect("Failed to watch project directory");

    println!("{} Watching for changes... (Ctrl+C to stop)", ">>".cyan().bold());

    let root = PathBuf::from(&project.path);
    // An extensionless file that can't be read as a script any more (deleted, or its `#!` line
    // gone) counts when the graph has it. Each batch of events opens the database on first
    // use, at most once, so a `build --reset` between batches never leaves a stale handle.
    let graph_db_path = paths::graph_db_path(slug);

    loop {
        match rx.recv() {
            Ok(Ok(events)) => {
                let graph_db = OnceCell::new();
                let was_indexed = |path: &Path| -> bool {
                    let Ok(rel) = path.strip_prefix(&project.path) else { return false };
                    let db = graph_db.get_or_init(|| {
                        init_database(&graph_db_path.to_string_lossy())
                            .map_err(|e| eprintln!("{} Cannot open the graph database: {}", "Error:".red().bold(), e))
                            .ok()
                    });
                    db.as_ref().is_some_and(|db| GraphQueries::new(db).is_indexed_file(&rel.to_string_lossy()))
                };
                let changed: Vec<PathBuf> = events.iter()
                    .filter(|e| e.kind == DebouncedEventKind::Any)
                    .map(|e| e.path.clone())
                    .filter(|p| is_watched(p, &root, was_indexed))
                    .collect::<std::collections::HashSet<_>>()
                    .into_iter()
                    .collect();

                if changed.is_empty() {
                    continue;
                }

                let display: Vec<String> = changed.iter()
                    .filter_map(|p| p.strip_prefix(&project.path).ok().map(|r| r.to_string_lossy().to_string()))
                    .collect();

                println!(
                    "\n{} Change detected ({} file{}):",
                    ">>".cyan().bold(),
                    changed.len(),
                    if changed.len() == 1 { "" } else { "s" }
                );
                for f in &display {
                    println!("     {}", f.dimmed());
                }

                let result = build_changed_files(slug, &changed);

                println!(
                    "{} {} file{} | {} symbols | {} edges | {}ms",
                    "OK".green().bold(),
                    result.files_processed,
                    if result.files_processed == 1 { "" } else { "s" },
                    result.symbols_found.to_string().green(),
                    result.edges_created.to_string().green(),
                    result.duration_ms
                );

                // Incremental embedding update
                let global_config = load_config();
                if global_config.embedding.mode != EmbeddingMode::Disabled {
                    run_embedding_for_files(slug, &display, &global_config.embedding);
                }

                println!("{} Watching for changes...", ">>".cyan().bold());
            }
            Ok(Err(e)) => {
                eprintln!("{} Watch error: {:?}", "Error:".red().bold(), e);
            }
            Err(e) => {
                eprintln!("{} Channel error: {}", "Error:".red().bold(), e);
                break;
            }
        }
    }
}

#[cfg(test)]
mod watch_tests {
    use super::is_watched;
    use std::path::Path;

    fn never(_: &Path) -> bool {
        false
    }

    #[test]
    fn files_with_a_watched_extension_count() {
        let dir = tempfile::tempdir().unwrap();
        assert!(is_watched(&dir.path().join("src/app.ts"), dir.path(), never));
        assert!(is_watched(&dir.path().join("deploy.sh"), dir.path(), never));
        assert!(!is_watched(&dir.path().join("notes.txt"), dir.path(), never));
        // Known by name, and the case-sensitive `.R`.
        assert!(is_watched(&dir.path().join("docker/Dockerfile"), dir.path(), never));
        assert!(is_watched(&dir.path().join("stats.R"), dir.path(), never));
        assert!(is_watched(&dir.path().join("stats.r"), dir.path(), never));
        assert!(!is_watched(&dir.path().join("node_modules/pkg/index.ts"), dir.path(), never));
    }

    #[test]
    fn extensionless_shell_scripts_count_by_their_shebang() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, body: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, body).unwrap();
            path
        };
        assert!(is_watched(&write("mycli", "#!/bin/bash\nmain() { :; }\n"), dir.path(), never));
        assert!(is_watched(&write("deploy", "#!/usr/bin/env -S zsh -e\n"), dir.path(), never));
        assert!(!is_watched(&write("NOTES", "plain text\n"), dir.path(), never));
        assert!(!is_watched(&write("tool", "#!/usr/bin/env python3\n"), dir.path(), never));
        // A file the graph holds that stopped being a script (its `#!` line removed, or turned
        // into python) still rebuilds, so the next build drops it.
        let was_script = |p: &Path| p.ends_with("tool") || p.ends_with("NOTES");
        assert!(is_watched(&dir.path().join("tool"), dir.path(), was_script));
        assert!(is_watched(&dir.path().join("NOTES"), dir.path(), was_script));
        // The build skips dotfiles, so a change to one never starts a rebuild, even one named
        // with an indexed extension.
        assert!(!is_watched(&write(".eslintrc.yml", "root: true\n"), dir.path(), never));
        assert!(!is_watched(&write(".envrc", "#!/bin/sh\n"), dir.path(), never));
        // A folder named like a script isn't a file.
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        assert!(!is_watched(&dir.path().join("bin"), dir.path(), never));
    }

    #[test]
    fn a_deleted_extensionless_path_counts_only_when_the_graph_has_it() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("mycli");
        assert!(is_watched(&gone, dir.path(), |p: &Path| p.ends_with("mycli")));
        // An editor's probe file (vim's "4913") the graph never held.
        assert!(!is_watched(&dir.path().join("4913"), dir.path(), |p: &Path| p.ends_with("mycli")));
    }
}

#[cfg(test)]
mod excluded_dir_tests {
    use super::in_excluded_dir;
    use std::path::Path;

    #[test]
    fn only_folders_inside_the_project_count() {
        // A project under /tmp, /private/tmp or a build folder: its own files are watched.
        for root in ["/tmp/proj", "/private/tmp/proj", "/home/me/build/proj", "/srv/log/env/proj"] {
            let root = Path::new(root);
            assert!(!in_excluded_dir(&root.join("src/app.ts"), root), "{}", root.display());
            assert!(!in_excluded_dir(&root.join("app.ts"), root), "{}", root.display());
            assert!(in_excluded_dir(&root.join("node_modules/pkg/index.ts"), root), "{}", root.display());
        }
    }

    #[test]
    fn excluded_names_match_whole_folders_at_any_depth() {
        let root = Path::new("/work/proj");
        assert!(in_excluded_dir(Path::new("/work/proj/src/tmp/x.ts"), root));
        assert!(in_excluded_dir(Path::new("/work/proj/packages/a/dist/index.js"), root));
        assert!(in_excluded_dir(Path::new("/work/proj/.git/hooks/x.sh"), root));
        // Names that only contain an excluded one, and files named like one, are not excluded.
        assert!(!in_excluded_dir(Path::new("/work/proj/builder/x.ts"), root));
        assert!(!in_excluded_dir(Path::new("/work/proj/src/logs/x.ts"), root));
        assert!(!in_excluded_dir(Path::new("/work/proj/build"), root));
    }

    #[test]
    fn a_path_outside_the_project_counts_as_excluded() {
        assert!(in_excluded_dir(Path::new("/elsewhere/x.ts"), Path::new("/work/proj")));
    }
}
