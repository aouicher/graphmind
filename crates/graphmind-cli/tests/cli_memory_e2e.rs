mod common;
use common::CliTestEnv;

#[test]
fn memory_add_and_list() {
    let env = CliTestEnv::new();
    env.run_ok(&[
        "memory", "add", "test decision content", "--type", "decision", "--global",
    ]);

    // Global memories: list without --in (no project needed)
    let out = env.run(&["memory", "list"]);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    // Either the content appears directly, or the command exits gracefully
    assert!(
        out.status.success() || !stdout.is_empty(),
        "memory list should run, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("test decision content"),
        "memory list should contain the added entry, got: {stdout}"
    );
}

#[test]
fn memory_add_global_and_list() {
    let env = CliTestEnv::new();
    env.run_ok(&["memory", "add", "global decision here", "--global", "--type", "decision"]);

    // list without a project (will error if not global) — use a raw run
    let out = env.run(&["memory", "list"]);
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    // Should either show the entry or exit gracefully
    assert!(
        out.status.success() || combined.contains("No project"),
        "memory list should run gracefully, combined: {combined}"
    );
}

#[test]
fn memory_search_finds_entry() {
    let env = CliTestEnv::new();
    env.run_ok(&["memory", "add", "JWT auth pattern used everywhere", "--global", "--type", "pattern"]);

    let out = env.run(&["memory", "search", "jwt"]);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "memory search should exit 0, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.to_lowercase().contains("jwt"),
        "memory search should find jwt entry, got: {stdout}"
    );
}

#[test]
fn memory_search_no_results() {
    let env = CliTestEnv::new();
    let out = env.run(&["memory", "search", "xyznonexistentmemory999"]);
    assert!(
        out.status.success(),
        "memory search with no results should exit 0, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn memory_delete_by_id() {
    let env = CliTestEnv::new();
    // Add a memory
    env.run_ok(&["memory", "add", "delete-me content", "--global", "--type", "context"]);

    // List and parse the id (first 8 chars shown in dimmed, full id needed for delete)
    // The output format is: "  <id_prefix> [type] content"
    // We need to find the full id from the JSONL file
    let mem_dir = env.home.path().join(".graphmind").join("memory");
    let global_file = mem_dir.join("global.jsonl");

    // Read the file to find the id
    let content = std::fs::read_to_string(&global_file).unwrap_or_default();
    let id = content
        .lines()
        .filter_map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).ok()?;
            if v["content"].as_str()? == "delete-me content" {
                Some(v["id"].as_str()?.to_string())
            } else {
                None
            }
        })
        .next();

    if let Some(id) = id {
        env.run_ok(&["memory", "delete", &id]);
        // Verify it's gone
        let after = std::fs::read_to_string(&global_file).unwrap_or_default();
        assert!(
            !after.contains("delete-me content"),
            "memory should be deleted, file content: {after}"
        );
    } else {
        // File might not exist yet — just verify add ran ok
        panic!("Could not find memory entry to delete; global.jsonl content: {content}");
    }
}

#[test]
fn memory_add_priority() {
    let env = CliTestEnv::new();
    env.run_ok(&["memory", "add", "critical priority fact", "--global", "--priority"]);

    // Check the JSONL directly
    let mem_dir = env.home.path().join(".graphmind").join("memory");
    let global_file = mem_dir.join("global.jsonl");
    let content = std::fs::read_to_string(&global_file).unwrap_or_default();
    assert!(
        content.contains("critical priority fact"),
        "priority memory should be stored, content: {content}"
    );
    // priority flag should be in the JSON
    let has_priority = content.lines().any(|line| {
        let v: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
        v["content"].as_str() == Some("critical priority fact")
            && v["priority"].as_bool() == Some(true)
    });
    assert!(has_priority, "entry should have priority=true, content: {content}");
}

#[test]
fn memory_add_global_flag() {
    let env = CliTestEnv::new();
    let out = env.run(&["memory", "add", "global fact test", "--global"]);
    assert!(
        out.status.success(),
        "memory add --global should exit 0, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn memory_update_missing_id_fails_clearly() {
    let env = CliTestEnv::new();
    let out = env.run(&["memory", "update", "nope1234", "--content", "x"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no memory entry with that id"));
}

#[test]
fn unknown_memory_type_is_rejected() {
    let env = CliTestEnv::new();
    let out = env.run(&["memory", "add", "a typo'd type", "--global", "--type", "decisions"]);
    assert!(!out.status.success(), "unknown type must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("decision, pattern, convention"), "lists the valid types: {stderr}");
    let list = env.run_ok(&["memory", "list"]);
    assert!(!list.contains("a typo'd type"), "nothing saved: {list}");
}

/// `--max-chars` cuts the text to one line but keeps the tags, which search terms often match.
#[test]
fn memory_search_max_chars_keeps_tags() {
    let env = CliTestEnv::new();
    let long = "y".repeat(200);
    env.run_ok(&["memory", "add", &format!("deploy notes {long}"), "--global", "--tags", "terraform", "staging"]);

    let out = env.run_ok(&["memory", "search", "deploy", "--max-chars", "40"]);
    let line = out.lines().find(|l| l.contains("deploy notes")).unwrap_or_else(|| panic!("entry missing: {out}"));
    assert!(line.contains("(cut;"), "text cut: {line}");
    assert!(line.contains("terraform, staging"), "tags on the entry's line: {out}");
}

/// The global entry whose content is `content`, as stored.
fn global_entry(env: &CliTestEnv, content: &str) -> serde_json::Value {
    let file = env.home.path().join(".graphmind").join("memory").join("global.jsonl");
    std::fs::read_to_string(&file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|v| v["content"].as_str() == Some(content))
        .unwrap_or_else(|| panic!("no global entry {content:?}"))
}

/// `--tags` replaces the tags and `--clear-tags` removes them (MCP does the same with `tags: []`);
/// `--priority`/`--no-priority` pin and unpin.
#[test]
fn memory_update_tags_and_priority_flags() {
    let env = CliTestEnv::new();
    let content = "update flags fact";
    env.run_ok(&["memory", "add", content, "--global", "--tags", "old1", "old2"]);
    let id = global_entry(&env, content)["id"].as_str().unwrap().to_string();

    env.run_ok(&["memory", "update", &id, "--tags", "new1", "new2"]);
    assert_eq!(global_entry(&env, content)["tags"], serde_json::json!(["new1", "new2"]));

    env.run_ok(&["memory", "update", &id, "--clear-tags"]);
    assert_eq!(global_entry(&env, content)["tags"], serde_json::json!([]));

    let both = env.run(&["memory", "update", &id, "--tags", "x", "--clear-tags"]);
    assert!(!both.status.success(), "--tags and --clear-tags conflict");

    env.run_ok(&["memory", "update", &id, "--priority"]);
    assert_eq!(global_entry(&env, content)["priority"], serde_json::json!(true));
    env.run_ok(&["memory", "update", &id, "--no-priority"]);
    assert_eq!(global_entry(&env, content)["priority"], serde_json::json!(false));
}

/// `memory update --content` with empty or whitespace-only text fails and leaves the entry as
/// it was: a quoting slip or an empty variable would otherwise blank the text and keep the tags.
#[test]
fn memory_update_refuses_empty_content() {
    let env = CliTestEnv::new();
    let content = "a fact that must keep its text";
    env.run_ok(&["memory", "add", content, "--global", "--tags", "keep"]);
    let id = global_entry(&env, content)["id"].as_str().unwrap().to_string();

    for blank in ["", "   ", "\n\t"] {
        let out = env.run(&["memory", "update", &id, "--content", blank]);
        assert!(!out.status.success(), "blank content {blank:?} must fail");
        assert!(String::from_utf8_lossy(&out.stderr).contains("the new content is empty"), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let entry = global_entry(&env, content);
    assert_eq!(entry["content"], content);
    assert_eq!(entry["tags"], serde_json::json!(["keep"]));
}
