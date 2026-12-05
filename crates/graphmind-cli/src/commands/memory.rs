use graphmind_config::{paths, Registry};
use super::resolve_project_slug;
use colored::Colorize;
use graphmind_memory::anchoring::{anchor_fact, Checkout};
use graphmind_memory::anchors::AnchorStatus;
use graphmind_memory::reanchor::{apply_edit, Edit};
use graphmind_memory::consolidate::{self, Policy, Report};
use graphmind_memory::recall;
use graphmind_memory::search::search as memory_search;
use graphmind_memory::store::{
    AddOptions, MemoryEntry, MemoryError, MemorySource, MemoryStore, MemoryType, MemoryUpdate, default_ttl_for_type,
};
use std::collections::HashMap;
use std::path::Path;

fn get_store() -> MemoryStore {
    MemoryStore::new(&paths::memory_dir())
}

/// Resolves `slug` to the key the memory store files entries under: the
/// primary project's for a linked worktree, else the slug. See `Registry::memory_key`.
fn resolve_memory_project(slug: Option<&str>) -> Option<String> {
    resolve_project_slug(&[slug]).map(|s| Registry::memory_key(&s))
}

/// `--type` value, or exit with the list of valid types.
fn parse_memory_type(s: &str) -> MemoryType {
    s.parse::<MemoryType>().unwrap_or_else(|e| {
        eprintln!("{} {e}", "Error:".red().bold());
        std::process::exit(1);
    })
}

/// The checkout of `slug` (else the working directory's project), the one facts saved here are
/// anchored against, with its graph once built; `None` when no project resolves.
fn checkout(slug: Option<&str>) -> Option<Checkout> {
    let p = resolve_project_slug(&[slug]).and_then(|s| Registry::get(&s))?;
    Some(Checkout::open(Path::new(&p.path), &paths::graph_db_path(&p.slug)))
}

/// The checkout of `slug` with the memory key of its project.
fn checkout_with_key(slug: Option<&str>) -> Option<(Checkout, String)> {
    Some((checkout(slug)?, resolve_memory_project(slug)?))
}

/// The surface's spelling of an explicit anchor, for the report.
fn hint(name: &str) -> String {
    format!("--anchor {name}@<file>")
}

/// The `⚠` suffixes of `entries` (by id): their anchors judged against the checkout of `slug`.
fn recall_suffixes<'a>(entries: impl IntoIterator<Item = &'a MemoryEntry>, slug: Option<&str>) -> HashMap<String, String> {
    recall::suffixes(entries, || checkout_with_key(slug))
}

/// The line of an entry: its text, then its suffix. With `max_chars` the line is no longer than
/// the text alone would be: text that fits without the suffix is shortened with `…` to make room
/// for it, and longer text is cut with the usual pointer to the full entry.
fn line_text(e: &MemoryEntry, suffixes: &HashMap<String, String>, max_chars: Option<usize>) -> String {
    let suffix = suffixes.get(&e.id).map_or("", String::as_str);
    let Some(max) = max_chars.filter(|_| !suffix.is_empty()) else {
        return format!("{}{suffix}", display_content(&e.content, max_chars));
    };
    let room = max.saturating_sub(suffix.chars().count());
    let one_line = e.content.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = if one_line.chars().count() > max {
        display_content(&e.content, Some(room))
    } else if one_line.chars().count() > room {
        format!("{}…", one_line.chars().take(room.saturating_sub(1)).collect::<String>().trim_end())
    } else {
        one_line
    };
    format!("{text}{suffix}")
}

pub fn add(content: &str, slug: Option<&str>, global: bool, tags: &[String], entry_type: &str, priority: bool, anchors: &[String]) {
    let store = get_store();
    let mem_type = parse_memory_type(entry_type);
    let ttl_days = default_ttl_for_type(&mem_type);

    let project = if global {
        None
    } else {
        match resolve_memory_project(slug) {
            Some(s) => Some(s),
            None => {
                eprintln!(
                    "{} No project specified and none could be resolved. Pass --slug <project> (see `graphmind list`), or --global for a cross-project or personal fact.",
                    "Error:".red().bold()
                );
                std::process::exit(1);
            }
        }
    };

    // A global fact is never anchored: it is not about one checkout's code.
    let (anchors, report) = match checkout(slug).filter(|_| !global) {
        Some(c) => {
            let a = anchor_fact(content, anchors, &c);
            let report = a.report(hint);
            (a.anchors, report)
        }
        None => (Vec::new(), Vec::new()),
    };
    let entry = store.add(
        content,
        AddOptions {
            project,
            global,
            entry_type: mem_type,
            tags: tags.to_vec(),
            priority,
            ttl_days,
            confidence: 1.0,
            source: MemorySource::Manual,
            anchors,
        },
    )
    .unwrap_or_else(|e| {
        eprintln!("{} {e}", "Error:".red().bold());
        std::process::exit(1);
    });

    // Vectorize for semantic search (best-effort, like gm_memory_add): without it the entry is
    // invisible to gm_memory_search's semantic half.
    reindex(&entry.id, content);

    let prio_str = if priority { " \u{2605}priority" } else { "" };
    println!(
        "{} Memory added: {} ({}{})",
        "OK".green().bold(),
        entry.id.dimmed(),
        entry_type,
        prio_str
    );
    for line in report {
        println!("  {line}");
    }
}

/// `memory anchor --backfill`: anchor the project's facts that have no anchors yet on its code as
/// it is now. A fact that is already wrong gets a matching fingerprint: only later drift is caught.
/// Facts are those of the project's memory key (shared by a worktree and its primary checkout);
/// they are anchored against the checkout resolved from `--slug` or the working directory, so run
/// it from the checkout whose code the facts describe.
pub fn anchor_backfill(slug: Option<&str>, dry_run: bool) {
    let Some(project) = resolve_memory_project(slug) else {
        eprintln!("{} No project specified and none could be resolved. Pass --slug <project> (see `graphmind list`).", "Error:".red().bold());
        std::process::exit(1);
    };
    let store = get_store();
    let facts: Vec<_> = store
        .list(Some(&project))
        .into_iter()
        .filter(|e| !e.global && e.project.as_deref() == Some(project.as_str()) && e.anchors.is_empty())
        .collect();
    let Some(checkout) = checkout(slug) else {
        eprintln!("{} No checkout resolved to anchor against. Pass --slug <project>.", "Error:".red().bold());
        std::process::exit(1);
    };
    let found: Vec<_> = facts.iter().map(|e| (e.id.clone(), anchor_fact(&e.content, &[], &checkout))).collect();
    let mut missing = Vec::new();
    for (id, anchoring) in &found {
        let short = id.get(..8).unwrap_or(id);
        let report = anchoring.report(hint);
        if !report.is_empty() {
            println!("{}", short.dimmed());
            report.iter().for_each(|line| println!("  {line}"));
        }
        let names = anchoring.missing();
        if !names.is_empty() && checkout.has_graph() {
            missing.push(format!("  {short} {}", names.join(", ")));
        }
    }
    if !missing.is_empty() {
        println!("{} {} fact(s) cite code not found in this checkout (renamed or removed?):", "!".yellow(), missing.len());
        missing.iter().for_each(|line| println!("{line}"));
    }
    let anchored: Vec<(String, Vec<_>)> =
        found.into_iter().filter(|(_, a)| !a.anchors.is_empty()).map(|(id, a)| (id, a.anchors)).collect();
    let total: usize = anchored.iter().map(|(_, a)| a.len()).sum();
    let summary = format!("{} of {} facts anchored ({total} anchors) against {}", anchored.len(), facts.len(), checkout.root().display());
    if dry_run {
        println!("{summary}; dry run, nothing written");
    } else if anchored.is_empty() {
        println!("{summary}");
    } else {
        match store.set_anchors(&project, anchored) {
            Ok(n) => println!("{} {summary}; {n} written", "OK".green().bold()),
            Err(e) => {
                eprintln!("{} {e}", "Error:".red().bold());
                std::process::exit(1);
            }
        }
    }
}

/// `no_recall`: don't count this as a recall. Automatic searches (the prompt hook) pass it, so
/// only deliberate searches feed auto-promotion.
pub fn search(query: &str, slug: Option<&str>, limit: usize, max_chars: Option<usize>, no_recall: bool) {
    let store = get_store();
    let project = resolve_memory_project(slug);
    let entries = store.list(project.as_deref());
    let results = memory_search(&entries, query, limit);

    if results.is_empty() {
        println!("{} No memories found for: {}", "!".yellow(), query);
        return;
    }

    println!(
        "{} {} result(s):\n",
        ">>".cyan().bold(),
        results.len().to_string().green()
    );

    let suffixes = recall_suffixes(&results, slug);
    for e in &results {
        let tags = if e.tags.is_empty() {
            String::new()
        } else if max_chars.is_some() {
            // One line per entry: tags go on it, after the cut text.
            format!(" {}", format!("(tags: {})", e.tags.join(", ")).dimmed())
        } else {
            format!("\n    tags: {}", e.tags.join(", ").dimmed())
        };
        println!(
            "  {} [{}] {}{}",
            e.id.get(..8).unwrap_or(&e.id).dimmed(),
            e.entry_type.to_string().yellow(),
            line_text(e, &suffixes, max_chars),
            tags
        );
    }
    if !no_recall {
        let ids: Vec<&str> = results.iter().map(|e| e.id.as_str()).collect();
        store.record_recalls(&ids, project.as_deref());
    }
}

pub fn list(slug: Option<&str>, limit: usize, priority_only: bool, run_clean: bool, max_chars: Option<usize>) {
    let store = get_store();
    let project = resolve_memory_project(slug);

    if run_clean {
        let report = run_consolidate(slug, false);
        println!("{}", summary(&report, false).dimmed());
        println!();
    }

    let entries = if priority_only {
        store.list_priority(project.as_deref())
    } else {
        store.list(project.as_deref())
    };

    if entries.is_empty() {
        if priority_only {
            println!("{}", "No priority memories found.".dimmed());
        } else {
            println!("{}", "No memories found.".dimmed());
        }
        return;
    }

    let shown: Vec<&MemoryEntry> = entries.iter().take(limit).collect();
    let suffixes = recall_suffixes(shown.iter().copied(), slug);
    println!(
        "{} {} {}memories (showing up to {}):\n",
        ">>".cyan().bold(),
        entries.len().to_string().green(),
        if priority_only { "priority " } else { "" },
        limit
    );

    for e in shown {
        let prio_marker = if e.is_priority() { "\u{2605} " } else { "" };
        println!(
            "  {}{} [{}] {}",
            prio_marker,
            e.id.get(..8).unwrap_or(&e.id).dimmed(),
            e.entry_type.to_string().yellow(),
            line_text(e, &suffixes, max_chars)
        );
    }
}

/// The flags of `graphmind memory update` that change the entry.
#[derive(clap::Args)]
pub struct UpdateFlags {
    /// New text
    #[arg(long)]
    content: Option<String>,
    /// Replace the tags (to remove them all, use --clear-tags)
    #[arg(long, num_args = 1..)]
    tags: Option<Vec<String>>,
    /// Remove all tags
    #[arg(long, conflicts_with = "tags")]
    clear_tags: bool,
    /// New type: decision, pattern, convention, bug, context, session
    #[arg(long)]
    r#type: Option<String>,
    /// Make it a priority entry
    #[arg(long, conflicts_with = "no_priority")]
    priority: bool,
    /// Make it a normal entry
    #[arg(long)]
    no_priority: bool,
    /// Say the code the fact is anchored to changed but the fact is still true: its current
    /// fingerprints are accepted
    #[arg(long, conflicts_with = "content")]
    confirm: bool,
}

impl UpdateFlags {
    /// The patch these flags describe; unset flags leave their field alone. Exits on an unknown
    /// `--type`.
    fn into_update(self) -> MemoryUpdate {
        MemoryUpdate {
            content: self.content,
            tags: if self.clear_tags { Some(Vec::new()) } else { self.tags },
            entry_type: self.r#type.as_deref().map(parse_memory_type),
            priority: match (self.priority, self.no_priority) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                _ => None,
            },
            anchors: None,
        }
    }
}

/// Prints `why` as an error and exits.
fn fail(why: &str) -> ! {
    eprintln!("{} {why}", "Error:".red().bold());
    std::process::exit(1)
}

/// `graphmind memory update <id>` — edit an entry in place. New text anchors the fact again on the
/// current code; `--confirm` accepts the current code as still matching the fact.
pub fn update(id: &str, slug: Option<&str>, flags: UpdateFlags) {
    let store = get_store();
    let project = resolve_memory_project(slug);
    let confirm = flags.confirm;
    let mut changes = flags.into_update();
    let content = changes.content.clone();
    let content_changed = content.is_some();
    let edit = Edit::from_request(content.as_deref(), confirm).unwrap_or_else(|why| fail(&why));
    let pair = edit.as_ref().and_then(|_| checkout_with_key(slug));
    let keyed = pair.as_ref().map(|(c, key)| (c, key.as_str()));
    let report = apply_edit(&store, id, project.as_deref(), edit, keyed, &mut changes, hint).unwrap_or_else(|why| fail(&why));
    match store.update(id, project.as_deref(), changes) {
        Ok(e) => {
            if content_changed {
                reindex(&e.id, &e.content);
            }
            println!("{} Memory updated: {}", "OK".green().bold(), e.id.dimmed());
            report.iter().for_each(|line| println!("  {line}"));
        }
        Err(MemoryError::NothingToChange) => {
            eprintln!(
                "{} Nothing to change: pass --content, --tags, --clear-tags, --type, --priority/--no-priority or --confirm",
                "Error:".red().bold()
            );
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("{} {}: {}", "Error:".red().bold(), e, id);
            std::process::exit(1);
        }
    }
}

/// `graphmind memory check`: the project's facts whose anchors changed, are gone, or wait for a
/// rebuild, with each such anchor, for a review.
pub fn check(slug: Option<&str>) {
    let Some((checkout, project)) = checkout_with_key(slug) else { fail("No checkout resolved to check against. Pass --slug <project>.") };
    let stale = recall::stale_after();
    let anchored: Vec<MemoryEntry> =
        get_store().list(Some(&project)).into_iter().filter(|e| e.belongs_to(&project) && !e.anchors.is_empty()).collect();
    let (mut flagged, mut unjudged) = (0, 0);
    for e in &anchored {
        let judged = recall::judge_all(e, &checkout, stale);
        unjudged += judged.iter().filter(|(_, j)| j.status == AnchorStatus::Pending).count();
        let alerting: Vec<_> = judged.into_iter().filter(|(_, j)| j.alerts()).collect();
        if alerting.is_empty() {
            continue;
        }
        flagged += 1;
        let id = e.id.get(..8).unwrap_or(&e.id);
        println!("{} [{}] {}", id.dimmed(), e.entry_type.to_string().yellow(), display_content(&e.content, Some(100)));
        for (a, j) in alerting {
            let at = if a.line { format!("lines of {}", a.file) } else { a.file.clone() };
            println!("    \u{26a0} {}: {} ({at})", j.status.label(), a.symbol);
        }
    }
    println!(
        "{flagged} of {} anchored facts to re-check against {} (`graphmind memory update <id> --confirm` if still true, or rewrite)",
        anchored.len(),
        checkout.root().display()
    );
    if unjudged > 0 {
        println!("{unjudged} anchor(s) not judged yet: the graph is behind the files or not built (`graphmind build`).");
    }
}

/// Entry text for listings. With `max_chars`, whitespace (including newlines) is collapsed so
/// each entry stays on one line, and the text is cut at `max_chars` characters with a pointer
/// to the full entry. Hooks use this to stay under Claude Code's hook output limit.
fn display_content(content: &str, max_chars: Option<usize>) -> String {
    let Some(max) = max_chars else {
        return content.to_string();
    };
    let one_line = content.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= max {
        return one_line;
    }
    let cut: String = one_line.chars().take(max).collect();
    format!("{}… (cut; `graphmind memory show <id>`)", cut.trim_end())
}

/// `graphmind memory show <id>` — one entry in full. Accepts the 8-character id prefix that
/// listings print.
pub fn show(id: &str, slug: Option<&str>) {
    let store = get_store();
    let project = resolve_memory_project(slug);
    match store.get(id, project.as_deref()) {
        Ok(e) => {
            let prio = if e.is_priority() { " \u{2605}priority" } else { "" };
            println!("{} [{}{}]", e.id.dimmed(), e.entry_type.to_string().yellow(), prio);
            println!("{}", e.content);
            if !e.tags.is_empty() {
                println!("tags: {}", e.tags.join(", ").dimmed());
            }
        }
        Err(e) => {
            eprintln!("{} {}: {}", "Error:".red().bold(), e, id);
            std::process::exit(1);
        }
    }
}

/// Re-embed an edited entry when an embedding engine is configured, so semantic search ranks it by
/// its new text (best-effort, like the MCP tools).
fn reindex(id: &str, text: &str) {
    if let Some(engine) = graphmind_embeddings::factory::engine_from_config(&graphmind_config::load_config().embedding) {
        graphmind_embeddings::search::reindex_memory(&paths::memory_embedding_db_path(), engine.as_ref(), id, text);
    }
}

pub fn delete(id: &str, slug: Option<&str>) {
    let store = get_store();
    let project = resolve_memory_project(slug);
    match store.delete_entry(id, project.as_deref()) {
        Ok(full) => {
            forget(std::slice::from_ref(&full));
            println!("{} Memory deleted: {}", "OK".green().bold(), full.dimmed());
        }
        Err(e) => {
            eprintln!("{} {}: {}", "Error:".red().bold(), e, id);
            std::process::exit(1);
        }
    }
}

/// Runs consolidate (expire, purge noise, dedup, auto-promote) with the configured promotion
/// policy and returns what it did. `clean`, `consolidate`, `list --clean` and the daily background
/// clean (`notices::memory_auto_clean`, which prints nothing: it runs inside other commands whose
/// stdout hooks capture) differ only in how they print the report.
pub fn run_consolidate(slug: Option<&str>, dry_run: bool) -> Report {
    let store = get_store();
    let project = resolve_memory_project(slug);
    let policy = Policy {
        promote_after: graphmind_config::config::load_config().memory.auto_promote_threshold(),
        dry_run,
    };
    let report = consolidate::consolidate(&store, project.as_deref(), &policy);
    if !dry_run {
        forget(&report.removed);
    }
    report
}

/// Drop the vectors of deleted entries, so the embeddings file doesn't keep their old text
/// (best-effort; `graphmind memory reindex` deletes any left behind).
fn forget(ids: &[String]) {
    graphmind_embeddings::search::forget_memories(&paths::memory_embedding_db_path(), ids);
}

/// Entries per embedding call in `memory reindex`: small enough that a failed call loses little,
/// large enough that a full reindex is a handful of calls.
const REINDEX_BATCH: usize = 64;

/// `graphmind memory reindex` — embed every entry with no vector or a stale one (`--all`: every
/// entry), delete vectors whose entry is gone, and compact the file so deleted text doesn't stay
/// in its free pages. Prints counts only, never entry text. Exits 1 when an embedding failed.
pub fn reindex_all(all: bool, dry_run: bool) {
    let Some(engine) = graphmind_embeddings::factory::engine_from_config(&graphmind_config::load_config().embedding) else {
        eprintln!("{} no embedding engine is configured (embedding.mode); nothing to index", "Error:".red().bold());
        std::process::exit(1);
    };
    let (entries, complete) = get_store().all_entries();
    let pairs: Vec<(String, String)> = entries.into_iter().map(|e| (e.id, e.content)).collect();
    let options = graphmind_embeddings::search::ReindexOptions { batch: REINDEX_BATCH, all, dry_run };
    let report = match graphmind_embeddings::search::reindex_memories(
        &paths::memory_embedding_db_path(),
        engine.as_ref(),
        &pairs,
        complete,
        options,
    ) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{} embeddings file: {e}", "Error:".red().bold());
            std::process::exit(1);
        }
    };

    let mode = if dry_run { " (dry-run: nothing changed)" } else { "" };
    println!("{} Memory reindex{mode}:", "OK".green().bold());
    println!("  {} entries, {} without a vector, {} with a stale one", pairs.len(), report.missing, report.stale);
    if report.empty > 0 {
        println!("  {} with empty text skipped (nothing to embed; `memory show` or `memory delete` them)", report.empty);
    }
    if !dry_run {
        println!("  {} embedded with {}, {} failed", report.embedded, engine.model_id(), report.failed);
    }
    let orphan_note = if dry_run {
        "to delete"
    } else if complete {
        "deleted"
    } else {
        "kept: a memory file couldn't be read in full, so their entries may still exist"
    };
    println!("  {} vectors of deleted entries {orphan_note}", report.orphans);
    if dry_run {
        println!("  {} free pages in the file", report.free_pages_before);
    } else {
        println!("  file compacted: {} free pages before, {} after", report.free_pages_before, report.free_pages_after);
    }
    if let Some(err) = &report.first_error {
        eprintln!("{} first embedding error: {err}", "Warning:".yellow().bold());
    }
    if report.failed > 0 {
        std::process::exit(1);
    }
}

/// `graphmind memory clean` — steps A+B+C+D, no external API.
pub fn clean(slug: Option<&str>) {
    let report = run_consolidate(slug, false);
    println!("{} {}", "OK".green().bold(), summary(&report, false));
}

/// `graphmind memory consolidate` — expire, purge noise, dedup, auto-promote.
/// LLM extraction is left to the agent (`gm_session_analyze`, called when several durable facts
/// emerged in a session) — no external API needed.
pub fn consolidate(slug: Option<&str>, dry_run: bool) {
    let report = run_consolidate(slug, dry_run);
    println!("{} Consolidate complete:", "OK".green().bold());
    println!("  {}", summary(&report, dry_run));
}

fn summary(report: &Report, dry_run: bool) -> String {
    let mut line = format!(
        "{} expired removed, {} [commit] entries removed, {} duplicates merged, {} auto-promoted",
        report.expired, report.commits, report.duplicates, report.promoted
    );
    if report.legacy_marked > 0 {
        line.push_str(&format!(
            ", {} earlier auto-promotions marked as such (shown after pinned entries)",
            report.legacy_marked
        ));
    }
    if dry_run {
        line.push_str(" (dry-run)");
    }
    line
}

#[cfg(test)]
mod display_tests {
    use super::display_content;

    #[test]
    fn unlimited_keeps_text_as_is() {
        assert_eq!(display_content("a\nb", None), "a\nb");
    }

    #[test]
    fn limited_is_one_line_and_cut_on_char_boundary() {
        assert_eq!(display_content("a\n  b", Some(10)), "a b");
        let out = display_content("é".repeat(20).as_str(), Some(5));
        assert!(out.starts_with("ééééé…"), "{out}");
    }
}
