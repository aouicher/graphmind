use clap::Parser;
use std::io::IsTerminal;

use graphmind_cli::commands;

#[derive(Parser)]
#[command(name = "graphmind", version, about = "Local-first code intelligence CLI")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

/// The project of a command: the positional SLUG or `--slug` (alias `--in`), not both.
#[derive(clap::Args)]
struct ProjectArg {
    slug: Option<String>,
    /// Project slug (same as the SLUG argument)
    #[arg(long = "slug", alias = "in", value_name = "SLUG", conflicts_with = "slug")]
    slug_flag: Option<String>,
}

impl ProjectArg {
    fn slug(&self) -> Option<&str> {
        self.slug.as_deref().or(self.slug_flag.as_deref())
    }
}

#[derive(clap::Subcommand)]
enum Commands {
    /// Register a project
    Register {
        #[arg(default_value = ".")]
        path: String,
        #[arg(long)]
        slug: Option<String>,
        #[arg(long, num_args = 1..)]
        exclude: Vec<String>,
    },
    /// Unregister a project
    Unregister {
        slug: Option<String>,
    },
    /// List registered projects
    List,
    /// Turn automatic registration of the project's other git worktrees on or off
    /// (prints the setting without a state)
    LinkWorktrees {
        #[arg(value_parser = ["on", "off"])]
        state: Option<String>,
        /// Project slug (default: the current directory's project)
        #[arg(long = "slug", alias = "in", value_name = "SLUG")]
        slug: Option<String>,
    },
    /// Show project status
    Status {
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Print the slug of the registered project containing the current directory (exit 1 if none).
    /// Fast: reads config only, no notices, no database. Used by the Claude Code hooks.
    Which,
    /// Build the code graph
    Build {
        #[command(flatten)]
        project: ProjectArg,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        full: bool,
        #[arg(long)]
        reset: bool,
        #[arg(long)]
        watch: bool,
        /// Incrementally rebuild only files changed between two git refs
        /// (used by the post-checkout hook on branch switch)
        #[arg(long, num_args = 2, value_names = ["OLD_HEAD", "NEW_HEAD"])]
        changed: Option<Vec<String>>,
    },
    /// Query a symbol
    Query {
        name: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
        /// Filter by file path
        #[arg(long)]
        file: Option<String>,
        /// Filter by symbol kind (Function, Method, Class, Interface, Type, Constant, Variant)
        #[arg(long)]
        kind: Option<String>,
        /// Max callers/callees to show (default 15)
        #[arg(long, default_value = "15")]
        limit: usize,
        /// Skip first N callers/callees (default 0)
        #[arg(long, default_value = "0")]
        offset: usize,
    },
    /// Show function/symbol detail with source
    Fn {
        name: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
        #[arg(long)]
        no_tests: bool,
        /// Filter by file path to disambiguate common symbol names
        #[arg(long)]
        file: Option<String>,
        /// Filter by symbol kind (Function, Method, Class, Interface, Type, Constant, Variant)
        #[arg(long)]
        kind: Option<String>,
        /// Max callers/callees to show (default 15)
        #[arg(long, default_value = "15")]
        limit: usize,
        /// Skip first N callers/callees (default 0)
        #[arg(long, default_value = "0")]
        offset: usize,
        /// Show source content
        #[arg(long)]
        include_content: bool,
    },
    /// Show file dependencies
    Deps {
        file: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
    },
    /// Show impact of changes to a file
    Impact {
        file: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
        #[arg(long, default_value = "3")]
        depth: usize,
    },
    /// Show impact of changes to a symbol
    FnImpact {
        name: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
        #[arg(long, default_value = "3")]
        depth: usize,
        /// Filter by file path to disambiguate common symbol names
        #[arg(long)]
        file: Option<String>,
    },
    /// Show graph map overview
    Map {
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Detect dependency cycles
    Cycles {
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Search symbols by text
    Search {
        query: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
        #[arg(long, default_value = "20")]
        limit: i64,
        #[arg(long)]
        kind: Option<String>,
        /// Skip first N results (default 0)
        #[arg(long, default_value = "0")]
        offset: usize,
        /// Show source content in results
        #[arg(long)]
        include_content: bool,
        /// Only source-code symbols: skip hits in markdown, yaml, toml and html files
        #[arg(long)]
        code_only: bool,
    },
    /// Show file outline (hierarchical symbol tree)
    Outline {
        file: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
    },
    /// Read the raw content of an indexed file of a registered project (path relative to the project root)
    File {
        file: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
    },
    /// Trace transitive callers of a symbol
    WhoCalls {
        symbol: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
        /// Max depth to trace (default 3)
        #[arg(long, default_value = "3")]
        depth: usize,
    },
    /// Find unreachable symbols (dead code)
    DeadCode {
        #[arg(long, alias = "in")]
        slug: Option<String>,
        /// Filter by kind (Function, Method, Class, ...)
        #[arg(long)]
        kind: Option<String>,
        /// Max results (default 50)
        #[arg(long, default_value = "50")]
        limit: i64,
    },
    /// Find structurally similar symbols
    Similar {
        symbol: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
        /// Max results (default 10)
        #[arg(long, default_value = "10")]
        limit: i64,
    },
    /// Find listeners for an event
    Listeners {
        event: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
    },
    /// Show embedding index status or generate embeddings
    Embed {
        #[arg(long)]
        run: bool,
        #[arg(long)]
        all: bool,
        slug: Option<String>,
    },
    /// Session logging and context
    Session {
        #[command(subcommand)]
        action: SessionAction,
    },
    /// Install components (hooks, skill)
    Install {
        #[command(subcommand)]
        action: InstallAction,
    },
    /// Uninstall components (hooks, skill)
    Uninstall {
        #[command(subcommand)]
        action: UninstallAction,
    },
    /// Memory operations
    Memory {
        #[command(subcommand)]
        action: MemoryAction,
    },
    /// Cross-project operations
    Cross {
        #[command(subcommand)]
        action: CrossAction,
    },
    /// Clean graph data
    Clean {
        slug: Option<String>,
        #[arg(long)]
        all: bool,
        /// Unregister and remove graphs for projects whose path no longer
        /// exists, or whose worktree was removed from its repo (checked
        /// via `git worktree list` for projects with a repo_id)
        #[arg(long)]
        stale: bool,
    },
    /// Sync CLAUDE.md with graph stats
    Sync {
        slug: Option<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        dir: Option<String>,
    },
    /// Show impact of git diff changes
    DiffImpact {
        #[arg(long, alias = "in")]
        slug: Option<String>,
        #[arg(long)]
        staged: bool,
        #[arg(long, default_value = "3")]
        depth: usize,
    },
    /// Manage exclude patterns
    Exclude {
        #[command(subcommand)]
        action: ExcludeAction,
    },
    /// Export graph in various formats
    Export {
        #[command(flatten)]
        project: ProjectArg,
        #[arg(short, long, default_value = "json")]
        format: String,
        #[arg(long)]
        cross: bool,
        #[arg(long)]
        obsidian: Option<String>,
    },
    /// Global setup: Claude Code hooks, MCP configs, skill (run once)
    Setup,
    /// Initialize a project: register, git hooks, build (run per project)
    Init {
        #[arg(default_value = ".")]
        path: String,
        #[arg(long)]
        skip_build: bool,
    },
    /// Update graphmind to the latest version
    Update {
        #[arg(long)]
        check: bool,
    },
    /// Start MCP server
    Mcp,
    /// Manage licence (login, status, logout)
    Auth {
        #[command(subcommand)]
        action: AuthAction,
    },
}

#[derive(clap::Subcommand)]
enum AuthAction {
    /// Activate a licence key
    Login {
        #[arg(long)]
        key: String,
    },
    /// Show current licence status
    Status,
    /// Remove licence key (revert to Free)
    Logout,
}

#[derive(clap::Subcommand)]
enum MemoryAction {
    /// Add a memory entry
    Add {
        content: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
        #[arg(long)]
        global: bool,
        #[arg(long, num_args = 1..)]
        tags: Vec<String>,
        #[arg(long, default_value = "context")]
        r#type: String,
        #[arg(long)]
        priority: bool,
        /// Code the fact depends on, as name or name@file (repeatable; names in backticks are anchored automatically)
        #[arg(long = "anchor")]
        anchors: Vec<String>,
    },
    /// Search memories
    Search {
        query: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
        #[arg(long, default_value = "10")]
        limit: usize,
        /// Print each entry on one line, tags included, its text cut to N characters (full text: `memory show <id>`)
        #[arg(long)]
        max_chars: Option<usize>,
        /// Don't count this search as a recall (for automatic searches such as hooks). Hidden:
        /// installed prompt hooks pass it, so it stays even if a hook-specific command replaces it.
        #[arg(long, hide = true)]
        no_recall: bool,
    },
    /// List memories
    List {
        #[arg(long, alias = "in")]
        slug: Option<String>,
        #[arg(long, default_value = "20")]
        limit: usize,
        #[arg(long)]
        priority: bool,
        /// Run clean (expire, dedup, auto-promote) before listing
        #[arg(long)]
        clean: bool,
        /// Print each entry on one line, cut to N characters (full text: `memory show <id>`)
        #[arg(long)]
        max_chars: Option<usize>,
    },
    /// Show one memory entry in full (id or id prefix)
    Show {
        id: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
    },
    /// Edit a memory entry in place (keeps its id and created date; a type change can reset the expiry, a demotion the recall count)
    Update {
        /// Entry id, or the 8-character prefix listings print
        id: String,
        #[command(flatten)]
        changes: commands::memory::UpdateFlags,
        #[arg(long, alias = "in")]
        slug: Option<String>,
    },
    /// List the facts whose anchored code changed, disappeared, or waits for a graph rebuild
    Check {
        #[arg(long, alias = "in")]
        slug: Option<String>,
    },
    /// Delete a memory entry
    Delete {
        id: String,
        #[arg(long, alias = "in")]
        slug: Option<String>,
    },
    /// Remove expired entries, [commit] noise, duplicates, and auto-promote high-recall entries
    Clean {
        #[arg(long, alias = "in")]
        slug: Option<String>,
    },
    /// Anchor facts to the code they cite, so a later change to that code flags them
    Anchor {
        /// Anchor every fact of the project that has no anchors yet, on the code as it is now
        #[arg(long, required = true)]
        backfill: bool,
        #[arg(long, alias = "in")]
        slug: Option<String>,
        /// Show what would be anchored without writing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Full consolidate: expire, purge noise, dedup, auto-promote
    Consolidate {
        #[arg(long, alias = "in")]
        slug: Option<String>,
        /// Dry-run: show what would be done without writing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Embed entries with no vector or a stale one, delete vectors of deleted entries, compact the file
    Reindex {
        /// Re-embed every entry (after changing the embedding model)
        #[arg(long)]
        all: bool,
        /// Count what would change without embedding or writing anything
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(clap::Subcommand)]
enum CrossAction {
    /// Search a symbol across ALL projects
    Query {
        symbol: String,
    },
    /// Show cross-project dependencies
    Deps {
        slug: Option<String>,
    },
    /// List all cross-links
    Links,
    /// Add a cross-link
    Link {
        #[command(subcommand)]
        action: CrossLinkAction,
    },
}

#[derive(clap::Subcommand)]
enum CrossLinkAction {
    /// Add a manual cross-link
    Add {
        from: String,
        to: String,
        #[arg(long, default_value = "shares-pattern")]
        r#type: String,
        #[arg(long, default_value = "manual link")]
        reason: String,
    },
    /// Infer cross-links from shared symbols
    Infer,
}

#[derive(clap::Subcommand)]
enum SessionAction {
    /// Log session start and show context
    Start {
        slug: Option<String>,
    },
    /// Save session summary
    Save {
        message: Option<String>,
        #[arg(long, alias = "in")]
        slug: Option<String>,
    },
    /// Show recent session entries
    History {
        slug: Option<String>,
        #[arg(short = 'n', long, default_value = "10")]
        limit: usize,
    },
}

#[derive(clap::Subcommand)]
enum InstallAction {
    /// Install the Claude Code hooks (context injection, and a nudge from grep/find searches to graphmind)
    HookClaude,
    /// Install git hooks (rebuild after commit/merge/rebase/checkout, diff-impact before push)
    HookGit {
        slug: Option<String>,
    },
    /// Install Claude Code skill
    Skill,
}

#[derive(clap::Subcommand)]
enum UninstallAction {
    /// Remove Claude Code search hook
    HookClaude,
    /// Remove graphmind git hooks
    HookGit {
        slug: Option<String>,
    },
    /// Remove the Claude Code skills (/gm and its sub-skills); other skills are left alone
    Skill,
    /// Remove all graphmind integrations (reverses setup + init)
    All {
        #[arg(long)]
        purge: bool,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(clap::Subcommand)]
enum ExcludeAction {
    /// Add exclude patterns
    Add {
        #[arg(num_args = 1..)]
        patterns: Vec<String>,
        #[arg(long, alias = "in")]
        slug: Option<String>,
        #[arg(long)]
        global: bool,
    },
    /// Remove exclude patterns
    Remove {
        #[arg(num_args = 1..)]
        patterns: Vec<String>,
        #[arg(long, alias = "in")]
        slug: Option<String>,
        #[arg(long)]
        global: bool,
    },
    /// List exclude patterns
    List {
        #[arg(long, alias = "in")]
        slug: Option<String>,
        #[arg(long)]
        global: bool,
    },
}

/// Work a command does besides its own, decided once per run.
#[derive(Debug, PartialEq, Eq)]
enum Background {
    /// Interactive (stderr is a terminal): auto-setup, notices, update and announcement checks,
    /// memory upkeep, license revalidation.
    All,
    /// Hooks, git hooks, scripts: auto-setup only. Hooks are how an upgrade reaches people who
    /// never run graphmind in a terminal; notices and network checks would only cost them time.
    AutoSetupOnly,
    /// `GRAPHMIND_SKIP_NOTICES` (tests, graphmind's own child processes), and the commands
    /// `runs_without_background` lists.
    Off,
}

/// Commands that run with no background work.
fn runs_without_background(command: &Commands) -> bool {
    match command {
        // Manage setup themselves, or must stay fast and silent.
        Commands::Setup | Commands::Mcp | Commands::Update { .. } | Commands::Which => true,
        // Memory upkeep resolves the current directory's project, which would register the
        // worktree this command opts out.
        Commands::LinkWorktrees { .. } => true,
        _ => false,
    }
}

fn background(command: &Commands, skip_notices: bool, interactive: bool) -> Background {
    if skip_notices || runs_without_background(command) {
        return Background::Off;
    }
    if interactive {
        Background::All
    } else {
        Background::AutoSetupOnly
    }
}

fn main() {
    let cli = Cli::parse();
    graphmind_config::ensure_dirs();

    // A worktree registered on the fly gets its graph seeded, then built in the
    // background — except by `build` itself, which is about to do it.
    if !matches!(cli.command, Commands::Build { changed: None, .. }) {
        graphmind_config::on_worktree_linked(graphmind_config::spawn_background_build);
    }

    let mode = background(
        &cli.command,
        std::env::var_os("GRAPHMIND_SKIP_NOTICES").is_some(),
        std::io::stderr().is_terminal(),
    );
    match mode {
        Background::All => {
            // Auto-reinstall hooks/skills/CLAUDE.md when the binary is newer than the installed
            // setup. First, so a slow network check below can't delay it.
            commands::notices::auto_setup_if_outdated();
            commands::notices::check_setup_version();
            commands::notices::check_announcements();
            commands::notices::check_cli_update();
            commands::notices::check_schema_version();
            commands::notices::memory_auto_clean();
            // Silent license revalidation every 24h (non-blocking)
            if !matches!(cli.command, Commands::Auth { .. }) {
                std::thread::spawn(commands::auth::maybe_revalidate);
            }
        }
        Background::AutoSetupOnly => commands::notices::auto_setup_if_outdated(),
        Background::Off => {}
    }

    match cli.command {
        Commands::Register {
            path,
            slug,
            exclude,
        } => {
            commands::register::register(&path, slug.as_deref(), &exclude);
        }
        Commands::Unregister { slug } => {
            commands::register::unregister(slug.as_deref());
        }
        Commands::LinkWorktrees { state, slug } => {
            commands::register::link_worktrees(state.as_deref(), slug.as_deref());
        }
        Commands::List => {
            commands::register::list();
        }
        Commands::Status { project } => {
            commands::register::status(project.slug());
        }
        Commands::Which => {
            commands::register::which();
        }
        Commands::Build {
            project,
            all,
            full,
            reset,
            watch,
            changed,
        } => {
            if let Some(refs) = changed {
                commands::build::build_changed_between(project.slug(), &refs[0], &refs[1]);
            } else {
                commands::build::build(project.slug(), all, full, reset, watch);
            }
        }
        Commands::Query { name, slug, file, kind, limit, offset } => {
            commands::query::query_symbol(&name, slug.as_deref(), file.as_deref(), kind.as_deref(), limit, offset);
        }
        Commands::Fn {
            name,
            slug,
            no_tests,
            file,
            kind,
            limit,
            offset,
            include_content,
        } => {
            commands::query::fn_detail(&name, slug.as_deref(), &commands::query::FnDetailOpts {
                no_tests,
                file: file.as_deref(),
                kind: kind.as_deref(),
                limit,
                offset,
                include_content,
            });
        }
        Commands::Deps { file, slug } => {
            commands::query::deps(&file, slug.as_deref());
        }
        Commands::Impact { file, slug, depth } => {
            commands::query::impact(&file, slug.as_deref(), depth);
        }
        Commands::FnImpact { name, slug, depth, file } => {
            commands::query::fn_impact(&name, slug.as_deref(), depth, file.as_deref());
        }
        Commands::Map { project } => {
            commands::query::map(project.slug());
        }
        Commands::Cycles { project } => {
            commands::query::cycles(project.slug());
        }
        Commands::Search { query, slug, limit, kind, offset, include_content, code_only } => {
            commands::search::search(&query, slug.as_deref(), limit, kind.as_deref(), offset, include_content, code_only);
        }
        Commands::Outline { file, slug } => {
            commands::query::outline(&file, slug.as_deref());
        }
        Commands::File { file, slug } => {
            commands::query::file_content(&file, slug.as_deref());
        }
        Commands::WhoCalls { symbol, slug, depth } => {
            commands::query::who_calls(&symbol, slug.as_deref(), depth);
        }
        Commands::DeadCode { slug, kind, limit } => {
            commands::query::dead_code(slug.as_deref(), kind.as_deref(), limit);
        }
        Commands::Similar { symbol, slug, limit } => {
            commands::query::similar(&symbol, slug.as_deref(), limit);
        }
        Commands::Listeners { event, slug } => {
            commands::query::listeners(&event, slug.as_deref());
        }
        Commands::Embed { run, all, slug } => {
            if run {
                commands::build::embed_only(slug.as_deref(), all);
            } else {
                commands::search::embed_status(slug.as_deref());
            }
        }
        Commands::Session { action } => match action {
            SessionAction::Start { slug } => {
                commands::session::start(slug.as_deref());
            }
            SessionAction::Save { message, slug } => {
                commands::session::save(message.as_deref(), slug.as_deref());
            }
            SessionAction::History { slug, limit } => {
                commands::session::history(slug.as_deref(), limit);
            }
        },
        Commands::Install { action } => match action {
            InstallAction::HookClaude => {
                if commands::claude_hook::install_hook().is_err() {
                    std::process::exit(1);
                }
            }
            InstallAction::HookGit { slug } => {
                commands::hooks::install(slug.as_deref());
            }
            InstallAction::Skill => {
                if commands::install_skill::install_skill().is_err() {
                    std::process::exit(1);
                }
            }
        },
        Commands::Uninstall { action } => match action {
            UninstallAction::HookClaude => {
                if commands::claude_hook::uninstall_hook().is_err() {
                    std::process::exit(1);
                }
            }
            UninstallAction::HookGit { slug } => {
                commands::hooks::uninstall(slug.as_deref());
            }
            UninstallAction::Skill => {
                if let Err(e) = commands::install_skill::uninstall_skill() {
                    eprintln!("Error: {e}");
                    std::process::exit(1);
                }
            }
            UninstallAction::All { purge, yes } => {
                commands::setup::uninstall_all(purge, yes);
            }
        },
        Commands::Memory { action } => match action {
            MemoryAction::Add {
                content,
                slug,
                global,
                tags,
                r#type,
                priority,
                anchors,
            } => {
                commands::memory::add(&content, slug.as_deref(), global, &tags, &r#type, priority, &anchors);
            }
            MemoryAction::Search { query, slug, limit, max_chars, no_recall } => {
                commands::memory::search(&query, slug.as_deref(), limit, max_chars, no_recall);
            }
            MemoryAction::List { slug, limit, priority, clean, max_chars } => {
                commands::memory::list(slug.as_deref(), limit, priority, clean, max_chars);
            }
            MemoryAction::Show { id, slug } => {
                commands::memory::show(&id, slug.as_deref());
            }
            MemoryAction::Update { id, changes, slug } => {
                commands::memory::update(&id, slug.as_deref(), changes);
            }
            MemoryAction::Check { slug } => {
                commands::memory::check(slug.as_deref());
            }
            MemoryAction::Delete { id, slug } => {
                commands::memory::delete(&id, slug.as_deref());
            }
            MemoryAction::Clean { slug } => {
                commands::memory::clean(slug.as_deref());
            }
            MemoryAction::Anchor { backfill: _, slug, dry_run } => {
                commands::memory::anchor_backfill(slug.as_deref(), dry_run);
            }
            MemoryAction::Consolidate { slug, dry_run } => {
                commands::memory::consolidate(slug.as_deref(), dry_run);
            }
            MemoryAction::Reindex { all, dry_run } => {
                commands::memory::reindex_all(all, dry_run);
            }
        },
        Commands::Cross { action } => match action {
            CrossAction::Query { symbol } => {
                commands::cross::cross_query(&symbol);
            }
            CrossAction::Deps { slug } => {
                commands::cross::cross_deps(slug.as_deref());
            }
            CrossAction::Links => {
                commands::cross::cross_links();
            }
            CrossAction::Link { action } => match action {
                CrossLinkAction::Add {
                    from,
                    to,
                    r#type,
                    reason,
                } => {
                    commands::cross::cross_link_add(&from, &to, &r#type, &reason);
                }
                CrossLinkAction::Infer => {
                    commands::cross::cross_link_infer();
                }
            },
        },
        Commands::Clean { slug, all, stale } => {
            if stale {
                commands::clean::clean_stale();
            } else {
                commands::clean::clean(slug.as_deref(), all);
            }
        }
        Commands::Sync { slug, all, dir } => {
            commands::sync::sync(slug.as_deref(), all, dir.as_deref());
        }
        Commands::DiffImpact {
            slug,
            staged,
            depth,
        } => {
            commands::diff_impact::diff_impact(slug.as_deref(), staged, depth);
        }
        Commands::Exclude { action } => match action {
            ExcludeAction::Add {
                patterns,
                slug,
                global,
            } => {
                commands::exclude::add(&patterns, slug.as_deref(), global);
            }
            ExcludeAction::Remove {
                patterns,
                slug,
                global,
            } => {
                commands::exclude::remove(&patterns, slug.as_deref(), global);
            }
            ExcludeAction::List { slug, global } => {
                commands::exclude::list(slug.as_deref(), global);
            }
        },
        Commands::Export {
            project,
            format,
            cross,
            obsidian,
        } => {
            commands::export::export(project.slug(), &format, cross, obsidian.as_deref());
        }
        Commands::Setup => {
            commands::setup::setup();
        }
        Commands::Init { path, skip_build } => {
            commands::setup::init(Some(&path), skip_build);
        }
        Commands::Update { check } => {
            commands::update::update(check);
        }
        Commands::Mcp => {
            // MCP-only users never run graphmind in a terminal, so the server revalidates the
            // license itself; it lives long enough for the request to finish.
            std::thread::spawn(commands::auth::maybe_revalidate);
            let rt = tokio::runtime::Runtime::new().expect("failed to create tokio runtime");
            if let Err(e) = rt.block_on(graphmind_mcp::server::run_mcp_server()) {
                eprintln!("MCP server error: {e}");
                std::process::exit(1);
            }
        }
        Commands::Auth { action } => match action {
            AuthAction::Login { key } => {
                commands::auth::login(&key);
            }
            AuthAction::Status => {
                commands::auth::status();
            }
            AuthAction::Logout => {
                commands::auth::logout();
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_follows_terminal_env_and_command() {
        let status = Commands::Status { project: ProjectArg { slug: None, slug_flag: None } };
        assert_eq!(background(&status, false, true), Background::All);
        // Hooks and scripts: no terminal, no env var needed.
        assert_eq!(background(&status, false, false), Background::AutoSetupOnly);
        assert_eq!(background(&status, true, true), Background::Off);
        let link_worktrees_off = Commands::LinkWorktrees { state: Some("off".into()), slug: None };
        for command in [Commands::Setup, Commands::Mcp, Commands::Update { check: false }, Commands::Which, link_worktrees_off] {
            assert_eq!(background(&command, false, true), Background::Off);
            assert_eq!(background(&command, false, false), Background::Off);
        }
    }
}
