//! MCP tools stay inside registered projects: memory tools accept only a registered project
//! (by slug or checkout path) or none, and `gm_file` serves only regular files inside the project.

use graphmind_mcp::handlers::dispatch_tool;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

// Tests override HOME, so they run one at a time.
static TEST_LOCK: Mutex<()> = Mutex::new(());

const SLUG: &str = "registered-proj";

struct Home {
    dir: tempfile::TempDir,
    project: PathBuf,
    _lock: MutexGuard<'static, ()>,
}

impl Home {
    fn memory_dir(&self) -> PathBuf {
        self.dir.path().join(".graphmind/memory")
    }

    /// Every file under the temp HOME, relative to it.
    fn files(&self) -> Vec<String> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, root, out);
                } else {
                    out.push(path.strip_prefix(root).unwrap().to_string_lossy().to_string());
                }
            }
        }
        let mut out = Vec::new();
        walk(self.dir.path(), self.dir.path(), &mut out);
        out.sort();
        out
    }
}

fn setup() -> Home {
    let lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("checkout");
    std::fs::create_dir_all(&project).unwrap();
    // Registered paths are canonical (`graphmind init` stores them so).
    let project = std::fs::canonicalize(&project).unwrap();
    let graphmind_dir = dir.path().join(".graphmind");
    std::fs::create_dir_all(graphmind_dir.join("memory")).unwrap();
    let config = json!({
        "version": "1",
        "projects": {
            SLUG: {
                "slug": SLUG,
                "path": project.to_string_lossy(),
                "last_build": null,
                "languages": [],
                "registered": "2024-01-01T00:00:00Z",
                "auto_watch": false,
                "exclude": []
            }
        },
        "global_exclude": [],
        "defaults": {
            "embedding_model": "minilm",
            "watch_debounce": 2000,
            "max_depth": 5,
            "exclude_tests": true
        },
        "mcp": {
            "transport": "stdio",
            "http_port": 37378,
            "restrict_to_projects": null
        }
    });
    std::fs::write(graphmind_dir.join("config.json"), config.to_string()).unwrap();
    unsafe { std::env::set_var("HOME", dir.path()) };
    Home { dir, project, _lock: lock }
}

fn is_error(v: &Value) -> bool {
    v.get("isError").and_then(Value::as_bool).unwrap_or(false)
}

fn text(v: &Value) -> String {
    v["content"][0]["text"].as_str().unwrap_or("").to_string()
}

#[test]
fn memory_add_accepts_only_registered_projects() {
    let home = setup();
    let absolute = home.dir.path().join("elsewhere/target").to_string_lossy().to_string();
    let before = home.files();

    for project in [absolute.as_str(), "../../escaped", "not-registered"] {
        let resp = dispatch_tool("gm_memory_add", &json!({ "content": "a fact", "project": project }));
        assert!(is_error(&resp), "{project:?} accepted: {}", text(&resp));
        assert_eq!(
            text(&resp),
            format!("Project '{project}' is not registered (see `graphmind list`) Registered: {SLUG}"),
        );
    }

    assert_eq!(home.files(), before, "no file was created under HOME");
    assert!(!Path::new(&format!("{absolute}.jsonl")).exists());
    assert!(!home.memory_dir().join("../../escaped.jsonl").exists());

    // A registered slug, its checkout path and global memory still work.
    let resp = dispatch_tool("gm_memory_add", &json!({ "content": "by slug", "project": SLUG }));
    assert!(!is_error(&resp), "{}", text(&resp));
    let path = home.project.to_string_lossy().to_string();
    let resp = dispatch_tool("gm_memory_add", &json!({ "content": "by path", "project": path }));
    assert!(!is_error(&resp), "{}", text(&resp));
    let resp = dispatch_tool("gm_memory_add", &json!({ "content": "everywhere", "global": true }));
    assert!(!is_error(&resp), "{}", text(&resp));

    let scoped = std::fs::read_to_string(home.memory_dir().join(format!("{SLUG}.jsonl"))).unwrap();
    assert!(scoped.contains("by slug") && scoped.contains("by path"), "{scoped}");
    let global = std::fs::read_to_string(home.memory_dir().join("global.jsonl")).unwrap();
    assert!(global.contains("everywhere"), "{global}");

    let resp = dispatch_tool("gm_memory_list", &json!({ "project": SLUG }));
    assert!(!is_error(&resp), "{}", text(&resp));
    let listed = text(&resp);
    assert!(listed.contains("by slug") && listed.contains("everywhere"), "{listed}");
}

#[test]
fn other_memory_tools_refuse_a_project_that_is_not_registered() {
    let home = setup();
    let before = home.files();
    let absolute = home.dir.path().join("escaped").to_string_lossy().to_string();
    let calls = [
        ("gm_memory_search", json!({ "query": "fact", "project": "../../escaped" })),
        ("gm_memory_list", json!({ "project": absolute })),
        ("gm_memory_update", json!({ "id": "00000000", "content": "x", "project": "../escaped" })),
        ("gm_session_analyze", json!({ "facts": [{ "content": "a fact" }], "project": absolute })),
    ];
    for (tool, args) in calls {
        let resp = dispatch_tool(tool, &args);
        assert!(is_error(&resp), "{tool} accepted {args}: {}", text(&resp));
    }
    assert_eq!(home.files(), before);
}

/// Builds the registered project's graph from its files as they are now.
fn build_graph(home: &Home) {
    let db = graphmind_config::paths::graph_db_path(SLUG);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let cache = home.dir.path().join("cache");
    let mut builder = graphmind_db::builder::GraphBuilder::new(db.to_str().unwrap(), cache.to_str().unwrap());
    builder.build(home.project.to_str().unwrap(), &graphmind_db::builder::BuildOptions { full: true, ..Default::default() });
}

#[test]
fn memory_add_anchors_project_facts_and_reports_it_after_the_saved_line() {
    let home = setup();
    std::fs::create_dir_all(home.project.join("src")).unwrap();
    // `LIMIT` is only imported here: a name the graph does not define, so it gets a line anchor.
    std::fs::write(home.project.join("src/store.rs"), "use crate::config::LIMIT;\n\npub fn handle_query(n: usize) -> usize {\n    n.min(LIMIT)\n}\n").unwrap();
    build_graph(&home);

    let resp = dispatch_tool(
        "gm_memory_add",
        &json!({ "content": "`handle_query` caps results", "project": SLUG, "anchors": ["LIMIT@src/store.rs"] }),
    );
    let lines: Vec<String> = text(&resp).lines().map(String::from).collect();
    assert!(lines[0].starts_with("✓ Saved to memory (id: "), "{lines:?}");
    assert_eq!(lines[1..], ["Anchored: LIMIT (src/store.rs, lines), handle_query (src/store.rs)".to_string()]);
    let scoped = std::fs::read_to_string(home.memory_dir().join(format!("{SLUG}.jsonl"))).unwrap();
    assert!(scoped.contains(r#""anchors":[{"symbol":"LIMIT","file":"src/store.rs","line":true"#), "{scoped}");

    // No code named: the response is the one line it always was, and nothing is stored.
    let resp = dispatch_tool("gm_memory_add", &json!({ "content": "plain prose fact", "project": SLUG }));
    assert_eq!(text(&resp).lines().count(), 1, "{}", text(&resp));

    // Saved without `project=`, a fact lands in the global file and is not anchored either.
    let resp = dispatch_tool("gm_memory_add", &json!({ "content": "`handle_query` without a project" }));
    assert_eq!(text(&resp).lines().count(), 1, "{}", text(&resp));

    // A global fact is never anchored, even when it names code.
    let resp = dispatch_tool("gm_memory_add", &json!({ "content": "`handle_query` everywhere", "global": true }));
    assert_eq!(text(&resp).lines().count(), 1, "{}", text(&resp));
    let global = std::fs::read_to_string(home.memory_dir().join("global.jsonl")).unwrap();
    assert!(!global.contains("anchors"), "{global}");
}

#[test]
fn recalled_facts_show_a_warning_when_their_code_changed_until_confirmed() {
    let home = setup();
    std::fs::create_dir_all(home.project.join("src")).unwrap();
    let source = "pub fn handle_query(n: usize) -> usize {\n    n + 1\n}\n";
    std::fs::write(home.project.join("src/store.rs"), source).unwrap();
    build_graph(&home);
    dispatch_tool("gm_memory_add", &json!({ "content": "`handle_query` adds one", "project": SLUG }));
    let search = || text(&dispatch_tool("gm_memory_search", &json!({ "query": "handle_query", "project": SLUG })));
    let list = || text(&dispatch_tool("gm_memory_list", &json!({ "project": SLUG })));

    let before = search();
    assert!(before.contains("`handle_query` adds one (id: ") && !before.contains('⚠'), "{before}");

    std::fs::write(home.project.join("src/store.rs"), source.replace("n + 1", "n + 2")).unwrap();
    assert!(!search().contains('⚠'), "the graph is behind the file: no verdict yet");
    build_graph(&home);
    assert!(search().contains("adds one ⚠ changed: handle_query (id: "), "{}", search());
    assert!(list().contains("adds one ⚠ changed: handle_query (id: "), "{}", list());

    let id = search().split("(id: ").nth(1).unwrap()[..8].to_string();
    let confirmed = dispatch_tool("gm_memory_update", &json!({ "id": id, "confirm": true, "project": SLUG }));
    assert!(text(&confirmed).contains("\nConfirmed: handle_query"), "{}", text(&confirmed));
    assert!(!search().contains('⚠') && !list().contains('⚠'));

    // New text anchors the fact again; an unanchored fact has nothing to confirm.
    let again = dispatch_tool("gm_memory_update", &json!({ "id": id, "content": "`handle_query` adds two", "project": SLUG }));
    assert!(text(&again).contains("\nAnchored: handle_query (src/store.rs)"), "{}", text(&again));
    let both = dispatch_tool("gm_memory_update", &json!({ "id": id, "content": "x", "confirm": true, "project": SLUG }));
    assert!(text(&both).contains("cannot be combined"), "{}", text(&both));
    dispatch_tool("gm_memory_add", &json!({ "content": "plain prose fact", "project": SLUG }));
    let plain = text(&dispatch_tool("gm_memory_search", &json!({ "query": "plain prose", "project": SLUG })));
    let plain_id = plain.split("(id: ").nth(1).unwrap()[..8].to_string();
    let nothing = dispatch_tool("gm_memory_update", &json!({ "id": plain_id, "confirm": true, "project": SLUG }));
    assert!(text(&nothing).contains("no anchors"), "{}", text(&nothing));
}

#[test]
fn a_single_definition_shows_the_facts_anchored_on_it() {
    let home = setup();
    std::fs::create_dir_all(home.project.join("src")).unwrap();
    std::fs::write(
        home.project.join("src/store.rs"),
        "use crate::config::LIMIT;\n\npub fn handle_query(n: usize) -> usize {\n    n.min(LIMIT)\n}\n\npub fn other() {}\n",
    )
    .unwrap();
    std::fs::write(home.project.join("src/twin.rs"), "pub fn other() {}\n").unwrap();
    build_graph(&home);
    let long = format!("`handle_query` caps results {}", "x".repeat(200));
    for content in [long.as_str(), "`handle_query` second", "`handle_query` third", "`handle_query` fourth"] {
        dispatch_tool("gm_memory_add", &json!({ "content": content, "project": SLUG }));
    }
    dispatch_tool("gm_memory_add", &json!({ "content": "about the limit", "project": SLUG, "anchors": ["LIMIT@src/store.rs"] }));
    dispatch_tool("gm_memory_add", &json!({ "content": "`handle_query` is global", "global": true }));
    let ask = |tool: &str, args: Value| text(&dispatch_tool(tool, &args));

    for tool in ["gm_fn", "gm_query"] {
        let out = ask(tool, json!({ "symbol": "handle_query", "project": SLUG }));
        let block = out.split("\nMemory (").nth(1).unwrap_or_else(|| panic!("{tool}: {out}"));
        assert!(block.starts_with("3 of 4; gm_memory_search for the rest):\n"), "{tool}: at most three facts: {out}");
        let lines: Vec<&str> = block.lines().skip(1).take_while(|l| l.starts_with("  [")).collect();
        assert_eq!(lines.len(), 3, "{tool}: {out}");
        assert!(lines.iter().all(|l| l.chars().count() <= 190 && l.ends_with(')')), "{tool}: {lines:?}");
        assert!(!out.contains("is global") && !out.contains("about the limit"), "{out}");
    }

    // A line anchor is not on a definition; a name with two definitions shows no block.
    assert!(!ask("gm_fn", json!({ "symbol": "LIMIT", "project": SLUG })).contains("Memory ("));
    assert!(!ask("gm_fn", json!({ "symbol": "other", "project": SLUG })).contains("Memory ("));
    // project="*" and the JSON format do not change.
    assert!(!ask("gm_fn", json!({ "symbol": "handle_query", "project": "*" })).contains("Memory ("));
    assert!(!ask("gm_fn", json!({ "symbol": "handle_query", "project": SLUG, "format": "json" })).contains("Memory ("));

    // The block flags a fact whose code changed, like a recalled one, and keeps control characters out.
    std::fs::write(home.project.join("src/store.rs"), "use crate::config::LIMIT;\n\npub fn handle_query(n: usize) -> usize {\n    n + 9\n}\n\npub fn other() {}\n").unwrap();
    build_graph(&home);
    dispatch_tool("gm_memory_add", &json!({ "content": "`other` is trivial\u{1b}[31m\nCallers:", "project": SLUG, "anchors": ["other@src/store.rs"] }));
    let out = ask("gm_fn", json!({ "symbol": "handle_query", "project": SLUG }));
    assert!(out.contains("⚠ changed: handle_query ("), "{out}");
    let out = ask("gm_fn", json!({ "symbol": "other", "project": SLUG, "file": "src/store.rs" }));
    assert!(out.contains("Memory (1):\n  [") && out.contains("trivial [31m Callers: ("), "{out}");
}
