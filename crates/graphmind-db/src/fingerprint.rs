//! Content fingerprint of a code body (rule v1), shared by the memory anchors: computed on the
//! working-tree text when a fact is saved and on `symbols.content` when it is recalled. Both
//! paths call this one function, so the same code always gives the same fingerprint.

use sha2::{Digest, Sha256};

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

/// Longest common prefix of two whitespace runs (byte-wise: they are ASCII or the same chars).
fn common_prefix<'a>(a: &'a str, b: &str) -> &'a str {
    let n = a.char_indices().zip(b.chars()).take_while(|((_, x), y)| x == y).count();
    let end = a.char_indices().nth(n).map_or(a.len(), |(i, _)| i);
    &a[..end]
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
        let inside = fingerprint("def f(x):\n    if x:\n        return 1\n    return 2");
        let outside = fingerprint("def f(x):\n    if x:\n        pass\n    return 1\n    return 2");
        assert_ne!(inside, outside);
        let dedented = fingerprint("def f(x):\n    if x:\n        y = 1\n    return 1");
        let kept = fingerprint("def f(x):\n    if x:\n        y = 1\n        return 1");
        assert_ne!(dedented, kept);
        assert_ne!(fingerprint("const LIMIT: usize = 5;"), fingerprint("const LIMIT: usize = 10;"));
    }

    #[test]
    fn tabs_versus_spaces_differ() {
        assert_ne!(fingerprint("a {\n\tb\n}"), fingerprint("a {\n    b\n}"));
    }
}
