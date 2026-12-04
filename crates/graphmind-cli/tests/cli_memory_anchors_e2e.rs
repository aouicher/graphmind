//! Anchored facts through the CLI: a fact whose code changed is flagged in `memory list` and
//! `memory check` until it is confirmed.

mod common;
use common::CliTestEnv;

const SOURCE: &str = "pub fn handle_query(n: u32) -> u32 {\n    n + 1\n}\n";

#[test]
fn a_changed_anchor_is_flagged_in_list_and_check_until_confirmed() {
    let env = CliTestEnv::new();
    let project = env.home.path().join("proj");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/lib.rs"), SOURCE).unwrap();
    env.run_ok(&["register", project.to_str().unwrap(), "--slug", "anchored"]);
    env.run_ok(&["build", "anchored"]);

    let added = env.run_ok(&["memory", "add", "`handle_query` adds one", "--slug", "anchored", "--type", "decision"]);
    assert!(added.contains("Anchored: handle_query (src/lib.rs)"), "{added}");
    let id = added.split("Memory added: ").nth(1).unwrap()[..8].to_string();
    let list = || env.run_ok(&["memory", "list", "--slug", "anchored", "--max-chars", "120"]);
    assert!(!list().contains('⚠'));
    assert!(env.run_ok(&["memory", "check", "--slug", "anchored"]).contains("0 of 1 anchored facts"));

    std::fs::write(project.join("src/lib.rs"), SOURCE.replace("n + 1", "n + 2")).unwrap();
    env.run_ok(&["build", "anchored"]);
    let line = list();
    assert!(line.contains("`handle_query` adds one ⚠ changed: handle_query"), "{line}");
    let check = env.run_ok(&["memory", "check", "--slug", "anchored"]);
    assert!(check.contains("⚠ changed: handle_query (src/lib.rs)") && check.contains("1 of 1 anchored facts"), "{check}");

    let confirmed = env.run_ok(&["memory", "update", &id, "--confirm", "--slug", "anchored"]);
    assert!(confirmed.contains("Confirmed: handle_query"), "{confirmed}");
    assert!(!list().contains('⚠'));
    assert!(env.run_ok(&["memory", "check", "--slug", "anchored"]).contains("0 of 1 anchored facts"));

    // Text that fits in --max-chars stays within it once the suffix is added (cut with `…`, no pointer).
    let fits = format!("`handle_query` {}", "w".repeat(80));
    env.run_ok(&["memory", "add", &fits, "--slug", "anchored"]);
    std::fs::write(project.join("src/lib.rs"), SOURCE.replace("n + 1", "n + 3")).unwrap();
    let behind = env.run_ok(&["memory", "check", "--slug", "anchored"]);
    assert!(behind.contains("2 anchor(s) not judged yet"), "the graph is behind the file: {behind}");
    env.run_ok(&["build", "anchored"]);
    let flagged = env.run_ok(&["memory", "list", "--slug", "anchored", "--max-chars", "100"]);
    let line = flagged.lines().find(|l| l.contains("www") && l.contains('⚠')).expect(&flagged);
    let shown = line.split("] ").nth(1).unwrap();
    assert!(shown.chars().count() <= 100 && !shown.contains("(cut"), "{shown}");
}
