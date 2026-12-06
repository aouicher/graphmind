//! Anchoring a fact when it is saved: find the code names it cites, resolve each to one
//! definition (or to the lines of one file), and fingerprint that code as it is in the working
//! tree now, since the graph still holds the code of the last build.

use crate::anchors::Anchor;
use crate::identifiers::looks_like_name;
use crate::terms::tokens;
use graphmind_db::builder::{language_by_name, skipped_by_default, DOC_LANGUAGES};
use graphmind_db::fingerprint::{file_definitions, line_fingerprint, FileDefinition, Site};
use graphmind_db::paths::{indexed_project_file, is_test_or_doc, project_file};
use graphmind_db::queries::GraphQueries;
use rusqlite::Connection;
use std::cell::OnceCell;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

/// Most anchors one fact gets.
const MAX_ANCHORS: usize = 5;
/// Most changed files the working-tree scan reads, for a name the graph does not have yet.
pub const MAX_SCANNED_FILES: usize = 30;
/// Changed files larger than this are not read by the scan (bundles, dumps).
const MAX_SCANNED_BYTES: u64 = 1 << 20;
/// Shortest name kept when prose only spells it like one (no backticks, no call).
const MIN_PROSE_NAME_CHARS: usize = 3;
/// Longest plain lowercase word too common to anchor on its own (`create`, `find`, `if`): a fact
/// that names one also means the library call or the keyword. With a qualifier (`Store::create`) or
/// a file (`create@src/store.rs`) it is anchored like any name.
const MAX_GENERIC_WORD_CHARS: usize = 6;
/// Qualifiers that name no symbol: `self.store` and `crate::store` mean `store`.
const PLAIN_QUALIFIERS: &[&str] = &["self", "Self", "this", "crate", "super"];

/// The checkout facts are anchored against: its directory, its graph once built, and its changed
/// files, listed and parsed once however many facts are anchored.
pub struct Checkout {
    root: PathBuf,
    db: Option<Connection>,
    /// The graph file exists but could not be opened (a build holds it, or it is corrupt).
    graph_unavailable: bool,
    scan: OnceCell<Option<Scan>>,
}

impl Checkout {
    /// The checkout at `root`, with its graph at `db_path` when that graph is built.
    pub fn open(root: &Path, db_path: &Path) -> Self {
        let db = if db_path.exists() { graphmind_db::schema::init_database(&db_path.to_string_lossy()).ok() } else { None };
        let graph_unavailable = db.is_none() && db_path.exists();
        Self { root: root.to_path_buf(), db, graph_unavailable, scan: OnceCell::new() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether the project's graph is open: without it, a name is "not found" for want of a build.
    pub fn has_graph(&self) -> bool {
        self.db.is_some()
    }

    pub(crate) fn graph(&self) -> Option<GraphQueries<'_>> {
        self.db.as_ref().map(GraphQueries::new)
    }

    /// The changed and new files; `None` outside a git checkout.
    fn scan(&self) -> Option<&Scan> {
        let indexed = |p: &str| self.graph().is_some_and(|g| g.is_indexed_file(p));
        self.scan.get_or_init(|| scan(&self.root, indexed)).as_ref()
    }

    /// Whether `rel` is a file the graph indexes or the session changed: the only files read.
    fn knows(&self, rel: &str) -> bool {
        self.graph().is_some_and(|g| g.is_indexed_file(rel)) || self.scan().is_some_and(|s| s.file(rel).is_some())
    }

    /// `file` as the graph spells it (relative, `/`-separated), from a relative, `./` or absolute path.
    pub(crate) fn relative(&self, file: &str) -> Option<String> {
        let path = Path::new(file);
        let canonical = std::fs::canonicalize(&self.root).ok();
        let rel = path
            .strip_prefix(&self.root)
            .ok()
            .or_else(|| canonical.as_deref().and_then(|c| path.strip_prefix(c).ok()))
            .unwrap_or(path);
        let parts: Option<Vec<&str>> = rel
            .components()
            .filter(|c| !matches!(c, Component::CurDir))
            .map(|c| match c {
                Component::Normal(s) => s.to_str(),
                _ => None,
            })
            .collect();
        parts.filter(|p| !p.is_empty()).map(|p| p.join("/"))
    }

    /// The text of `rel`, read only when it is indexed or changed, and inside the checkout.
    pub(crate) fn read(&self, rel: &str) -> Result<String, Skip> {
        let path = indexed_project_file(&self.root, rel, |p| self.knows(p)).map_err(|_| Skip::NotIndexed(rel.to_string()))?;
        std::fs::read_to_string(path).map_err(|e| Skip::Failed(format!("cannot read {rel}: {e}")))
    }
}

/// Why a name the fact writes as code got no anchor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skip {
    /// Several definitions and nothing to choose among them.
    Ambiguous(usize),
    /// Defined in several files as a namespace: nothing to check a fact against.
    Namespace,
    /// Neither in the graph nor in the changed files, and no cited file names it.
    NotASymbol,
    /// Defined, but not under the qualifier written (`client.fetch_all` for `Api::fetch_all`).
    OtherQualifier,
    /// Not in the graph, and the checkout is not a git checkout: its changed files are unknown.
    NoGit,
    /// Not in the graph, and more files changed than the scan reads.
    ScanCapped,
    /// The file named is neither indexed nor changed in the session.
    NotIndexed(String),
    /// Not (or no longer) in that file.
    NotInFile(String),
    /// [`MAX_ANCHORS`] reached.
    TooMany,
    /// A read, parse or graph query failed.
    Failed(String),
}

/// A code name left without an anchor, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub name: String,
    pub why: Skip,
}

/// What anchoring a fact did.
#[derive(Debug, Default)]
pub struct Anchoring {
    pub anchors: Vec<Anchor>,
    pub skipped: Vec<Skipped>,
}

impl Anchoring {
    /// The lines a save response adds: `Anchored: …`, then `Not anchored: name (why)`; none when the
    /// fact writes no code. `hint` spells an explicit anchor the way the caller's surface takes it
    /// (`anchors=["x@<file>"]`, `--anchor x@<file>`).
    pub fn report(&self, hint: impl Fn(&str) -> String) -> Vec<String> {
        let anchored = (!self.anchors.is_empty()).then(|| {
            let names: Vec<String> = self
                .anchors
                .iter()
                .map(|a| format!("{} ({}{})", a.symbol, a.file, if a.line { ", lines" } else { "" }))
                .collect();
            format!("Anchored: {}", names.join(", "))
        });
        let skipped = self.skipped.iter().map(|s| {
            let pass = hint(&s.name);
            let why = match &s.why {
                Skip::Ambiguous(n) => format!("{n} definitions; pass {pass}"),
                Skip::Namespace => format!("a namespace; pass {pass} to anchor one of its files"),
                Skip::NotASymbol => format!("not a symbol; pass {pass}"),
                Skip::OtherQualifier => format!("defined, but not under that qualifier; pass {pass}"),
                Skip::NoGit => format!("no git checkout for the working-tree scan; pass {pass} explicitly"),
                Skip::ScanCapped => format!("session touches more files than scanned; pass {pass} explicitly"),
                Skip::NotIndexed(file) => format!("{file} is neither indexed nor changed in this checkout"),
                Skip::NotInFile(file) => format!("not found in {file}"),
                Skip::TooMany => format!("{MAX_ANCHORS} anchors at most per fact"),
                Skip::Failed(e) => e.clone(),
            };
            format!("Not anchored: {} ({why})", s.name)
        });
        anchored.into_iter().chain(skipped).collect()
    }

    /// The names the fact writes like project code (`increment_recall`, `fetchInBatches`) that no
    /// definition in the checkout matches: code renamed or removed since the fact was written, or
    /// never there. Plain words (`Number`) are left out: they are more often library names.
    pub fn missing(&self) -> Vec<&str> {
        self.skipped
            .iter()
            .filter(|s| s.why == Skip::NotASymbol && looks_like_name(&s.name) && !self.anchors.iter().any(|a| a.symbol == s.name))
            .map(|s| s.name.as_str())
            .collect()
    }
}

/// Anchors a fact: the names in `explicit` (`name` or `name@file`), then the code names its text
/// cites, at most [`MAX_ANCHORS`]. Never fails: what could not be anchored is in `skipped` (names
/// only spelled like code in prose are dropped quietly).
pub fn anchor_fact(content: &str, explicit: &[String], checkout: &Checkout) -> Anchoring {
    let (candidates, cited) = candidates(content, explicit);
    let mut out = Anchoring::default();
    for c in candidates {
        let result = if out.anchors.len() == MAX_ANCHORS { Err(Skip::TooMany) } else { resolve(checkout, &c, &cited) };
        match result {
            Ok(anchor) => {
                if !out.anchors.iter().any(|a| a.symbol == anchor.symbol && a.file == anchor.file) {
                    out.anchors.push(anchor);
                }
            }
            // One line per name; a namespace only when passed by name, as prose mentions it everywhere.
            Err(why) if c.strong && (why != Skip::Namespace || c.explicit) && !out.skipped.iter().any(|s| s.name == c.name) => {
                out.skipped.push(Skipped { name: c.name, why })
            }
            Err(_) => {}
        }
    }
    out
}

/// A code name a fact cites, `qualifier` being the segment before it (`A` in `A::b`). `strong`:
/// written as code (backticks, a call, `A::b`, the anchors argument), so failing to anchor it is
/// reported; a name only spelled like one (`memory_key`) is dropped quietly.
#[derive(Debug, PartialEq)]
struct Candidate {
    name: String,
    qualifier: Option<String>,
    file: Option<String>,
    strong: bool,
    /// Passed in the anchors argument.
    explicit: bool,
}

/// The candidates of a fact, in order and without repeats, and the file paths it cites. A plain
/// prose word (`status`) is never a candidate.
fn candidates(content: &str, explicit: &[String]) -> (Vec<Candidate>, Vec<String>) {
    let mut found = Vec::new();
    let mut cited = Vec::new();
    for spec in explicit {
        let (name, file) = spec.split_once('@').map_or((spec.as_str(), None), |(n, f)| (n, Some(f.to_string())));
        found.extend(code_name(name, true, file).map(|c| Candidate { explicit: true, ..c }));
    }
    // The text's candidates; explicit ones are kept whatever their name.
    let mut written = Vec::new();
    for (i, part) in content.split('`').enumerate() {
        if i % 2 == 1 {
            let code = part.trim();
            if is_file_like(code) {
                cited.push(code.to_string());
            } else {
                written.extend(code_name(code.split('(').next().unwrap_or(code), true, None));
            }
            continue;
        }
        for token in tokens(part) {
            if is_file_like(&token) {
                cited.push(token);
                continue;
            }
            let strong = is_called(part, &token) || token.contains("::");
            if strong || looks_like_name(&token) {
                written.extend(code_name(&token, strong, None).filter(|c| strong || c.name.chars().count() >= MIN_PROSE_NAME_CHARS));
            }
        }
    }
    found.extend(written.into_iter().filter(|c| !is_generic(c)));
    let mut unique: Vec<Candidate> = Vec::new();
    for c in found {
        match unique.iter_mut().find(|u| (&u.name, &u.qualifier, &u.file) == (&c.name, &c.qualifier, &c.file)) {
            Some(u) => {
                u.strong |= c.strong;
                u.explicit |= c.explicit;
            }
            None => unique.push(c),
        }
    }
    (unique, cited)
}

/// A plain short lowercase word with neither qualifier nor file: see [`MAX_GENERIC_WORD_CHARS`].
fn is_generic(c: &Candidate) -> bool {
    c.qualifier.is_none()
        && c.file.is_none()
        && c.name.len() <= MAX_GENERIC_WORD_CHARS
        && c.name.bytes().all(|b| b.is_ascii_lowercase())
}

/// Whether `text` calls `token` itself: `token(` not preceded by a name character or a qualifier
/// separator (`Store::new()` calls `Store::new`, not `new`).
fn is_called(text: &str, token: &str) -> bool {
    text.match_indices(token).any(|(i, _)| {
        text[i + token.len()..].starts_with('(')
            && !text[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | ':' | '.' | '#'))
    })
}

/// `raw` as a candidate when it is a name or a name qualified with `::`, `.` or `#`.
fn code_name(raw: &str, strong: bool, file: Option<String>) -> Option<Candidate> {
    let segments: Vec<&str> = raw.trim().split("::").flat_map(|s| s.split(['.', '#'])).collect();
    if !segments.iter().all(|s| is_identifier(s)) {
        return None;
    }
    let name = segments.last()?.to_string();
    let qualifier = segments
        .len()
        .checked_sub(2)
        .map(|i| segments[i])
        .filter(|q| !PLAIN_QUALIFIERS.contains(q))
        .map(String::from);
    Some(Candidate { name, qualifier, file, strong, explicit: false })
}

fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// A file path rather than a code name: it has a directory or a source extension (`store.rs`).
fn is_file_like(s: &str) -> bool {
    !s.contains(char::is_whitespace) && (s.contains('/') || (s.contains('.') && language_by_name(s).is_some()))
}

/// One anchor for `c`, tried in order: the explicit file, the graph, the session's changed files,
/// then the lines of the one cited file that names it.
fn resolve(checkout: &Checkout, c: &Candidate, cited: &[String]) -> Result<Anchor, Skip> {
    if let Some(file) = &c.file {
        let rel = checkout.relative(file).ok_or_else(|| Skip::NotIndexed(file.clone()))?;
        return in_file(checkout, &c.name, &rel);
    }
    if checkout.graph_unavailable {
        return Err(Skip::Failed("the graph is unavailable (a build may hold it); pass an explicit file".into()));
    }
    let q = c.qualifier.as_deref();
    let graph = checkout.graph();
    let sites = match &graph {
        Some(g) => graph_sites(g, &c.name)?,
        None => Vec::new(),
    };
    let scan = checkout.scan();
    // Changed files are read from disk, so the graph's view of them is stale and left out, like a
    // file renamed or deleted since the build.
    let stale = |file: &str| scan.is_some_and(|s| s.file(file).is_some()) || !checkout.root.join(file).is_file();
    let has_symbol = |q: &str, file: &str| graph.as_ref().is_some_and(|g| g.has_symbol(q, file).unwrap_or(false));
    let qualified = sites.iter().filter(|s| !stale(&s.file) && qualifies(&s.file, q, |q| has_symbol(q, &s.file))).collect();
    let mut from_graph: Vec<&Site> = code_first(qualified, |s| s.value);
    // A file the fact cites picks among several definitions.
    if from_graph.len() > 1 {
        let files: Vec<String> =
            graph.iter().flat_map(|g| cited.iter().flat_map(|c| g.indexed_files_named(c).unwrap_or_default())).collect();
        let in_cited: Vec<&Site> = from_graph.iter().copied().filter(|s| files.contains(&s.file)).collect();
        if in_cited.len() == 1 {
            from_graph = in_cited;
        }
    }
    let from_scan: Vec<(&ScannedFile, Vec<&str>)> = scan
        .map(|sc| {
            sc.files
                .iter()
                .filter(|f| qualifies(&f.path, q, |q| f.defines(q)))
                .map(|f| (f, hashes_of(&f.defs, &c.name)))
                .filter(|(_, hashes)| !hashes.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let total = from_graph.len() + from_scan.iter().map(|(_, h)| h.len()).sum::<usize>();
    match (from_graph.as_slice(), from_scan.as_slice()) {
        ([site], []) => symbol(checkout, &c.name, &site.file, &site.language),
        // A definition found in the scan may have a twin in a changed file the scan did not read.
        ([], [(file, hashes)]) if hashes.len() == 1 => match scan {
            Some(sc) if sc.capped => Err(Skip::ScanCapped),
            _ => Ok(symbol_anchor(&c.name, &file.path, hashes[0])),
        },
        _ if total > 1
            && from_graph.iter().all(|s| s.namespace)
            && from_scan.iter().all(|(f, _)| f.defs.iter().all(|d| d.name != c.name || d.namespace)) =>
        {
            Err(Skip::Namespace)
        }
        _ if total > 1 => Err(Skip::Ambiguous(total)),
        _ if !sites.is_empty() => Err(Skip::OtherQualifier),
        _ => cited_lines(checkout, &c.name, cited).ok_or(match scan {
            None => Skip::NoGit,
            Some(sc) if sc.capped => Skip::ScanCapped,
            Some(_) => Skip::NotASymbol,
        }),
    }
}

/// Whether a definition in `file` matches qualifier `q`: none given, the file is named after it
/// (`store` for `store.rs`), or it also defines `q` (`Struct::method`).
fn qualifies(file: &str, q: Option<&str>, defines: impl Fn(&str) -> bool) -> bool {
    q.is_none_or(|q| Path::new(file).file_stem().is_some_and(|s| s == q) || defines(q))
}

/// The graph's definitions of `name` outside tests and documentation.
fn graph_sites(graph: &GraphQueries, name: &str) -> Result<Vec<Site>, Skip> {
    let sites = graph.definition_sites(name).map_err(|e| Skip::Failed(format!("graph query failed: {e}")))?;
    Ok(sites.into_iter().filter(|s| anchorable(&s.file, &s.language)).collect())
}

/// `defs` without its constants and enum variants, unless they are all it holds: `Request` is the
/// struct, not the variant `Message::Request(Request)` next to it.
fn code_first<T>(defs: Vec<T>, value: impl Fn(&T) -> bool) -> Vec<T> {
    if defs.iter().all(&value) {
        return defs;
    }
    defs.into_iter().filter(|d| !value(d)).collect()
}

/// A file whose definitions can carry a symbol anchor: code, not a test or a document.
fn anchorable(file: &str, language: &str) -> bool {
    !is_test_or_doc(file) && !DOC_LANGUAGES.contains(&language)
}

/// The language of `rel` whose definitions can be anchored: the graph's, else by file name; none
/// for documents.
pub(crate) fn code_language(checkout: &Checkout, rel: &str) -> Option<String> {
    let language = checkout
        .graph()
        .and_then(|g| g.file_language(rel).ok().flatten())
        .or_else(|| language_by_name(rel).map(String::from));
    language.filter(|l| !DOC_LANGUAGES.contains(&l.as_str()))
}

/// An explicit `name@file`: the symbol in that file, else the lines that name it.
fn in_file(checkout: &Checkout, name: &str, rel: &str) -> Result<Anchor, Skip> {
    let text = checkout.read(rel)?;
    if let Some(language) = code_language(checkout, rel) {
        let defs = file_definitions(rel, &text, &language).unwrap_or_default();
        match hashes_of(&defs, name).as_slice() {
            [hash] => return Ok(symbol_anchor(name, rel, hash)),
            [] => {}
            more => return Err(Skip::Ambiguous(more.len())),
        }
    }
    line_anchor(name, rel, &text)
}

/// A symbol anchor on the one definition of `name` in `file`, fingerprinted from the working tree.
fn symbol(checkout: &Checkout, name: &str, file: &str, language: &str) -> Result<Anchor, Skip> {
    let defs = file_definitions(file, &checkout.read(file)?, language).map_err(|e| Skip::Failed(format!("{file}: {e}")))?;
    match hashes_of(&defs, name).as_slice() {
        [hash] => Ok(symbol_anchor(name, file, hash)),
        [] => Err(Skip::NotInFile(file.to_string())),
        more => Err(Skip::Ambiguous(more.len())),
    }
}

/// The lines of the one cited, indexed file that names `name`, for a constant, a config key or an
/// environment variable; only for a name written like one (`LIMIT_MATCHES`, not `pub`).
fn cited_lines(checkout: &Checkout, name: &str, cited: &[String]) -> Option<Anchor> {
    if !looks_like_name(name) {
        return None;
    }
    let graph = checkout.graph()?;
    let mut files: Vec<String> = cited.iter().flat_map(|c| graph.indexed_files_named(c).unwrap_or_default()).collect();
    files.sort();
    files.dedup();
    let mut anchors = files.iter().filter_map(|f| line_anchor(name, f, &checkout.read(f).ok()?).ok());
    let first = anchors.next()?;
    anchors.next().is_none().then_some(first)
}

pub(crate) fn line_anchor(name: &str, file: &str, text: &str) -> Result<Anchor, Skip> {
    let hash = line_fingerprint(text, name).ok_or_else(|| Skip::NotInFile(file.to_string()))?;
    Ok(Anchor { symbol: name.to_string(), file: file.to_string(), line: true, hashes: vec![hash] })
}

fn symbol_anchor(name: &str, file: &str, hash: &str) -> Anchor {
    Anchor { symbol: name.to_string(), file: file.to_string(), line: false, hashes: vec![hash.to_string()] }
}

pub(crate) fn hashes_of<'a>(defs: &'a [FileDefinition], name: &str) -> Vec<&'a str> {
    let named = defs.iter().filter(|d| d.name == name).collect();
    code_first(named, |d| d.value).into_iter().map(|d| d.hash.as_str()).collect()
}

/// The checkout's changed and new files, newest first.
struct Scan {
    files: Vec<ScannedFile>,
    /// More changed files than [`MAX_SCANNED_FILES`]: the oldest were not read.
    capped: bool,
}

impl Scan {
    fn file(&self, rel: &str) -> Option<&ScannedFile> {
        self.files.iter().find(|f| f.path == rel)
    }
}

struct ScannedFile {
    /// Relative to the checkout, `/`-separated.
    path: String,
    /// Its definitions, parsed once; none for docs, tests and files that don't parse.
    defs: Vec<FileDefinition>,
}

impl ScannedFile {
    fn defines(&self, name: &str) -> bool {
        self.defs.iter().any(|d| d.name == name)
    }
}

/// A changed file the scan may read.
struct Changed {
    path: String,
    language: &'static str,
    full: PathBuf,
    modified: std::time::SystemTime,
}

/// The changed and new files of the checkout at `root` that a build would index (known language,
/// not hidden or excluded by default, at most [`MAX_SCANNED_BYTES`]), newest first, at most
/// [`MAX_SCANNED_FILES`]. A tracked file is read only when the graph indexes it (`indexed`), so the
/// project's own excludes hold; a new file is read unless git ignores it. `None` when `root` is not
/// a git checkout.
fn scan(root: &Path, indexed: impl Fn(&str) -> bool) -> Option<Scan> {
    let git = |args: &[&str]| -> Option<Vec<String>> {
        let out = Command::new("git").arg("-C").arg(root).args(args).output().ok()?;
        out.status.success().then(|| {
            String::from_utf8_lossy(&out.stdout).split('\0').filter(|p| !p.is_empty()).map(String::from).collect()
        })
    };
    let new = git(&["ls-files", "-z", "--others", "--exclude-standard"])?;
    // Before the first commit there is no HEAD to diff: every tracked file counts as changed.
    let tracked = git(&["diff", "-z", "--name-only", "--relative", "HEAD"])
        .or_else(|| git(&["ls-files", "-z", "--cached"]))
        .unwrap_or_default();
    let mut changed: Vec<(String, bool)> =
        new.into_iter().map(|p| (p, true)).chain(tracked.into_iter().map(|p| (p, false))).collect();
    changed.sort();
    changed.dedup_by(|a, b| a.0 == b.0);
    let canonical = std::fs::canonicalize(root).ok()?;
    let skipped = skipped_by_default(root);
    let mut files: Vec<Changed> = changed
        .into_iter()
        .filter(|(p, new)| !skipped(p) && (*new || indexed(p)))
        .filter_map(|(path, _)| {
            let language = language_by_name(&path)?;
            let full = project_file(&canonical, &canonical.join(&path))?;
            let meta = std::fs::metadata(&full).ok()?;
            (meta.len() <= MAX_SCANNED_BYTES).then_some(())?;
            Some(Changed { path, language, full, modified: meta.modified().ok()? })
        })
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.modified));
    let capped = files.len() > MAX_SCANNED_FILES;
    files.truncate(MAX_SCANNED_FILES);
    let files = files
        .into_iter()
        .filter_map(|f| {
            let text = std::fs::read_to_string(&f.full).ok()?;
            let defs = if anchorable(&f.path, f.language) { file_definitions(&f.path, &text, f.language).unwrap_or_default() } else { Vec::new() };
            Some(ScannedFile { path: f.path, defs })
        })
        .collect();
    Some(Scan { files, capped })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(content: &str) -> Vec<(String, Option<String>, bool)> {
        candidates(content, &[]).0.into_iter().map(|c| (c.name, c.qualifier, c.strong)).collect()
    }

    #[test]
    fn code_names_are_candidates_and_prose_words_are_not() {
        assert_eq!(names("plain words: status, consolidate, new"), vec![]);
        assert_eq!(names("`consolidate` runs"), vec![("consolidate".into(), None, true)]);
        assert_eq!(names("call consolidate() first"), vec![("consolidate".into(), None, true)]);
        assert_eq!(names("Registry::memory_key shares memory"), vec![("memory_key".into(), Some("Registry".into()), true)]);
        assert_eq!(names("uses memory_key"), vec![("memory_key".into(), None, false)]);
        assert_eq!(names("`handle_query(x, y)` and `git status --porcelain`"), vec![("handle_query".into(), None, true)]);
        assert_eq!(names("`self.storage` and `crate::storage`"), vec![("storage".into(), None, true)]);
    }

    #[test]
    fn a_call_of_a_longer_name_does_not_make_its_tail_a_call() {
        assert_eq!(names("Use Store::new() for new stores"), vec![("new".into(), Some("Store".into()), true)]);
        assert_eq!(names("do_consolidate() then consolidate"), vec![("do_consolidate".into(), None, true)]);
    }

    #[test]
    fn file_paths_are_citations_not_candidates() {
        let (found, cited) = candidates("`LIMIT_MATCHES` lives in formatting.rs and `src/a.ts`", &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(cited, vec!["formatting.rs".to_string(), "src/a.ts".to_string()]);
    }

    #[test]
    fn explicit_anchors_come_first_with_their_file() {
        let (found, _) = candidates("`b`", &["LIMIT@src/f.rs".into(), "b".into()]);
        assert_eq!(found[0], Candidate { name: "LIMIT".into(), qualifier: None, file: Some("src/f.rs".into()), strong: true, explicit: true });
        assert_eq!(found.len(), 2, "`b` repeats the explicit b");
    }

    #[test]
    fn short_plain_words_need_a_qualifier_or_a_file() {
        assert_eq!(names("`create` then `find` and `if`"), vec![]);
        assert_eq!(names("call create() first"), vec![]);
        assert_eq!(names("`Store::create` and `consolidate`"), vec![("create".into(), Some("Store".into()), true), ("consolidate".into(), None, true)]);
        assert_eq!(names("`createUser` and `find_all`").len(), 2, "names written like code are kept");
        let (found, _) = candidates("`create`", &["create".into(), "find@src/a.rs".into()]);
        assert_eq!(found.len(), 2, "explicit anchors are kept");
        assert!(candidates("`create`", &["not a name!".into()]).0.is_empty(), "an unusable explicit spec lets no plain word through");
    }

    #[test]
    fn missing_names_are_the_code_like_ones_not_found() {
        let skip = |name: &str, why| Skipped { name: name.into(), why };
        let a = Anchoring {
            anchors: vec![],
            skipped: vec![skip("increment_recall", Skip::NotASymbol), skip("Number", Skip::NotASymbol), skip("handle", Skip::Ambiguous(2)), skip("fetch_all", Skip::OtherQualifier)],
        };
        assert_eq!(a.missing(), ["increment_recall"]);
    }

    #[test]
    fn the_report_uses_the_surface_hint() {
        let a = Anchoring { anchors: vec![], skipped: vec![Skipped { name: "x".into(), why: Skip::NotASymbol }] };
        assert_eq!(a.report(|n| format!("--anchor {n}@<file>")), ["Not anchored: x (not a symbol; pass --anchor x@<file>)"]);
        assert!(Anchoring::default().report(|n| n.to_string()).is_empty());
    }
}
