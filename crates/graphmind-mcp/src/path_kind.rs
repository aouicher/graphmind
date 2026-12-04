//! Which indexed paths are tests or documentation.

/// A test file (by directory or name) or a documentation file.
pub(crate) fn is_test_or_doc(path: &str) -> bool {
    let lower = path.to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let doc_ext = [".md", ".mdx", ".txt", ".rst", ".adoc"].iter().any(|e| name.ends_with(e));
    let test_dir = lower
        .split('/')
        .any(|seg| matches!(seg, "tests" | "test" | "__tests__" | "spec" | "specs" | "__mocks__"));
    let test_name = name.starts_with("test_")
        || [".test.", ".spec.", "_test.", "_spec."].iter().any(|m| name.contains(m));
    doc_ext || test_dir || test_name
}
