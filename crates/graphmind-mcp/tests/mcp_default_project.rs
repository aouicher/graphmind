//! The project of a call without `project`: `CLAUDE_PROJECT_DIR`, then the client's roots (an
//! error when they are in several projects), then the server's working directory; and an
//! actionable error when none of them is a registered project.

use graphmind_mcp::handlers::dispatch_tool;
use graphmind_mcp::server::GraphmindServer;
use rmcp::ServiceExt;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

// HOME, the environment, the working directory and the client roots are process-wide.
static TEST_LOCK: Mutex<()> = Mutex::new(());

struct Env {
    alpha: PathBuf,
    beta: PathBuf,
    outside: PathBuf,
}

impl Drop for Env {
    fn drop(&mut self) {
        graphmind_mcp::set_client_roots(Vec::new());
        unsafe { std::env::remove_var("CLAUDE_PROJECT_DIR") };
        let _ = std::env::set_current_dir(env!("CARGO_MANIFEST_DIR"));
    }
}

/// Registered projects `alpha` and `beta` (no graphs built), a directory in neither, and a
/// working directory in the latter.
fn with_env(f: impl FnOnce(&Env)) {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = tempfile::tempdir().unwrap();
    let home_path = home.path().canonicalize().unwrap();
    let dir = |name: &str| {
        let d = home_path.join(name);
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    let env = Env { alpha: dir("alpha"), beta: dir("beta"), outside: dir("outside") };
    let project = |slug: &str, path: &Path| json!({
        "slug": slug, "path": path.to_str().unwrap(), "last_build": null, "languages": [],
        "registered": "2024-01-01T00:00:00Z", "auto_watch": false, "exclude": []
    });
    let config = json!({
        "version": "1",
        "projects": { "alpha": project("alpha", &env.alpha), "beta": project("beta", &env.beta) },
        "global_exclude": [],
        "defaults": { "embedding_model": "minilm", "watch_debounce": 2000, "max_depth": 5, "exclude_tests": true },
        "mcp": { "transport": "stdio", "http_port": 37378, "restrict_to_projects": null }
    });
    std::fs::create_dir_all(home_path.join(".graphmind/memory")).unwrap();
    std::fs::write(home_path.join(".graphmind/config.json"), config.to_string()).unwrap();
    unsafe {
        std::env::set_var("HOME", &home_path);
        std::env::remove_var("CLAUDE_PROJECT_DIR");
    }
    graphmind_mcp::set_client_roots(Vec::new());
    std::env::set_current_dir(&env.outside).unwrap();
    f(&env);
}

fn context(args: Value) -> Value {
    dispatch_tool("gm_context", &args)
}

fn text(v: &Value) -> String {
    v["content"][0]["text"].as_str().unwrap_or("").to_string()
}

fn project_of(v: &Value) -> Option<String> {
    let t = text(v);
    let rest = t.split("\"project\": \"").nth(1)?;
    Some(rest.split('"').next()?.to_string())
}

fn roots(dirs: &[&Path]) {
    graphmind_mcp::set_client_roots(dirs.iter().map(|d| d.to_string_lossy().to_string()).collect());
}

/// Resolves a call without `project` with this working directory, `CLAUDE_PROJECT_DIR` and roots.
fn default_project(cwd: &Path, env: Option<&Path>, root_dirs: &[&Path]) -> Option<String> {
    std::env::set_current_dir(cwd).unwrap();
    match env {
        Some(dir) => unsafe { std::env::set_var("CLAUDE_PROJECT_DIR", dir) },
        None => unsafe { std::env::remove_var("CLAUDE_PROJECT_DIR") },
    }
    roots(root_dirs);
    project_of(&context(json!({})))
}

/// `outside` is in no project: a case that names it as the working directory proves the
/// working directory is not consulted.
#[test]
fn the_default_project_follows_env_then_roots_then_working_directory() {
    with_env(|e| {
        let cases: [(&Path, Option<&Path>, Vec<&Path>, &str); 4] = [
            (&e.alpha, None, vec![], "alpha"),
            (&e.alpha, Some(&e.beta), vec![], "beta"),
            (&e.outside, Some(&e.alpha), vec![&e.beta, &e.alpha], "alpha"),
            (&e.outside, Some(&e.outside), vec![&e.outside, &e.beta, &e.beta], "beta"),
        ];
        for (cwd, env, root_dirs, expected) in cases {
            assert_eq!(default_project(cwd, env, &root_dirs).as_deref(), Some(expected), "{cwd:?} {env:?} {root_dirs:?}");
        }
    });
}

#[test]
fn roots_in_several_projects_without_the_env_are_ambiguous() {
    with_env(|env| {
        std::env::set_current_dir(&env.alpha).unwrap();
        roots(&[&env.beta, &env.alpha]);
        let resp = context(json!({}));
        assert!(resp["isError"].as_bool().unwrap_or(false), "{resp}");
        let msg = text(&resp);
        for dir in [&env.alpha, &env.beta] {
            assert!(msg.contains(dir.to_str().unwrap()), "{msg}");
        }
        assert!(msg.contains("project=<absolute path"), "{msg}");
        assert_eq!(project_of(&context(json!({ "project": "alpha" }))).as_deref(), Some("alpha"));
    });
}

#[test]
fn an_explicit_project_beats_every_default() {
    with_env(|env| {
        roots(&[&env.beta]);
        assert_eq!(project_of(&context(json!({ "project": "alpha" }))).as_deref(), Some("alpha"));
    });
}

#[test]
fn nothing_resolving_is_an_actionable_error() {
    with_env(|env| {
        roots(&[&env.outside]);
        unsafe { std::env::set_var("CLAUDE_PROJECT_DIR", &env.outside) };
        for tool in ["gm_context", "gm_status", "gm_search", "gm_fn"] {
            let resp = dispatch_tool(tool, &json!({ "query": "createFunding", "symbol": "createFunding" }));
            assert!(resp["isError"].as_bool().unwrap_or(false), "{tool}: {resp}");
            let msg = text(&resp);
            assert!(msg.contains(env.outside.to_str().unwrap()), "{tool} names the working directory: {msg}");
            assert!(msg.contains("project=<absolute path") && msg.contains("alpha, beta"), "{tool}: {msg}");
        }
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
fn a_root_that_is_an_unregistered_worktree_resolves_to_its_repo() {
    with_env(|env| {
        std::fs::write(env.alpha.join("a.ts"), "export const a = 1;\n").unwrap();
        git(&env.alpha, &["init", "-q"]);
        git(&env.alpha, &["add", "."]);
        git(&env.alpha, &["commit", "-q", "-m", "init"]);
        let worktree = env.alpha.join(".claude/worktrees/wt");
        git(&env.alpha, &["worktree", "add", "-q", worktree.to_str().unwrap()]);
        roots(&[&worktree]);
        let resp = context(json!({}));
        assert!(!resp["isError"].as_bool().unwrap_or(false), "{resp}");
        let slug = project_of(&resp).unwrap();
        assert_ne!(slug, "alpha", "the worktree is its own project: {resp}");
        assert!(text(&resp).contains(worktree.canonicalize().unwrap().to_str().unwrap()), "{resp}");
    });
}

/// A client that advertises `roots` is asked for them after `initialized`, and a tool call
/// then resolves to the project they name.
#[test]
fn the_server_asks_a_roots_client_for_its_roots() {
    with_env(|env| {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let (client_io, server_io) = tokio::io::duplex(1 << 16);
            let (server_rx, server_tx) = tokio::io::split(server_io);
            let server = tokio::spawn(async move {
                let running = GraphmindServer.serve((server_rx, server_tx)).await.unwrap();
                running.waiting().await
            });
            let (rx, mut tx) = tokio::io::split(client_io);
            let mut lines = BufReader::new(rx).lines();
            let line = |v: Value| format!("{v}\n");
            let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":"2025-06-18","capabilities":{"roots":{"listChanged":true}},
                "clientInfo":{"name":"t","version":"1"}}});
            tx.write_all(line(init).as_bytes()).await.unwrap();
            let reply: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(reply["id"], 1, "{reply}");
            tx.write_all(line(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).as_bytes()).await.unwrap();
            let request: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(request["method"], "roots/list", "{request}");
            let uri = format!("file://{}", env.beta.to_str().unwrap());
            let roots = json!({"jsonrpc":"2.0","id":request["id"],"result":{"roots":[{"uri":uri}]}});
            tx.write_all(line(roots).as_bytes()).await.unwrap();
            // The roots are stored by a task spawned after `initialized`: ask until it has run.
            let mut body = String::new();
            for id in 2..60 {
                let call = json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"gm_context","arguments":{}}});
                tx.write_all(line(call).as_bytes()).await.unwrap();
                let resp: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                body = resp["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
                if body.contains("\"project\": \"beta\"") {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            assert!(body.contains("\"project\": \"beta\""), "{body}");
            server.abort();
        });
    });
}

/// A git repo at `dir` with a worktree under it.
fn repo_with_worktree(dir: &Path) -> PathBuf {
    std::fs::write(dir.join("a.ts"), "export const a = 1;\n").unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "init"]);
    let worktree = dir.join(".claude/worktrees/wt");
    git(dir, &["worktree", "add", "-q", worktree.to_str().unwrap()]);
    worktree
}

#[test]
fn an_unregistered_worktree_root_wins_over_its_primary_in_both_orders() {
    with_env(|env| {
        let worktree = repo_with_worktree(&env.alpha);
        let first = default_project(&env.outside, None, &[&worktree, &env.alpha]);
        let second = default_project(&env.outside, None, &[&env.alpha, &worktree]);
        assert_eq!(first, second);
        assert_ne!(first.as_deref(), Some("alpha"), "the worktree answers: {first:?}");
    });
}

#[test]
fn a_registered_root_and_an_unregistered_worktree_of_another_project_are_ambiguous() {
    with_env(|env| {
        let beta_worktree = repo_with_worktree(&env.beta);
        roots(&[&env.alpha, &beta_worktree]);
        let resp = context(json!({}));
        assert!(resp["isError"].as_bool().unwrap_or(false), "{resp}");
        assert!(text(&resp).contains(beta_worktree.to_str().unwrap()), "{resp}");
        assert!(graphmind_config::Registry::list().iter().all(|p| p.primary.is_none()));
    });
}

/// Registers `worktree` (a worktree of `alpha`) by resolving it, as a tool call does.
fn linked_worktree_of_alpha(env: &Env) -> PathBuf {
    let worktree = repo_with_worktree(&env.alpha);
    let slug = graphmind_config::resolve_path(worktree.to_str().unwrap()).unwrap();
    assert_ne!(slug, "alpha");
    worktree
}

#[test]
fn a_worktree_and_its_primary_give_the_same_answer_in_both_root_orders() {
    with_env(|env| {
        let worktree = linked_worktree_of_alpha(env);
        let answers: Vec<_> = [[worktree.as_path(), env.alpha.as_path()], [env.alpha.as_path(), worktree.as_path()]]
            .iter()
            .map(|dirs| default_project(&env.outside, None, dirs))
            .collect();
        assert_eq!(answers[0], answers[1]);
        assert_ne!(answers[0].as_deref(), Some("alpha"), "the worktree wins: {answers:?}");
    });
}

#[test]
fn unregistered_worktrees_of_two_projects_are_ambiguous_and_neither_is_linked() {
    with_env(|env| {
        let alpha_wt = repo_with_worktree(&env.alpha);
        let beta_wt = repo_with_worktree(&env.beta);
        roots(&[&alpha_wt, &beta_wt]);
        let resp = context(json!({}));
        assert!(resp["isError"].as_bool().unwrap_or(false), "{resp}");
        assert!(graphmind_config::Registry::list().iter().all(|p| p.primary.is_none()));
    });
}

#[test]
fn a_project_nested_in_another_registered_project_is_not_a_second_candidate() {
    with_env(|env| {
        let nested = env.alpha.join("packages/ui");
        std::fs::create_dir_all(&nested).unwrap();
        let mut config: Value = serde_json::from_str(&std::fs::read_to_string(config_path()).unwrap()).unwrap();
        config["projects"]["ui"] = json!({
            "slug": "ui", "path": nested.to_str().unwrap(), "last_build": null, "languages": [],
            "registered": "2024-01-01T00:00:00Z", "auto_watch": false, "exclude": []
        });
        std::fs::write(config_path(), config.to_string()).unwrap();
        assert_eq!(default_project(&env.outside, None, &[&nested, &env.alpha]).as_deref(), Some("alpha"));
    });
}

fn config_path() -> PathBuf {
    Path::new(&std::env::var("HOME").unwrap()).join(".graphmind/config.json")
}
