//! Content fingerprints for memory anchors: computed on the working-tree text when a fact is
//! saved and on `symbols.content` when it is recalled. Both paths call `fingerprint`, so the same
//! code always gives the same fingerprint. It lives here because `graphmind-memory` depends on
//! this crate, and the graph side below needs it.

use crate::cache::FileHashCache;
use crate::queries::GraphQueries;
use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::Path;

/// Rule v1: CRLF becomes LF, trailing whitespace and blank lines are dropped, the indentation
/// common to every line is removed (relative indentation is kept), then the first 16 hex
/// characters of the SHA-256 of the lines joined by `\n`.
pub fn fingerprint(body: &str) -> String {
    let normalized = body.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized
        .split('\n')
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .collect();
    let indent = lines
        .iter()
        .map(|l| &l[..l.len() - l.trim_start().len()])
        .reduce(common_prefix)
        .unwrap_or("");
    let text = lines.iter().map(|l| &l[indent.len()..]).collect::<Vec<_>>().join("\n");
    let hash = format!("{:x}", Sha256::digest(text.as_bytes()));
    hash[..16].to_string()
}

/// Longest common prefix of two whitespace runs, cut on a char boundary of `a`.
fn common_prefix<'a>(a: &'a str, b: &str) -> &'a str {
    let n = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    let end = a.char_indices().nth(n).map_or(a.len(), |(i, _)| i);
    &a[..end]
}

/// The body of the symbol on 1-based lines `start..=end` of a file split on `\n`, as the
/// builder stores it in `symbols.content`.
pub fn symbol_body(lines: &[&str], start: u32, end: u32) -> String {
    let from = (start as usize).saturating_sub(1).min(lines.len());
    lines[from..(end as usize).clamp(from, lines.len())].join("\n")
}

/// A definition in a file's text: its name and the fingerprint of its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDefinition {
    pub name: String,
    pub hash: String,
    /// A constant or enum variant ([`graphmind_core::SymbolKind::is_value`]).
    pub value: bool,
    /// A Ruby module: a project reopens it in every file of its namespace.
    pub namespace: bool,
}

/// The definitions in `text`, the content of the file at `path` in `language`, each body cut the
/// way the builder stores it: one per (name, first line), in source order. The error is the
/// parser's.
pub fn file_definitions(path: &str, text: &str, language: &str) -> Result<Vec<FileDefinition>, String> {
    let parsed = graphmind_core::parse_single(path, text, language)?;
    let lines: Vec<&str> = text.split('\n').collect();
    let mut seen = HashSet::new();
    Ok(parsed
        .symbols
        .iter()
        .filter(|s| seen.insert((s.name.as_str(), s.line_start)))
        .map(|s| FileDefinition {
            name: s.name.clone(),
            hash: fingerprint(&symbol_body(&lines, s.line_start, s.line_end)),
            value: s.kind.is_value(),
            namespace: s.kind == graphmind_core::SymbolKind::Interface && language == "ruby",
        })
        .collect())
}

/// Fingerprint of a line anchor: the lines of `text` that contain `name` as a whole word, or
/// `None` when no line does.
pub fn line_fingerprint(text: &str, name: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().filter(|l| contains_word(l, name)).collect();
    (!lines.is_empty()).then(|| fingerprint(&lines.join("\n")))
}

/// Whether `name` occurs in `line` with no identifier character right before or after it.
fn contains_word(line: &str, name: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    !name.is_empty()
        && line.match_indices(name).any(|(i, _)| {
            !line[..i].chars().next_back().is_some_and(ident) && !line[i + name.len()..].chars().next().is_some_and(ident)
        })
}

/// Where a name is defined in the graph, for anchoring a fact when it is saved (recall reads the
/// same rows as [`Definition`]s, with the fingerprint of their stored body).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub file: String,
    pub line: i64,
    pub language: String,
    /// A constant or enum variant.
    pub value: bool,
    /// A Ruby module: a project reopens it in every file of its namespace.
    pub namespace: bool,
}

/// One definition of a name in the graph. `hash` is the fingerprint of its stored body, or
/// `None` when it cannot give a verdict: no stored content, or its file changed since the graph
/// was built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    pub file: String,
    pub hash: Option<String>,
}

impl GraphQueries<'_> {
    /// Every definition named `name`, fingerprinted from `symbols.content`; paths in the graph
    /// are relative to `root`, the checkout the graph was built from.
    pub fn symbol_fingerprints(&self, name: &str, root: &Path) -> rusqlite::Result<Vec<Definition>> {
        let mut stmt = self.db.prepare(
            "SELECT s.file, s.content, f.path IS NOT NULL, f.hash, f.last_parsed FROM symbols s
             LEFT JOIN files f ON f.path = s.file
             WHERE s.name = ?1 ORDER BY s.file, s.line_start",
        )?;
        let rows = stmt.query_map([name], |r| {
            let file: String = r.get(0)?;
            let content: Option<String> = r.get(1)?;
            let indexed: bool = r.get(2)?;
            let hash: Option<String> = r.get(3)?;
            let fresh = indexed && matches_disk(&root.join(&file), &hash.unwrap_or_default(), r.get(4)?);
            Ok(Definition { hash: content.filter(|_| fresh).map(|c| fingerprint(&c)), file })
        })?;
        rows.collect()
    }

    /// Every definition of `name` with its file's language, one per (file, first line): the same
    /// definition can be stored under two kinds.
    pub fn definition_sites(&self, name: &str) -> rusqlite::Result<Vec<Site>> {
        let mut stmt = self.db.prepare(
            "SELECT DISTINCT s.file, s.line_start, COALESCE(f.language, ''), s.kind IN ('Constant', 'Variant'),
                    s.kind = 'Interface' AND COALESCE(f.language, '') = 'ruby' FROM symbols s
             JOIN files f ON f.path = s.file WHERE s.name = ?1 ORDER BY s.file, s.line_start",
        )?;
        let rows = stmt.query_map([name], |r| Ok(Site { file: r.get(0)?, line: r.get(1)?, language: r.get(2)?, value: r.get(3)?, namespace: r.get(4)? }))?;
        rows.collect()
    }

    /// Whether the graph has a symbol named `name` in `file`.
    pub fn has_symbol(&self, name: &str, file: &str) -> rusqlite::Result<bool> {
        self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM symbols WHERE name = ?1 AND file = ?2)",
            [name, file],
            |r| r.get(0),
        )
    }

    /// The language of an indexed file, `None` when the graph does not index it.
    pub fn file_language(&self, file: &str) -> rusqlite::Result<Option<String>> {
        self.db
            .query_row("SELECT COALESCE(language, '') FROM files WHERE path = ?1", [file], |r| r.get(0))
            .optional()
    }

    /// The indexed files a fact may mean by `cited`: that relative path, or files ending with it
    /// after a `/` (`formatting.rs` for `crates/x/src/formatting.rs`).
    pub fn indexed_files_named(&self, cited: &str) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.db.prepare(
            "SELECT path FROM files WHERE path = ?1 OR substr(path, -length(?1) - 1) = '/' || ?1 ORDER BY path",
        )?;
        let rows = stmt.query_map([cited], |r| r.get(0))?;
        rows.collect()
    }

    /// Whether the graph is current for `file` (relative to `root`): indexed from the content
    /// now on disk, or absent from both the graph and the disk.
    pub fn is_file_fresh(&self, file: &str, root: &Path) -> rusqlite::Result<bool> {
        let row: Option<(Option<String>, Option<i64>)> = self
            .db
            .query_row("SELECT hash, last_parsed FROM files WHERE path = ?1", [file], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let path = root.join(file);
        Ok(match row {
            Some((hash, parsed)) => matches_disk(&path, &hash.unwrap_or_default(), parsed),
            None => !path.exists(),
        })
    }
}

/// Whether the file on disk is the one the graph indexed: same content hash. Rows written
/// before `files.hash` was filled fall back to "not modified since `last_parsed`".
fn matches_disk(path: &Path, hash: &str, last_parsed: Option<i64>) -> bool {
    if !hash.is_empty() {
        return std::fs::read_to_string(path).is_ok_and(|c| FileHashCache::hash(&c) == hash);
    }
    let modified = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    matches!((modified, last_parsed), (Some(m), Some(t)) if m.as_secs() as i64 <= t)
}

#[cfg(test)]
mod tests {
    use super::{contains_word, fingerprint, line_fingerprint, symbol_body};

    #[test]
    fn symbol_body_cuts_like_the_builder_and_never_panics() {
        let lines = ["a", "b", "c"];
        assert_eq!(symbol_body(&lines, 2, 3), "b\nc");
        assert_eq!(symbol_body(&lines, 3, 9), "c");
        assert_eq!(symbol_body(&lines, 5, 2), "");
    }

    #[test]
    fn line_fingerprint_covers_whole_word_lines_only() {
        let text = "pub const LIMIT: usize = 5;\nlet x = LIMIT * 2;\nconst LIMIT_MAX: usize = 9;\n";
        let both = line_fingerprint(text, "LIMIT").unwrap();
        assert_eq!(both, fingerprint("pub const LIMIT: usize = 5;\nlet x = LIMIT * 2;"));
        assert_ne!(line_fingerprint(&text.replace("= 5", "= 10"), "LIMIT").unwrap(), both);
        assert_eq!(line_fingerprint(&text.replace("= 9", "= 10"), "LIMIT").unwrap(), both, "LIMIT_MAX is another word");
        assert_eq!(line_fingerprint(text, "MISSING"), None);
        assert!(contains_word("a::b(x)", "b") && !contains_word("abc", "b") && !contains_word("x", ""));
    }

    #[test]
    fn is_16_hex_chars() {
        let f = fingerprint("fn a() {}");
        assert_eq!(f.len(), 16);
        assert!(f.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn ignores_crlf_trailing_spaces_blank_lines_and_common_indent() {
        let base = fingerprint("fn a() {\n    x();\n}");
        assert_eq!(fingerprint("fn a() {\r\n    x();\r\n}"), base);
        assert_eq!(fingerprint("fn a() {   \n    x();  \n}\n"), base);
        assert_eq!(fingerprint("fn a() {\n\n    x();\n\n}"), base);
        assert_eq!(fingerprint("    fn a() {\n        x();\n    }"), base);
    }

    #[test]
    fn relative_indentation_and_content_count() {
        let dedented = fingerprint("def f(x):\n    if x:\n        y = 1\n    return 1");
        let kept = fingerprint("def f(x):\n    if x:\n        y = 1\n        return 1");
        assert_ne!(dedented, kept);
        assert_ne!(fingerprint("const LIMIT: usize = 5;"), fingerprint("const LIMIT: usize = 10;"));
    }

    #[test]
    fn tabs_versus_spaces_differ_and_mixed_indent_is_safe() {
        assert_ne!(fingerprint("a {\n\tb\n}"), fingerprint("a {\n    b\n}"));
        assert_eq!(fingerprint("\t  a\n\t  b"), fingerprint("a\nb"));
        assert_eq!(fingerprint("\u{3000}a\n\u{3000} b"), fingerprint("a\n b"));
    }
}
