//! Content fingerprints for memory anchors: computed on the working-tree text when a fact is
//! saved and on `symbols.content` when it is recalled. Both paths call `fingerprint`, so the same
//! code always gives the same fingerprint. It lives here because `graphmind-memory` depends on
//! this crate, and the graph side below needs it.

use crate::cache::FileHashCache;
use crate::queries::GraphQueries;
use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};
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
    use super::fingerprint;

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
