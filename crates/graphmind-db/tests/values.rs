//! Constants and enum variants are symbols, without taking edges that belong elsewhere: a call or an
//! import that names no project code (`Ok(..)`, `std::fs::{File}`, a TypeScript package import) never
//! lands on a value of the same name.

use graphmind_db::builder::{BuildOptions, GraphBuilder};

const STATUS: &str = r#"pub enum Status {
    Ok,
    File(u8),
}

pub const LIMIT: usize = 3;

pub fn make() -> Status {
    Status::File(LIMIT as u8)
}
"#;
const API: &str = r#"use std::fs::{self, File};
use crate::status::{LIMIT};

pub fn load() -> Result<usize, ()> {
    Ok(LIMIT)
}
"#;

/// Builds a project made of `files` and returns its graph, with the directory that holds it.
fn build(files: &[(&str, &str)]) -> (tempfile::TempDir, rusqlite::Connection) {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("proj");
    for (path, text) in files {
        let path = project.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let db = dir.path().join("graph.db");
    let cache = dir.path().join("cache");
    let mut builder = GraphBuilder::new(db.to_str().unwrap(), cache.to_str().unwrap());
    builder.build(project.to_str().unwrap(), &BuildOptions { full: true, ..Default::default() });
    let conn = rusqlite::Connection::open(&db).unwrap();
    (dir, conn)
}

/// Every edge as `file: from kind to`.
fn edges(conn: &rusqlite::Connection) -> Vec<String> {
    conn.prepare(
        "SELECT e.file || ': ' || f.name || ' ' || e.kind || ' ' || t.name FROM edges e
         JOIN symbols f ON f.id = e.from_id JOIN symbols t ON t.id = e.to_id ORDER BY 1",
    )
    .unwrap()
    .query_map([], |r| r.get(0))
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

#[test]
fn values_get_their_own_edges_and_steal_none() {
    let (_dir, conn) = build(&[("src/status.rs", STATUS), ("src/api.rs", API)]);
    let kinds: Vec<(String, String)> = conn
        .prepare("SELECT name, kind FROM symbols WHERE file = 'src/status.rs' ORDER BY line_start")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let expected = [("Status", "Type"), ("Ok", "Variant"), ("File", "Variant"), ("LIMIT", "Constant"), ("make", "Function")];
    assert_eq!(kinds, expected.map(|(n, k)| (n.to_string(), k.to_string())));

    let edges = edges(&conn);
    assert!(edges.contains(&"src/status.rs: make calls File".to_string()), "{edges:?}");
    assert!(edges.contains(&"src/api.rs: load imports LIMIT".to_string()), "{edges:?}");
    assert!(!edges.iter().any(|e| e.ends_with(" Ok") || e.ends_with("imports File")), "{edges:?}");
}

#[test]
fn an_unresolved_import_never_lands_on_a_constant_of_another_language() {
    let guard = "class Guard\n  Check = Struct.new(:ok)\nend\n";
    let icon = "import { Check } from '@ui/icons';\n\nexport function icon() {\n  return Check;\n}\n";
    let (_dir, conn) = build(&[("app/guard.rb", guard), ("app/icon.ts", icon)]);
    let edges = edges(&conn);
    assert!(!edges.iter().any(|e| e.ends_with(" Check")), "{edges:?}");
}
