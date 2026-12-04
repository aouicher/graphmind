//! Output size of the graph tools on a project where a common name matches dozens of symbols:
//! `gm_fn` / `gm_query` cap the matches, and `gm_fn_impact`, `gm_impact`, `gm_cross_query`,
//! `gm_context` and `gm_cycles` answer in compact text instead of JSON embedding source.

use graphmind_mcp::handlers::dispatch_tool;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;

// HOME is process-wide.
static TEST_LOCK: Mutex<()> = Mutex::new(());

const BODY_MARKER: &str = "UNIQUE_BODY_MARKER";

fn text(v: &Value) -> String {
    v["content"][0]["text"].as_str().unwrap_or("").to_string()
}

fn write(root: &Path, file: &str, body: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

/// A built project `big` with 30 `create` functions of ~60 lines, a caller of `target`, and
/// import cycles: a<->b, b<->c (one tangle), x<->y, and one through a test file.
fn with_big_project(f: impl FnOnce()) {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = tempfile::tempdir().unwrap();
    let home_path = home.path().canonicalize().unwrap();
    let root = home_path.join("big");
    let filler = (0..60).map(|i| format!("  const v{i} = {i};")).collect::<Vec<_>>().join("\n");
    for i in 0..30 {
        write(&root, &format!("src/mod{i}.ts"), &format!("export function create(a: number): number {{\n{filler}\n  return a;\n}}\n"));
    }
    write(&root, "src/target.ts", "export function target(): number {\n  return 1;\n}\n");
    write(&root, "src/user.ts", &format!("import {{ target }} from './target';\nexport function useTarget(): number {{\n  const marker = '{BODY_MARKER}';\n  return target() + marker.length;\n}}\n"));
    let cyc = |name: &str, other: &str| {
        format!("import {{ {other}Fn }} from './{other}';\nexport function {name}Fn(): number {{\n  return {other}Fn();\n}}\n")
    };
    for (a, b) in [("a", "b"), ("b", "c"), ("x", "y")] {
        write(&root, &format!("src/{a}.ts"), &cyc(a, b));
        if a != "b" {
            write(&root, &format!("src/{b}.ts"), &cyc(b, a));
        }
    }
    // b calls both a and c.
    write(&root, "src/b.ts", "import { aFn } from './a';\nimport { cFn } from './c';\nexport function bFn(): number {\n  return aFn() + cFn();\n}\n");
    write(&root, "src/c.ts", "import { bFn } from './b';\nexport function cFn(): number {\n  return bFn();\n}\n");
    write(&root, "src/p.ts", "import { tFn } from '../tests/p.test';\nexport function pFn(): number {\n  return tFn();\n}\n");
    write(&root, "tests/p.test.ts", "import { pFn } from '../src/p';\nexport function tFn(): number {\n  return pFn();\n}\n");

    let config = json!({
        "version": "1",
        "projects": { "big": {
            "slug": "big", "path": root.to_str().unwrap(), "last_build": null, "languages": [],
            "registered": "2024-01-01T00:00:00Z", "auto_watch": false, "exclude": []
        } },
        "global_exclude": [],
        "defaults": { "embedding_model": "minilm", "watch_debounce": 2000, "max_depth": 5, "exclude_tests": false },
        "mcp": { "transport": "stdio", "http_port": 37378, "restrict_to_projects": null }
    });
    std::fs::create_dir_all(home_path.join(".graphmind/memory")).unwrap();
    std::fs::write(home_path.join(".graphmind/config.json"), config.to_string()).unwrap();
    unsafe { std::env::set_var("HOME", &home_path) };
    let graph_dir = home_path.join(".graphmind/graphs/big");
    std::fs::create_dir_all(graph_dir.join("cache")).unwrap();
    let mut builder = graphmind_db::builder::GraphBuilder::new(
        graph_dir.join("graph.db").to_str().unwrap(),
        graph_dir.join("cache").to_str().unwrap(),
    );
    builder.build(root.to_str().unwrap(), &graphmind_db::builder::BuildOptions { full: true, ..Default::default() });
    f();
}

#[test]
fn gm_fn_caps_the_matching_symbols() {
    with_big_project(|| {
        let out = text(&dispatch_tool("gm_fn", &json!({ "symbol": "create", "project": "big" })));
        assert_eq!(out.matches("create [Function]").count(), 5, "{out}");
        assert!(out.contains("25 more matching symbols"), "{out}");
        assert!(out.contains("file= or kind="), "{out}");
        assert!(out.len() < 40_000, "{} bytes", out.len());

        let out = text(&dispatch_tool("gm_fn", &json!({ "symbol": "create", "project": "big", "limit": 2 })));
        assert_eq!(out.matches("create [Function]").count(), 2, "{out}");
        assert!(out.contains("28 more matching symbols"), "{out}");

        let out = text(&dispatch_tool("gm_query", &json!({ "symbol": "create", "project": "big" })));
        assert_eq!(out.matches("create [Function]").count(), 5, "{out}");
        assert!(out.contains("25 more matching symbols"), "{out}");
    });
}

#[test]
fn gm_fn_with_file_keeps_the_full_single_match_output() {
    with_big_project(|| {
        let out = text(&dispatch_tool("gm_fn", &json!({ "symbol": "create", "file": "src/mod7.ts", "project": "big" })));
        assert_eq!(out.matches("create [Function]").count(), 1, "{out}");
        assert!(!out.contains("more matching"), "{out}");
        assert!(out.contains("const v59 = 59;"), "{out}");
    });
}

#[test]
fn gm_fn_output_is_size_capped_even_with_a_big_limit() {
    with_big_project(|| {
        let out = text(&dispatch_tool("gm_fn", &json!({ "symbol": "create", "project": "big", "limit": 30 })));
        assert!(out.len() < 41_000, "{} bytes", out.len());
    });
}

#[test]
fn gm_fn_impact_is_compact_text_without_source() {
    with_big_project(|| {
        let out = text(&dispatch_tool("gm_fn_impact", &json!({ "symbol": "target", "project": "big" })));
        assert!(out.starts_with(">> fn_impact target: 1 callers in 1 files"), "{out}");
        assert!(out.contains("useTarget [Function] src/user.ts:2"), "{out}");
        assert!(!out.contains(BODY_MARKER), "source leaked: {out}");
        assert!(serde_json::from_str::<Value>(&out).is_err(), "still JSON: {out}");

        let out = text(&dispatch_tool("gm_fn_impact", &json!({ "symbol": "target", "project": "big", "include_content": true })));
        assert!(out.contains(BODY_MARKER), "{out}");
    });
}

#[test]
fn gm_impact_is_compact_text() {
    with_big_project(|| {
        let out = text(&dispatch_tool("gm_impact", &json!({ "file": "src/target.ts", "project": "big" })));
        assert!(out.starts_with(">> impact src/target.ts (depth 5): 1 files"), "{out}");
        assert!(out.contains("src/user.ts"), "{out}");
    });
}

#[test]
fn gm_cross_query_is_compact_text_and_capped() {
    with_big_project(|| {
        let out = text(&dispatch_tool("gm_cross_query", &json!({ "symbol": "create" })));
        assert!(out.starts_with(">> cross query create: 1 of 1 projects match"), "{out}");
        assert!(out.contains("# big (30 matches)"), "{out}");
        assert_eq!(out.matches("create [Function]").count(), 5, "{out}");
        assert!(out.contains("+25 more matches"), "{out}");
        assert!(!out.contains("const v59"), "source leaked: {out}");

        let out = text(&dispatch_tool("gm_cross_query", &json!({ "symbol": "create", "limit": 1, "include_content": true })));
        assert!(out.contains("const v0 = 0;"), "{out}");
    });
}

#[test]
fn gm_context_is_bounded_text() {
    with_big_project(|| {
        for i in 0..12 {
            let resp = dispatch_tool("gm_memory_add", &json!({
                "content": format!("{i} {}", "long decision text ".repeat(500)),
                "type": "decision",
                "project": "big"
            }));
            assert!(!resp.get("isError").and_then(Value::as_bool).unwrap_or(false), "{resp}");
        }
        let out = text(&dispatch_tool("gm_context", &json!({ "project": "big" })));
        assert!(out.starts_with(">> context [big]"), "{out}");
        assert!(out.contains("Graph: ") && out.contains("symbols"), "{out}");
        assert!(out.contains("Recent memory (10):"), "{out}");
        assert!(out.len() < 8_300, "{} bytes", out.len());
        assert!(serde_json::from_str::<Value>(&out).is_err(), "still JSON: {out}");
    });
}

#[test]
fn gm_cycles_groups_cycles_and_skips_tests() {
    with_big_project(|| {
        let out = text(&dispatch_tool("gm_cycles", &json!({ "project": "big" })));
        assert!(out.contains("src/a.ts -> src/b.ts -> src/a.ts"), "{out}");
        assert!(out.contains("src/b.ts -> src/c.ts -> src/b.ts"), "{out}");
        assert!(out.contains("Tangle of 3 files"), "{out}");
        assert!(out.contains("src/x.ts -> src/y.ts -> src/x.ts"), "{out}");
        assert!(!out.contains("p.test.ts") && !out.contains("src/p.ts"), "{out}");

        let out = text(&dispatch_tool("gm_cycles", &json!({ "project": "big", "include_tests": true })));
        assert!(out.contains("tests/p.test.ts"), "{out}");
    });
}

#[test]
fn limit_zero_still_shows_the_definition_and_the_star_path_is_capped() {
    with_big_project(|| {
        let out = text(&dispatch_tool("gm_fn", &json!({ "symbol": "target", "project": "big", "limit": 0 })));
        assert!(out.contains("target [Function] src/target.ts"), "{out}");
        let out = text(&dispatch_tool("gm_fn", &json!({ "symbol": "create", "project": "*" })));
        assert_eq!(out.matches("create [Function]").count(), 5, "{out}");
        assert!(out.contains("25 more matching symbols"), "{out}");
    });
}
