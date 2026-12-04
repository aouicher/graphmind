//! gm_search and gm_listeners search the project of the server's working directory unless
//! `project` says otherwise. They never fan out over the other projects unless `project="*"`.

use graphmind_mcp::handlers::dispatch_tool;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;

// HOME and the working directory are process-wide.
static TEST_LOCK: Mutex<()> = Mutex::new(());

fn text(v: &Value) -> String {
    v["content"][0]["text"].as_str().unwrap_or("").to_string()
}

fn write(root: &Path, file: &str, body: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn build(home: &Path, slug: &str, root: &Path) {
    let graph_dir = home.join(".graphmind/graphs").join(slug);
    std::fs::create_dir_all(graph_dir.join("cache")).unwrap();
    let mut builder = graphmind_db::builder::GraphBuilder::new(
        graph_dir.join("graph.db").to_str().unwrap(),
        graph_dir.join("cache").to_str().unwrap(),
    );
    builder.build(root.to_str().unwrap(), &graphmind_db::builder::BuildOptions { full: true, ..Default::default() });
}

/// Two registered, built projects: `alpha` (with a generated GraphQL file) and `beta`. The
/// working directory is alpha's while `f` runs.
fn with_two_projects(f: impl FnOnce(&Path, &Path)) {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = tempfile::tempdir().unwrap();
    let home_path = home.path().canonicalize().unwrap();
    let alpha = home_path.join("alpha");
    let beta = home_path.join("beta");
    write(&alpha, "src/funding.ts", "export function createFunding(\n  amount: number,\n  currency: string,\n  options: { instant: boolean; note: string },\n): string {\n  return validateFunding(amount) ? currency : '';\n}\n\nexport function validateFunding(amount: number): boolean {\n  return amount > 0;\n}\n");
    write(&alpha, "src/graphql/generated.ts", "export type CreateFundingMutation = { id: string };\nexport type CreateFundingMutationVariables = { amount: number };\nexport function createFundingDocument(): string {\n  return '';\n}\n");
    write(&beta, "src/report.ts", "export function createFundingReport(): string {\n  return '';\n}\n\nexport function onFundingCreated(): void {}\n");
    let project = |slug: &str, path: &Path| json!({
        "slug": slug, "path": path.to_str().unwrap(), "last_build": null, "languages": [],
        "registered": "2024-01-01T00:00:00Z", "auto_watch": false, "exclude": []
    });
    let config = json!({
        "version": "1",
        "projects": { "alpha": project("alpha", &alpha), "beta": project("beta", &beta) },
        "global_exclude": [],
        "defaults": { "embedding_model": "minilm", "watch_debounce": 2000, "max_depth": 5, "exclude_tests": true },
        "mcp": { "transport": "stdio", "http_port": 37378, "restrict_to_projects": null }
    });
    std::fs::create_dir_all(home_path.join(".graphmind/memory")).unwrap();
    std::fs::write(home_path.join(".graphmind/config.json"), config.to_string()).unwrap();
    unsafe { std::env::set_var("HOME", &home_path) };
    build(&home_path, "alpha", &alpha);
    build(&home_path, "beta", &beta);
    // Back to a directory that outlives the test, even when it fails: alpha is deleted with HOME.
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(env!("CARGO_MANIFEST_DIR"));
        }
    }
    let _restore = Restore;
    std::env::set_current_dir(&alpha).unwrap();
    f(&alpha, &beta);
}

#[test]
fn search_stays_in_the_servers_project() {
    with_two_projects(|_, _| {
        let out = text(&dispatch_tool("gm_search", &json!({ "query": "createFunding", "limit": 30 })));
        assert!(out.contains("src/funding.ts"), "{out}");
        assert!(!out.contains("src/report.ts"), "beta's symbols leak into alpha's search: {out}");
        assert!(!out.contains("[alpha]"), "one project needs no header: {out}");
    });
}

#[test]
fn generated_code_comes_last() {
    with_two_projects(|_, _| {
        let out = text(&dispatch_tool("gm_search", &json!({ "query": "createFunding", "limit": 30 })));
        let written = out.find("src/funding.ts").expect(&out);
        let generated = out.find("generated.ts").expect(&out);
        assert!(written < generated, "{out}");
    });
}

#[test]
fn listeners_answer_without_a_project() {
    with_two_projects(|_, _| {
        let resp = dispatch_tool("gm_listeners", &json!({ "event": "funding_created" }));
        assert!(!resp.get("isError").and_then(Value::as_bool).unwrap_or(false), "{resp}");
        let resp = dispatch_tool("gm_listeners", &json!({ "event": "funding_created", "project": "*" }));
        assert!(!resp.get("isError").and_then(Value::as_bool).unwrap_or(false), "{resp}");
    });
}

#[test]
fn star_searches_every_project() {
    with_two_projects(|_, _| {
        let out = text(&dispatch_tool("gm_search", &json!({ "query": "createFunding", "project": "*" })));
        assert!(out.contains("src/funding.ts") && out.contains("src/report.ts"), "{out}");
        assert!(out.contains("[alpha]") && out.contains("[beta]"), "{out}");
    });
}

#[test]
fn no_match_here_does_not_fan_out() {
    with_two_projects(|_, _| {
        let out = text(&dispatch_tool("gm_search", &json!({ "query": "createFundingReport" })));
        assert!(!out.contains("src/report.ts"), "{out}");
        assert!(out.contains("no match in alpha") && out.contains("project=\"*\""), "{out}");
        let out = text(&dispatch_tool("gm_fn", &json!({ "symbol": "createFundingReport" })));
        assert!(!out.contains("src/report.ts") && out.contains("not found in alpha"), "{out}");
        let out = text(&dispatch_tool("gm_fn", &json!({ "symbol": "createFundingReport", "project": "*" })));
        assert!(out.contains("src/report.ts"), "{out}");
    });
}

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn unregistered_worktree_resolves_to_its_repo_not_every_project() {
    with_two_projects(|alpha, _| {
        git(alpha, &["init", "-q"]);
        git(alpha, &["add", "."]);
        git(alpha, &["commit", "-q", "-m", "init"]);
        let worktree = alpha.join(".claude/worktrees/wt");
        git(alpha, &["worktree", "add", "-q", worktree.to_str().unwrap()]);
        std::env::set_current_dir(&worktree).unwrap();
        for query in ["createFunding", "createFundingReport"] {
            let out = text(&dispatch_tool("gm_search", &json!({ "query": query, "limit": 30 })));
            assert!(!out.contains("src/report.ts") && !out.contains("[beta]"), "{query}: beta leaks into the worktree's search: {out}");
        }
        let out = text(&dispatch_tool("gm_search", &json!({ "query": "createFunding" })));
        assert!(out.contains("src/funding.ts"), "{out}");
    });
}

#[test]
fn outside_every_project_is_an_error_not_a_fan_out() {
    with_two_projects(|alpha, _| {
        let outside = alpha.parent().unwrap().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::env::set_current_dir(&outside).unwrap();
        for (tool, args) in [
            ("gm_search", json!({ "query": "createFunding" })),
            ("gm_listeners", json!({ "event": "funding_created" })),
            ("gm_fn", json!({ "symbol": "createFunding" })),
            ("gm_query", json!({ "symbol": "createFunding" })),
        ] {
            let resp = dispatch_tool(tool, &args);
            assert!(resp.get("isError").and_then(Value::as_bool).unwrap_or(false), "{tool}: {resp}");
            assert!(text(&resp).contains("No project matches") && text(&resp).contains("alpha, beta"), "{tool}: {resp}");
        }
    });
}

#[test]
fn the_limit_is_for_the_whole_answer() {
    with_two_projects(|_, _| {
        let out = text(&dispatch_tool("gm_search", &json!({ "query": "createFunding", "project": "*", "limit": 2 })));
        let hits = out.lines().filter(|l| l.starts_with("  ") && l.contains(" [")).count();
        assert_eq!(hits, 2, "{out}");
        assert!(out.contains("first 2 matches"), "{out}");
    });
}

#[test]
fn a_multi_line_signature_takes_one_line() {
    with_two_projects(|_, _| {
        let out = text(&dispatch_tool("gm_search", &json!({ "query": "createFunding", "project": "alpha" })));
        let line = out.lines().position(|l| l.contains("createFunding [")).expect(&out);
        let next: Vec<&str> = out.lines().skip(line + 1).take(2).collect();
        assert!(next[0].trim_start().starts_with('(') && next[0].contains("amount") && next[0].contains("options"), "{out}");
        assert!(!next[1].trim_start().starts_with("currency"), "{out}");
    });
}
