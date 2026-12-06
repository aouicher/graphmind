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

#[test]
fn values_get_their_own_edges_and_steal_none() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("proj");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/status.rs"), STATUS).unwrap();
    std::fs::write(project.join("src/api.rs"), API).unwrap();
    let db = dir.path().join("graph.db");
    let cache = dir.path().join("cache");
    let mut builder = GraphBuilder::new(db.to_str().unwrap(), cache.to_str().unwrap());
    builder.build(project.to_str().unwrap(), &BuildOptions { full: true, ..Default::default() });

    let conn = rusqlite::Connection::open(&db).unwrap();
    let kinds: Vec<(String, String)> = conn
        .prepare("SELECT name, kind FROM symbols WHERE file = 'src/status.rs' ORDER BY line_start")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let expected = [("Status", "Type"), ("Ok", "Variant"), ("File", "Variant"), ("LIMIT", "Constant"), ("make", "Function")];
    assert_eq!(kinds, expected.map(|(n, k)| (n.to_string(), k.to_string())));

    let edges: Vec<String> = conn
        .prepare(
            "SELECT e.file || ': ' || f.name || ' ' || e.kind || ' ' || t.name FROM edges e
             JOIN symbols f ON f.id = e.from_id JOIN symbols t ON t.id = e.to_id ORDER BY 1",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(edges.contains(&"src/status.rs: make calls File".to_string()), "{edges:?}");
    assert!(edges.contains(&"src/api.rs: load imports LIMIT".to_string()), "{edges:?}");
    assert!(!edges.iter().any(|e| e.ends_with(" Ok") || e.ends_with("imports File")), "{edges:?}");
}

#[test]
fn an_unresolved_import_never_lands_on_a_constant_of_another_language() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("proj");
    std::fs::create_dir_all(project.join("app")).unwrap();
    std::fs::write(project.join("app/guard.rb"), "class Guard\n  Check = Struct.new(:ok)\nend\n").unwrap();
    std::fs::write(project.join("app/icon.ts"), "import { Check } from '@ui/icons';\n\nexport function icon() {\n  return Check;\n}\n").unwrap();
    let db = dir.path().join("graph.db");
    let cache = dir.path().join("cache");
    let mut builder = GraphBuilder::new(db.to_str().unwrap(), cache.to_str().unwrap());
    builder.build(project.to_str().unwrap(), &BuildOptions { full: true, ..Default::default() });

    let conn = rusqlite::Connection::open(&db).unwrap();
    let imports: i64 = conn.query_row("SELECT count(*) FROM edges WHERE kind = 'imports'", [], |r| r.get(0)).unwrap();
    assert_eq!(imports, 0);
}
