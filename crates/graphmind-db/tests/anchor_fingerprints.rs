//! Memory anchors fingerprint a symbol from the working tree when a fact is saved and from
//! `symbols.content` when it is recalled. Both must agree for unchanged code: the builder stores
//! the body that `parse_single` finds in the file read from disk, so fingerprinting that stored
//! content equals fingerprinting what `parse_single` finds in the same file now.

use graphmind_db::builder::{BuildOptions, GraphBuilder};
use graphmind_db::fingerprint::fingerprint;
use graphmind_db::queries::GraphQueries;
use std::path::Path;

const SOURCES: &[(&str, &str)] = &[
    ("src/lib.rs", "pub struct Store;\n\nimpl Store {\n    pub fn save(&self, n: u32) -> u32 {\n        let x = n + 1;   \n\n        x * 2\n    }\n}\n\nfn helper() {}\n"),
    ("app/main.py", "class Repo:\n    def save(self, n):\n        if n:\n            return n + 1\n        return 0\n\ndef helper():\n    pass\n"),
    ("web/index.ts", "export class Api {\n  save(n: number): number {\n    return n + 1;\n  }\n}\n\nexport function helper(): void {}\n"),
    ("cmd/main.go", "package main\n\nfunc save(n int) int {\n\treturn n + 1\n}\n\nfunc helper() {}\n"),
    ("win/crlf.rs", "fn save_crlf(n: u32) -> u32 {\r\n    n + 1\r\n}\r\n"),
];

fn build(work: &Path, project: &Path) -> rusqlite::Connection {
    let db_path = work.join("graph.db");
    let cache_dir = work.join("cache");
    std::fs::create_dir_all(&cache_dir).unwrap();
    let mut builder = GraphBuilder::new(db_path.to_str().unwrap(), cache_dir.to_str().unwrap());
    builder.build(project.to_str().unwrap(), &BuildOptions { full: true, ..Default::default() });
    rusqlite::Connection::open(&db_path).unwrap()
}

fn write_project(project: &Path) {
    for (path, text) in SOURCES {
        let full = project.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }
}

#[test]
fn stored_content_fingerprints_like_the_file_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("proj");
    write_project(&project);
    let conn = build(dir.path(), &project);

    let mut stmt = conn
        .prepare("SELECT s.name, s.file, s.content, f.language FROM symbols s JOIN files f ON f.path = s.file")
        .unwrap();
    let rows: Vec<(String, String, String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();

    let mut languages: Vec<&str> = rows.iter().map(|r| r.3.as_str()).collect();
    languages.sort();
    languages.dedup();
    assert_eq!(languages, ["go", "python", "rust", "typescript"], "every language must be indexed");

    for (name, file, content, language) in &rows {
        let full = project.join(file);
        let text = std::fs::read_to_string(&full).unwrap();
        let parsed = graphmind_core::parse_single(full.to_str().unwrap(), &text, language).unwrap();
        let lines: Vec<&str> = text.split('\n').collect();
        let on_disk: Vec<String> = parsed
            .symbols
            .iter()
            .filter(|s| &s.name == name)
            .map(|s| fingerprint(&lines[s.line_start as usize - 1..(s.line_end as usize).min(lines.len())].join("\n")))
            .collect();
        assert!(
            on_disk.contains(&fingerprint(content)),
            "{name} in {file}: stored content fingerprints differently from the file on disk"
        );
    }
    assert!(rows.iter().any(|r| r.0 == "save_crlf"), "CRLF file must be indexed");
}

#[test]
fn symbol_fingerprints_reports_every_definition_and_its_freshness() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("proj");
    write_project(&project);
    let conn = build(dir.path(), &project);
    let q = GraphQueries::new(&conn);

    let defs = q.symbol_fingerprints("helper", &project);
    let files: Vec<&str> = defs.iter().map(|d| d.0.as_str()).collect();
    assert_eq!(files, ["app/main.py", "cmd/main.go", "src/lib.rs", "web/index.ts"]);
    assert!(defs.iter().all(|d| d.2), "freshly built files are fresh: {defs:?}");
    let go = defs.iter().find(|d| d.0 == "cmd/main.go").unwrap();
    assert_eq!(go.1, fingerprint("func helper() {}"));

    // A file modified after the build is not fresh; the others stay fresh.
    let future = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    std::fs::File::options().write(true).open(project.join("src/lib.rs")).unwrap().set_modified(future).unwrap();
    // A deleted file is not fresh either.
    std::fs::remove_file(project.join("web/index.ts")).unwrap();
    let defs = q.symbol_fingerprints("helper", &project);
    let fresh: Vec<(&str, bool)> = defs.iter().map(|d| (d.0.as_str(), d.2)).collect();
    assert_eq!(
        fresh,
        [("app/main.py", true), ("cmd/main.go", true), ("src/lib.rs", false), ("web/index.ts", false)]
    );

    // A row whose content was never written gives no fingerprint and is never fresh.
    conn.execute("UPDATE symbols SET content = NULL WHERE file = 'app/main.py'", []).unwrap();
    let defs = q.symbol_fingerprints("helper", &project);
    let py = defs.iter().find(|d| d.0 == "app/main.py").unwrap();
    assert_eq!((py.1.as_str(), py.2), ("", false));

    assert!(q.symbol_fingerprints("no_such_symbol", &project).is_empty());
}
