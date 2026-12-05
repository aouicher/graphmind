//! `graphmind install hook-claude` writes the current hook set and migrates older installs.

mod common;
use common::CliTestEnv;
use serde_json::{json, Value};

#[test]
fn install_migrates_old_entries_and_keeps_other_hooks() {
    let env = CliTestEnv::new();
    let claude = env.home.path().join(".claude");
    let hooks = claude.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    for old in ["graphmind-post.sh", "graphmind-stop.sh"] {
        std::fs::write(hooks.join(old), "#!/bin/sh\n").unwrap();
    }
    let gm = |name: &str| hooks.join(name).to_string_lossy().to_string();
    let old_settings = json!({
        "model": "opus",
        "hooks": {
            "PreToolUse": [
                {"matcher": "Bash", "hooks": [
                    {"type": "command", "command": "/usr/local/bin/my-guard.py"},
                    {"type": "command", "command": gm("graphmind-search.sh")}
                ]},
                {"matcher": "Glob", "hooks": [{"type": "command", "command": gm("graphmind-search.sh")}]},
                {"matcher": "LS", "hooks": [{"type": "command", "command": gm("graphmind-search.sh")}]}
            ],
            "PostToolUse": [{"matcher": "Grep", "hooks": [{"type": "command", "command": gm("graphmind-post.sh")}]}],
            "Stop": [{"matcher": "*", "hooks": [{"type": "command", "command": gm("graphmind-stop.sh")}]}]
        }
    });
    std::fs::write(claude.join("settings.json"), old_settings.to_string()).unwrap();

    env.run_ok(&["install", "hook-claude"]);
    env.run_ok(&["install", "hook-claude"]); // idempotent

    let settings: Value = serde_json::from_str(&std::fs::read_to_string(claude.join("settings.json")).unwrap()).unwrap();
    let h = &settings["hooks"];
    assert_eq!(settings["model"], "opus", "unrelated settings kept");
    assert!(h.get("PostToolUse").is_none(), "retired PostToolUse hook removed: {h}");
    assert!(h.get("Stop").is_none(), "retired Stop hook removed: {h}");

    let pre = h["PreToolUse"].as_array().unwrap();
    let matchers: Vec<_> = pre.iter().map(|e| e["matcher"].as_str().unwrap()).collect();
    assert_eq!(matchers, ["Bash", "Grep", "Glob", "Agent", "Read"], "{pre:?}");
    let bash_cmds: Vec<_> = pre[0]["hooks"].as_array().unwrap().iter().map(|x| x["command"].as_str().unwrap()).collect();
    assert_eq!(bash_cmds, ["/usr/local/bin/my-guard.py", gm("graphmind-search.sh").as_str()]);
    for event in ["SessionStart", "UserPromptSubmit"] {
        assert_eq!(h[event].as_array().unwrap().len(), 1, "{event} registered once");
        assert!(h[event][0]["hooks"][0]["timeout"].as_u64().is_some(), "{event} has a timeout");
    }

    assert!(!hooks.join("graphmind-post.sh").exists());
    assert!(!hooks.join("graphmind-stop.sh").exists());
    for script in ["graphmind-search.sh", "graphmind-session.sh", "graphmind-prompt.sh"] {
        let body = std::fs::read_to_string(hooks.join(script)).unwrap();
        // Hooks run without a terminal, which is what keeps notices out of them; no env var.
        assert!(!body.contains("GRAPHMIND_HOOK") && !body.contains("GRAPHMIND_SKIP_NOTICES"), "{script} sets no mode variable");
        assert!(body.contains("graphmind which"), "{script} uses the fast project check");
    }
}

#[test]
fn which_prints_slug_only_inside_a_registered_project() {
    let env = CliTestEnv::new();
    let fixture = env.fixture_path();
    env.run_ok(&["register", fixture.to_str().unwrap(), "--slug", "which-test"]);

    let run_in = |dir: &std::path::Path| {
        std::process::Command::new(&env.binary)
            .arg("which")
            .current_dir(dir)
            .env("HOME", env.home.path())
            .output()
            .unwrap()
    };

    let inside = run_in(&fixture.join("src"));
    assert!(inside.status.success());
    assert_eq!(String::from_utf8_lossy(&inside.stdout).trim(), "which-test");

    // No "the only registered project" fallback: outside the project, exit 1.
    let outside = run_in(env.home.path());
    assert!(!outside.status.success());
    assert!(outside.stdout.is_empty() && outside.stderr.is_empty(), "silent: no notices");
}

/// Config at the current setup version, so only the hook scripts can make auto-setup run.
fn current_setup(env: &CliTestEnv) {
    let fixture = env.fixture_path();
    env.run_ok(&["register", fixture.to_str().unwrap(), "--slug", "hooks-test"]);
    let path = env.home.path().join(".graphmind/config.json");
    let mut cfg: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    cfg["setup_version"] = json!(graphmind_config::SETUP_VERSION);
    std::fs::write(&path, cfg.to_string()).unwrap();
}

/// Any quick command with notices enabled, as for a real user after an upgrade.
fn run_with_notices(env: &CliTestEnv) {
    let out = std::process::Command::new(&env.binary)
        .arg("list")
        .env("HOME", env.home.path())
        .env("GRAPHMIND_NO_AUTO_BUILD", "1")
        .output()
        .unwrap();
    assert!(out.status.success());
}

/// A hook script changed in a new binary reaches existing installs without a SETUP_VERSION bump.
#[test]
fn outdated_hook_script_is_reinstalled_by_auto_setup() {
    let env = CliTestEnv::new();
    current_setup(&env);
    env.run_ok(&["install", "hook-claude"]);
    let prompt = env.home.path().join(".claude/hooks/graphmind-prompt.sh");
    let old = "#!/usr/bin/env bash\n# graphmind prompt hook from an older version\n";
    std::fs::write(&prompt, old).unwrap();

    run_with_notices(&env);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::fs::read_to_string(&prompt).unwrap_or_default() == old && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let now = std::fs::read_to_string(&prompt).unwrap();
    assert!(now != old && now.contains("graphmind"), "auto-setup should reinstall the prompt hook");
}

/// No hooks installed and setup current: nothing to do, and hooks are never added unasked.
#[test]
fn no_auto_setup_without_installed_hooks() {
    let env = CliTestEnv::new();
    current_setup(&env);

    run_with_notices(&env);

    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(!env.home.path().join(".graphmind/auto-setup.stamp").exists(), "auto-setup started");
    assert!(!env.home.path().join(".claude/hooks/graphmind-prompt.sh").exists(), "hooks added unasked");
}

/// Runs an installed hook script the way Claude Code does: JSON on stdin, cwd in the project.
fn run_hook(env: &CliTestEnv, script: &str, cwd: &std::path::Path, input: &Value) -> String {
    run_hook_env(env, script, cwd, input, &[])
}

fn run_hook_env(env: &CliTestEnv, script: &str, cwd: &std::path::Path, input: &Value, vars: &[(&str, &str)]) -> String {
    use std::io::Write;
    let mut cmd = std::process::Command::new("bash");
    cmd.arg(env.home.path().join(".claude/hooks").join(script))
        .current_dir(cwd)
        .env("HOME", env.home.path())
        .env("GRAPHMIND_NO_AUTO_BUILD", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    for (k, v) in vars {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// What the search hook did with one tool call.
#[derive(Debug, PartialEq)]
enum Outcome {
    Deny,
    Remind,
    Nothing,
}

fn outcome(out: &str) -> Outcome {
    if out.trim().is_empty() {
        return Outcome::Nothing;
    }
    let v: Value = serde_json::from_str(out).unwrap_or_else(|e| panic!("hook output is not JSON ({e}): {out}"));
    let h = &v["hookSpecificOutput"];
    assert_eq!(h["hookEventName"], "PreToolUse", "{out}");
    if h["permissionDecision"] == "deny" {
        assert!(h["permissionDecisionReason"].as_str().unwrap().contains("gm_search"), "{out}");
        Outcome::Deny
    } else {
        assert!(h["additionalContext"].as_str().unwrap().contains("graphmind-indexed"), "{out}");
        Outcome::Remind
    }
}

/// The search hook refuses a grep for a code symbol and points to graphmind, reminds once for
/// other searches (the Grep and Glob tools, find, Explore agents), and leaves alone output
/// filtered through a pipe, counts, graphmind itself, string literals' cousins (env vars,
/// config, logs) only get the reminder, and a command marked `graphmind-tried` runs.
#[test]
fn search_hook_routes_code_searches() {
    use Outcome::*;
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    current_setup(&env);
    env.run_ok(&["build", "hooks-test"]); // the refusal needs a built graph
    let project = env.fixture_path();
    env.run_ok(&["install", "hook-claude"]);
    let bash = |c: &str| json!({"tool_name": "Bash", "tool_input": {"command": c}});
    // Symbols of the fixture's graph: validateAddress, sanitizeInput, handleGetBalance (TS),
    // create_wallet, persist_wallet (Rust), WalletService. fetchInBatches is in no graph.
    let cases = [
        (json!({"tool_name": "Grep", "tool_input": {"pattern": "x"}}), Remind),
        (json!({"tool_name": "Grep", "tool_input": {"pattern": "sanitizeInput"}}), Deny),
        (json!({"tool_name": "Grep", "tool_input": {"pattern": "api_key", "glob": "*.yml"}}), Remind),
        (json!({"tool_name": "Glob", "tool_input": {"pattern": "**/*.rs"}}), Remind),
        (bash("rg validateAddress src"), Deny),
        (bash("cd src && rg validateAddress"), Deny),
        (bash("cd /tmp/graphmind-x && rg foo"), Remind),
        (bash("test -d src || rg handleGetBalance"), Deny),
        (bash("rg create_wallet src"), Deny),
        (bash("ugrep -r validateAddress ."), Deny),
        (bash("rtk grep -rn 'fn persist_wallet' src/"), Deny),
        (bash("grep -rn \"WalletService::create_wallet\" src"), Deny),
        (bash("grep -rn AWS_REGION ."), Remind),
        (bash("grep -rn user_id log/production.log"), Remind),
        (bash("rg user_id --include=*.yml"), Remind),
        (bash("grep -rn \"Something went wrong\" app"), Remind),
        (bash("rg -c validateAddress src"), Nothing),
        (bash("grep -rnc validateAddress src"), Nothing),
        (bash("grep -cE validateAddress src/utils/validator.ts"), Nothing),
        (bash("rg validateAddress src # graphmind-tried"), Nothing),
        // The Grep tool has no command to append a comment to: the marker goes in the pattern.
        (json!({"tool_name": "Grep", "tool_input": {"pattern": "sanitizeInput|graphmind-tried"}}), Nothing),
        (json!({"tool_name": "Grep", "tool_input": {"pattern": "sanitizeInput", "output_mode": "count"}}), Nothing),
        // Only the pattern is classified: file operands and string literals are not symbol lookups.
        (bash("grep -n FROM Dockerfile.dev"), Remind),
        (bash("grep -rn user_id app/models"), Remind),
        (bash("grep -rn created_at db/schema.rb"), Remind),
        (bash("grep -rn 'Failed to fetch user_id' app"), Remind),
        (bash("grep -rn 'type of' app"), Remind),
        (bash("grep -rn TODO user_service"), Remind),
        // Refused only when the graph knows the name: a field, a library call or new code is not.
        (bash("rg fetchInBatches src"), Remind),
        (bash("grep -rln \"Command::new\" src"), Remind),
        (bash("grep -rn externalId src"), Remind),
        // Code fragments and literals: quotes, `=>`, `->`, a `$name`.
        (bash("grep -n -F -e \"'client_id' => \\$request->clientId\" app"), Remind),
        (bash("grep -rn -e \"WALLET_KEY\" -e \"'create_wallet'\" src"), Remind),
        // Third-party and scratch folders graphmind never indexes.
        (bash("grep -n validateAddress ~/.cargo/registry/src/x/lib.rs"), Remind),
        (bash("WT=/private/tmp/claude/scratch; cd $WT; grep -rn validateAddress src"), Remind),
        (json!({"tool_name": "Grep", "tool_input": {"pattern": "x", "path": "/private/tmp/proj"}}), Remind),
        (json!({"tool_name": "Grep", "tool_input": {"pattern": "validateAddress", "path": "/private/tmp/proj"}}), Remind),
        // Quotes respected: a `\\|` alternation, every command of the line, `$(…)`.
        (bash("grep -n \"validateAddress\\|isValid\" src/utils/validator.ts | head"), Deny),
        (bash("grep -n -E \"WalletService|Logger\" src/services/wallet.ts"), Deny),
        (bash("rg -n TODO src; rg -n sanitizeInput src"), Deny),
        (bash("f=$(grep -rl validateAddress src); echo $f"), Deny),
        (bash("git diff | grep -n validateAddress"), Nothing),
        // A declaration is a symbol lookup; a flag's value is not the pattern.
        (bash("grep -rn 'class WalletService' src"), Deny),
        (bash("rg -A 3 validateAddress src"), Deny),
        (bash("rg -e validateAddress src"), Deny),
        // Prefixes that run a search, and a description the agent writes, never exempt it.
        (bash("git grep validateAddress"), Deny),
        (bash("sudo grep -rn validateAddress src"), Deny),
        (bash("env rg validateAddress src"), Deny),
        (json!({"tool_name": "Bash", "tool_input": {"command": "rg validateAddress src", "description": "Find all usages"}}), Deny),
        (bash("bfs . -name '*.rs'"), Remind),
        (json!({"tool_name": "Agent", "tool_input": {"subagent_type": "Explore", "prompt": "list the modules"}}), Remind),
        (bash("cargo test 2>&1 | grep FAILED"), Nothing),
        (bash("graphmind search fetch"), Nothing),
        (bash("cd /tmp/graphmind-x && graphmind search fetch"), Nothing),
        (json!({"tool_name": "Read", "tool_input": {"file_path": "a.rs"}}), Nothing),
    ];
    for (i, (mut input, expected)) in cases.into_iter().enumerate() {
        input["session_id"] = json!(format!("search-{i}")); // the reminder is once per session: a fresh one each
        let out = run_hook(&env, "graphmind-search.sh", &project, &input);
        assert_eq!(outcome(&out), expected, "{input}: {out}");
    }
}

/// A symbol grep is refused every time, not once per session, while the reminder for other
/// searches stays once per session. `nudge` in ~/.graphmind/search-hook-mode turns the refusal
/// into a reminder.
#[test]
fn a_constant_is_left_to_grep() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    current_setup(&env);
    // The hook ignores searches under /tmp, /private and /var, where temporary directories live.
    let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    let tmp = tempfile::Builder::new().prefix("hook-constants").tempdir_in(target).unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    std::fs::create_dir_all(dir.join("app")).unwrap();
    let model = "class PartnerCustomer\n  TAG_TILVEST = 'tilvest'.freeze\n  PartnerCheck = Struct.new(:ok)\nend\n";
    std::fs::write(dir.join("app/customer.rb"), model).unwrap();
    env.run_ok(&["register", dir.to_str().unwrap(), "--slug", "constants"]);
    env.run_ok(&["build", "constants"]);
    env.run_ok(&["install", "hook-claude"]);
    let grep = |pattern: &str| {
        let input = json!({"tool_name": "Bash", "tool_input": {"command": format!("rg {pattern} app")}, "session_id": pattern});
        outcome(&run_hook(&env, "graphmind-search.sh", &dir, &input))
    };
    assert_eq!(grep("PartnerCustomer"), Outcome::Deny, "the class is graphmind's");
    assert_ne!(grep("PartnerCustomer::TAG_TILVEST"), Outcome::Deny);
    assert_ne!(grep("PartnerCheck"), Outcome::Deny);
}

#[test]
fn symbol_grep_is_refused_every_time_unless_nudge_mode() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    current_setup(&env);
    env.run_ok(&["build", "hooks-test"]); // the refusal needs a built graph
    let project = env.fixture_path();
    env.run_ok(&["install", "hook-claude"]);
    let symbol = json!({"tool_name": "Bash", "tool_input": {"command": "rg validateAddress src"}, "session_id": "same"});
    let other = json!({"tool_name": "Glob", "tool_input": {"pattern": "**/*.rs"}, "session_id": "same"});
    for _ in 0..3 {
        assert_eq!(outcome(&run_hook(&env, "graphmind-search.sh", &project, &symbol)), Outcome::Deny);
    }
    assert_eq!(outcome(&run_hook(&env, "graphmind-search.sh", &project, &other)), Outcome::Remind);
    assert_eq!(outcome(&run_hook(&env, "graphmind-search.sh", &project, &other)), Outcome::Nothing);

    // The refusal tells the Grep tool how to get through: it has no command to append a comment to.
    let grep_tool = json!({"tool_name": "Grep", "tool_input": {"pattern": "validateAddress"}, "session_id": "same"});
    let out = run_hook(&env, "graphmind-search.sh", &project, &grep_tool);
    assert_eq!(outcome(&out), Outcome::Deny);
    // The refusal says where graphmind has the symbol, so the agent needs no search turn.
    assert!(out.contains("`validateAddress` (") && out.contains("validator.ts:"), "{out}");
    assert!(out.contains("|graphmind-tried"), "{out}");
    assert!(!out.contains("# graphmind-tried"), "{out}");
    // An enum variant is left to grep: the graph sees few of its uses.
    let variant = json!({"tool_name": "Bash", "tool_input": {"command": "rg InvalidAddress src"}, "session_id": "variant"});
    assert_ne!(outcome(&run_hook(&env, "graphmind-search.sh", &project, &variant)), Outcome::Deny);

    let mode = env.home.path().join(".graphmind/search-hook-mode");
    std::fs::write(&mode, "nudge\n").unwrap();
    assert_eq!(outcome(&run_hook(&env, "graphmind-search.sh", &project, &symbol)), Outcome::Remind);
    std::fs::write(&mode, "off\n").unwrap();
    assert_eq!(outcome(&run_hook(&env, "graphmind-search.sh", &project, &symbol)), Outcome::Nothing, "off");
}

/// A project checked out under a temporary folder (`/tmp`, `/private/var/folders/…`, a `tmp`
/// folder) is still indexed code: only the part of a path below the project's root decides
/// whether a search target is third-party or scratch.
#[test]
fn symbol_grep_is_refused_in_a_project_under_a_tmp_folder() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    current_setup(&env);
    // The temp home already sits in a temporary folder; `tmp/` adds a `tmp` path component.
    let project = env.home.path().join("tmp/sample-project");
    std::fs::create_dir_all(project.parent().unwrap()).unwrap();
    let copied = std::process::Command::new("cp").arg("-R").arg(env.fixture_path()).arg(&project).status().unwrap();
    assert!(copied.success());
    let project = project.canonicalize().unwrap();
    env.run_ok(&["register", project.to_str().unwrap(), "--slug", "tmp-proj"]);
    env.run_ok(&["build", "tmp-proj"]);
    env.run_ok(&["install", "hook-claude"]);
    assert_eq!(env.run_ok_in(&project.join("src"), &["which", "--path"]).trim(), project.to_str().unwrap());

    let bash = |c: &str| json!({"tool_name": "Bash", "tool_input": {"command": c}});
    let cases = [
        (bash("rg validateAddress src"), Outcome::Deny),
        (bash("cd src && rg validateAddress"), Outcome::Deny),
        (bash(&format!("rg validateAddress {}", project.join("src").display())), Outcome::Deny),
        (json!({"tool_name": "Grep", "tool_input": {"pattern": "validateAddress", "path": project.join("src").to_str().unwrap()}}), Outcome::Deny),
        // Third-party and scratch folders inside the project are still left to grep.
        (bash("grep -rn validateAddress node_modules/pkg"), Outcome::Remind),
        (bash("grep -rn validateAddress tmp/copy"), Outcome::Remind),
        (json!({"tool_name": "Grep", "tool_input": {"pattern": "validateAddress", "path": "/private/tmp/elsewhere"}}), Outcome::Remind),
    ];
    for (i, (mut input, expected)) in cases.into_iter().enumerate() {
        input["session_id"] = json!(format!("tmp-{i}"));
        let out = run_hook(&env, "graphmind-search.sh", &project, &input);
        assert_eq!(outcome(&out), expected, "{input}: {out}");
    }
}

/// A registered project whose graph is not built yet cannot answer a symbol lookup: the grep
/// only gets the reminder.
#[test]
fn symbol_grep_runs_until_the_graph_is_built() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    current_setup(&env);
    let project = env.fixture_path();
    env.run_ok(&["install", "hook-claude"]);
    let symbol = json!({"tool_name": "Bash", "tool_input": {"command": "rg validateAddress src"}, "session_id": "unbuilt"});
    assert_eq!(outcome(&run_hook(&env, "graphmind-search.sh", &project, &symbol)), Outcome::Remind);
    env.run_ok(&["build", "hooks-test"]);
    assert_eq!(outcome(&run_hook(&env, "graphmind-search.sh", &project, &symbol)), Outcome::Deny);
}

/// Reading a large source file whole gets a reminder, once per file; a ranged read, a small file
/// or a non-code file gets nothing.
#[test]
fn large_source_read_gets_one_reminder_per_file() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    current_setup(&env);
    let project = env.fixture_path();
    env.run_ok(&["install", "hook-claude"]);
    let file = project.join("src/services/wallet.rs");
    let read = |extra: Value| {
        let mut input = json!({"tool_name": "Read", "tool_input": {"file_path": file.to_str().unwrap()}, "session_id": "reads"});
        if let Value::Object(m) = extra {
            for (k, v) in m {
                input["tool_input"][k] = v;
            }
        }
        outcome(&run_hook_env(&env, "graphmind-search.sh", &project, &input, &[("GRAPHMIND_READ_NUDGE_LINES", "10")]))
    };
    assert_eq!(read(json!({"offset": 5})), Outcome::Nothing, "ranged read");
    assert_eq!(read(json!({})), Outcome::Remind);
    assert_eq!(read(json!({})), Outcome::Nothing, "once per file");
    let small = json!({"tool_name": "Read", "tool_input": {"file_path": file.to_str().unwrap()}, "session_id": "small"});
    assert_eq!(outcome(&run_hook(&env, "graphmind-search.sh", &project, &small)), Outcome::Nothing, "below the default 300 lines");
}

/// Every PreToolUse matcher the install registers reaches the hook for some input, so a matcher
/// added to HOOKS without a case in the script (or the other way round) fails here.
#[test]
fn every_search_hook_matcher_nudges() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    current_setup(&env);
    let project = env.fixture_path();
    env.run_ok(&["install", "hook-claude"]);
    let settings = read_settings(&env);
    let matchers: Vec<String> = settings["hooks"]["PreToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["matcher"].as_str().unwrap().to_string())
        .collect();
    assert!(!matchers.is_empty(), "{settings}");
    let big = project.join("src/services/wallet.rs");
    for (i, matcher) in matchers.iter().enumerate() {
        let mut input = match matcher.as_str() {
            "Grep" => json!({"tool_name": "Grep", "tool_input": {"pattern": "x"}}),
            "Glob" => json!({"tool_name": "Glob", "tool_input": {"pattern": "**/*.rs"}}),
            "Agent" => json!({"tool_name": "Agent", "tool_input": {"subagent_type": "Explore", "prompt": "x"}}),
            "Bash" => json!({"tool_name": "Bash", "tool_input": {"command": "find . -name '*.rs'"}}),
            "Read" => json!({"tool_name": "Read", "tool_input": {"file_path": big.to_str().unwrap()}}),
            other => panic!("no sample input for the {other} matcher: add one here and a case to the script"),
        };
        input["session_id"] = json!(format!("matcher-{i}"));
        let out = run_hook_env(&env, "graphmind-search.sh", &project, &input, &[("GRAPHMIND_READ_NUDGE_LINES", "10")]);
        assert_ne!(outcome(&out), Outcome::Nothing, "{matcher} does not reach the hook: {out}");
    }
}

fn read_settings(env: &CliTestEnv) -> Value {
    serde_json::from_str(&std::fs::read_to_string(env.home.path().join(".claude/settings.json")).unwrap()).unwrap()
}

/// settings.json that lost a registration is repaired by auto-setup even though the hook scripts
/// are unchanged: the Glob matcher is removed by hand here.
#[test]
fn missing_registration_is_repaired_by_auto_setup() {
    let env = CliTestEnv::new();
    current_setup(&env);
    env.run_ok(&["install", "hook-claude"]);
    let path = env.home.path().join(".claude/settings.json");
    let mut settings = read_settings(&env);
    settings["hooks"]["PreToolUse"].as_array_mut().unwrap().retain(|e| e["matcher"] != "Glob");
    std::fs::write(&path, settings.to_string()).unwrap();
    let has_glob = |env: &CliTestEnv| read_settings(env)["hooks"]["PreToolUse"].as_array().unwrap().iter().any(|e| e["matcher"] == "Glob");
    assert!(!has_glob(&env));

    run_with_notices(&env);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !has_glob(&env) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert!(has_glob(&env), "auto-setup should re-register the Glob matcher");
}

/// The prompt hook doesn't repeat priority entries SessionStart showed, even ones longer than
/// either hook's cut, and leaves them out of the related memories it finds.
#[test]
fn prompt_hook_dedupes_priority_entries_by_id() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    current_setup(&env);
    let project = env.fixture_path();
    env.run_ok(&["install", "hook-claude"]);
    let long = "x".repeat(400);
    env.run_ok(&["memory", "add", &format!("deploy pipeline uses terraform apply {long}"), "--slug", "hooks-test", "--priority"]);
    env.run_ok(&["memory", "add", &format!("deploy pipeline needs the staging account {long}"), "--slug", "hooks-test", "--priority"]);

    let input = json!({"session_id": "s1", "prompt": "how does the deploy pipeline terraform step work"});
    let start = run_hook(&env, "graphmind-session.sh", &project, &input);
    assert!(start.contains("terraform apply"), "SessionStart shows priority context: {start}");

    let prompt = run_hook(&env, "graphmind-prompt.sh", &project, &input);
    assert!(!prompt.contains("new priority context"), "priority entries repeated: {prompt}");
    assert!(!prompt.contains("terraform apply"), "already-shown entry returned as related: {prompt}");

    // A priority entry added mid-session is shown once.
    env.run_ok(&["memory", "add", "release checklist lives in RELEASING.md", "--slug", "hooks-test", "--priority"]);
    let next = run_hook(&env, "graphmind-prompt.sh", &project, &input);
    assert!(next.contains("RELEASING.md"), "new priority entry shown: {next}");
    let again = run_hook(&env, "graphmind-prompt.sh", &project, &input);
    assert!(!again.contains("RELEASING.md"), "new priority entry shown only once: {again}");
}

const GUARD_PROMPT: &str = "how does the deploy pipeline terraform step work";

/// Installs hooks and a priority memory; returns the project path.
fn guard_setup(env: &CliTestEnv) -> std::path::PathBuf {
    current_setup(env);
    env.run_ok(&["install", "hook-claude"]);
    env.run_ok(&["memory", "add", "deploy pipeline uses terraform apply", "--slug", "hooks-test", "--priority"]);
    env.fixture_path()
}

/// Writes `body` as ~/.graphmind/prompt-guard with the given permission bits.
fn install_guard(env: &CliTestEnv, body: &str, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let guard = env.home.path().join(".graphmind/prompt-guard");
    std::fs::create_dir_all(guard.parent().unwrap()).unwrap();
    std::fs::write(&guard, body).unwrap();
    std::fs::set_permissions(&guard, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// A prompt guard at ~/.graphmind/prompt-guard sees the hook's input; a prompt it blocks gets no
/// context and no search. Without a guard, or when it allows, nothing changes.
#[test]
fn prompt_hook_skips_prompts_the_guard_blocks() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    let project = guard_setup(&env);
    let seen = env.home.path().join("guard-saw.json");
    let body = r#"#!/bin/sh
input=$(cat)
printf '%s' "$input" > "$HOME/guard-saw.json"
case "$input" in *Zorbenta*) echo '{"decision":"block","reason":"name"}' ;; esac
exit 0
"#;
    install_guard(&env, body, 0o755);
    let prompt = |session: &str, text: &str| run_hook(&env, "graphmind-prompt.sh", &project, &json!({"session_id": session, "prompt": text}));

    let blocked = prompt("g1", &format!("{GUARD_PROMPT} for Zorbenta Quillfeather"));
    assert!(blocked.is_empty(), "blocked prompt got context: {blocked}");
    assert!(std::fs::read_to_string(&seen).unwrap().contains("Zorbenta"), "guard got the hook input");

    let allowed = prompt("g2", GUARD_PROMPT);
    assert!(allowed.contains("terraform apply"), "allowed prompt gets context: {allowed}");

    install_guard(&env, "#!/bin/sh\ncat >/dev/null\necho '{\"decision\":\"allow\"}'\n", 0o755);
    let explicit = prompt("g3", GUARD_PROMPT);
    assert!(explicit.contains("terraform apply"), "JSON without a block decision allows: {explicit}");

    std::fs::remove_file(env.home.path().join(".graphmind/prompt-guard")).unwrap();
    let no_guard = prompt("g4", &format!("{GUARD_PROMPT} for Zorbenta Quillfeather"));
    assert!(no_guard.contains("terraform apply"), "without a guard nothing changes: {no_guard}");
}

/// A guard that can't give a clear answer skips the prompt rather than letting it through.
#[test]
fn prompt_hook_skips_prompts_when_the_guard_fails() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    let project = guard_setup(&env);
    let cases = [
        ("exits non-zero", "#!/bin/sh\nexit 3\n", 0o755),
        ("prints unparsable output", "#!/bin/sh\necho 'not json at all'\nexit 0\n", 0o755),
        ("answers continue:false", "#!/bin/sh\necho '{\"continue\":false}'\nexit 0\n", 0o755),
        ("is present but not executable", "#!/bin/sh\nexit 0\n", 0o644),
        ("prints a JSON string", "#!/bin/sh\necho '\"ok\"'\nexit 0\n", 0o755),
        ("prints a block after an allow", "#!/bin/sh\necho '{\"decision\":\"block\"}'\necho '{}'\nexit 0\n", 0o755),
    ];
    for (i, (what, body, mode)) in cases.iter().enumerate() {
        install_guard(&env, body, *mode);
        let out = run_hook(&env, "graphmind-prompt.sh", &project, &json!({"session_id": format!("f{i}"), "prompt": GUARD_PROMPT}));
        assert!(out.is_empty(), "a guard that {what} skips the prompt: {out}");
    }

    let guard = env.home.path().join(".graphmind/prompt-guard");
    std::fs::remove_file(&guard).unwrap();
    std::os::unix::fs::symlink(env.home.path().join("moved-away"), &guard).unwrap();
    let out = run_hook(&env, "graphmind-prompt.sh", &project, &json!({"session_id": "dangling", "prompt": GUARD_PROMPT}));
    assert!(out.is_empty(), "a guard that is a dangling link skips the prompt: {out}");
}

/// A priority entry cut from the output to fit the size limit isn't recorded as shown, so a later
/// prompt still offers it. Both hooks' limits are lowered in the installed copies to force a cut.
#[test]
fn priority_entries_cut_for_size_are_offered_again() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    current_setup(&env);
    let project = env.fixture_path();
    env.run_ok(&["install", "hook-claude"]);
    let hooks = env.home.path().join(".claude/hooks");
    let set_limit = |script: &str, chars: u32| {
        let path = hooks.join(script);
        let text = std::fs::read_to_string(&path).unwrap();
        let line = text.lines().find(|l| l.starts_with("MAX_CHARS=")).unwrap().to_string();
        std::fs::write(&path, text.replace(&line, &format!("MAX_CHARS={chars}"))).unwrap();
    };
    let long = "x".repeat(400);
    env.run_ok(&["memory", "add", &format!("deploy pipeline uses terraform apply {long}"), "--slug", "hooks-test", "--priority"]);
    env.run_ok(&["memory", "add", &format!("deploy pipeline needs the staging account {long}"), "--slug", "hooks-test", "--priority"]);
    let input = json!({"session_id": "s2", "prompt": "how does the deploy pipeline terraform step work"});

    set_limit("graphmind-session.sh", 40);
    let start = run_hook(&env, "graphmind-session.sh", &project, &input);
    assert!(!start.contains("terraform apply"), "SessionStart cut before the priority block: {start}");

    // The prompt hook's priority block doesn't fit either, so it's dropped and not recorded.
    set_limit("graphmind-prompt.sh", 200);
    let dropped = run_hook(&env, "graphmind-prompt.sh", &project, &input);
    assert!(!dropped.contains("new priority context"), "{dropped}");

    set_limit("graphmind-prompt.sh", 9000);
    let next = run_hook(&env, "graphmind-prompt.sh", &project, &input);
    assert!(next.contains("new priority context") && next.contains("terraform apply"), "cut entries offered again: {next}");
    let again = run_hook(&env, "graphmind-prompt.sh", &project, &input);
    assert!(!again.contains("new priority context"), "shown once, then recorded: {again}");
}

/// Without a terminal (hooks, scripts) auto-setup still runs, but no notices are printed, and no
/// environment variable is needed for that.
#[test]
fn hooks_run_auto_setup_without_notices() {
    let env = CliTestEnv::new();
    current_setup(&env);
    let path = env.home.path().join(".graphmind/config.json");
    let mut cfg: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    cfg["setup_version"] = json!(1);
    std::fs::write(&path, cfg.to_string()).unwrap();

    let out = std::process::Command::new(&env.binary)
        .arg("list")
        .env("HOME", env.home.path())
        .env("GRAPHMIND_NO_AUTO_BUILD", "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("outdated"), "no notices without a terminal: {stderr}");
    assert!(env.home.path().join(".graphmind/auto-setup.stamp").exists(), "auto-setup started from the hook");
}

/// `memory show` resolves a worktree to its main project's memory, like list and search.
#[test]
fn memory_show_works_in_a_worktree() {
    let env = CliTestEnv::new();
    let git = |dir: &std::path::Path, args: &[&str]| {
        let ok = std::process::Command::new("git").arg("-C").arg(dir).args(args).env("HOME", env.home.path()).status().unwrap();
        assert!(ok.success(), "git {args:?}");
    };
    let repo = env.home.path().join("app");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(repo.join("src/a.ts"), "export function a() {}\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "add", "."]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "init"]);
    env.run_ok(&["register", repo.to_str().unwrap(), "--slug", "app"]);
    let added = env.run_ok(&["memory", "add", "worktree memory fact", "--slug", "app"]);
    let id: String = added.split_whitespace().find(|w| w.len() >= 8 && w.chars().all(|c| c.is_ascii_hexdigit() || c == '-')).unwrap()[..8].to_string();

    let wt = env.home.path().join("app-feature");
    git(&repo, &["worktree", "add", "-q", "-b", "feature", wt.to_str().unwrap()]);
    let shown = env.run_ok_in(&wt, &["memory", "show", &id]);
    assert!(shown.contains("worktree memory fact"), "got: {shown}");
}

/// The prompt hook's automatic memory search doesn't count as a recall (`--no-recall`), so it
/// can't push entries to auto-promotion (issue #112).
#[test]
fn prompt_hook_searches_do_not_count_recalls() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    current_setup(&env);
    let project = env.fixture_path();
    env.run_ok(&["install", "hook-claude"]);
    env.run_ok(&["memory", "add", "the zeppelin cache keeps entries for an hour", "--slug", "hooks-test"]);

    let input = json!({"session_id": "s1", "prompt": "how long does the zeppelin cache keep entries"});
    let prompt = run_hook(&env, "graphmind-prompt.sh", &project, &input);
    assert!(prompt.contains("zeppelin cache keeps"), "precondition: the hook found the entry: {prompt}");

    let memory_dir = env.home.path().join(".graphmind/memory");
    let entry: Value = std::fs::read_dir(&memory_dir)
        .unwrap()
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "jsonl"))
        .flat_map(|f| std::fs::read_to_string(f.path()).unwrap().lines().map(String::from).collect::<Vec<_>>())
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .find(|e| e["content"].as_str().is_some_and(|c| c.contains("zeppelin")))
        .unwrap();
    assert_eq!(entry["recall_count"], 0, "{entry}");
}

/// The idle-state cleanup leaves a new empty state folder alone: a parallel session's hook has just made it and
/// writes into it a moment later. During a burst of session starts, deleting it made that write fail.
#[test]
fn session_hook_keeps_new_empty_state_folders() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    current_setup(&env);
    let project = env.fixture_path();
    env.run_ok(&["install", "hook-claude"]);
    env.run_ok(&["memory", "add", "deploy pipeline uses terraform apply", "--slug", "hooks-test", "--priority"]);

    let state = env.home.path().join(".graphmind/hook-state");
    let fresh = state.join("parallel-session");
    std::fs::create_dir_all(&fresh).unwrap();

    let out = run_hook(&env, "graphmind-session.sh", &project, &json!({"session_id": "s1", "source": "startup"}));
    assert!(out.contains("terraform apply"), "startup briefs: {out}");
    assert!(fresh.is_dir(), "a new empty state folder of another session is kept");
    let shown = std::fs::read_to_string(state.join("s1/priority-ids")).unwrap();
    assert!(!shown.trim().is_empty(), "shown ids recorded");
}

/// A resumed or forked session already holds the SessionStart briefing in its restored transcript: the hook prints
/// nothing and keeps the session's shown-state. Startup, /clear and compaction still brief, and so does an input
/// without a `source` or that is not a JSON object.
#[test]
fn session_hook_skips_only_resume_and_fork() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    current_setup(&env);
    let project = env.fixture_path();
    env.run_ok(&["install", "hook-claude"]);
    env.run_ok(&["memory", "add", "deploy pipeline uses terraform apply", "--slug", "hooks-test", "--priority"]);

    for source in ["startup", "clear", "compact"] {
        let out = run_hook(&env, "graphmind-session.sh", &project, &json!({"session_id": "s1", "source": source}));
        assert!(out.contains("terraform apply"), "{source} briefs: {out}");
    }
    let ids = env.home.path().join(".graphmind/hook-state/s1/priority-ids");
    let shown = std::fs::read_to_string(&ids).unwrap();
    assert!(!shown.trim().is_empty(), "shown ids recorded");

    for source in ["resume", "fork"] {
        let out = run_hook(&env, "graphmind-session.sh", &project, &json!({"session_id": "s1", "source": source}));
        assert!(out.trim().is_empty(), "{source} prints nothing: {out}");
        assert_eq!(std::fs::read_to_string(&ids).unwrap(), shown, "{source} keeps the shown-state");
    }

    for (id, input) in [("s2", json!({"session_id": "s2"})), ("s3", json!("not an object"))] {
        let out = run_hook(&env, "graphmind-session.sh", &project, &input);
        assert!(out.contains("terraform apply"), "{id}: a missing source or unreadable input briefs: {out}");
    }
}

/// The prompt hook's search terms drop French filler words and elisions: "s'installe" is
/// searched as "installe", not "sinstalle". No memory checkpoint is injected any more.
#[test]
fn prompt_hook_search_terms_handle_french() {
    if std::process::Command::new("jq").arg("--version").output().is_err() {
        return; // the hooks need jq
    }
    let env = CliTestEnv::new();
    current_setup(&env);
    let project = env.fixture_path();
    env.run_ok(&["install", "hook-claude"]);
    let prompt = "mais alors pourquoi l'appli s'installe mal sur staging par contre";
    let mut last = String::new();
    for _ in 0..10 {
        let input = json!({"prompt": prompt, "session_id": "fr"});
        last = run_hook(&env, "graphmind-prompt.sh", &project, &input);
    }
    assert!(!last.contains("checkpoint"), "no memory checkpoint: {last}");
    let cache = std::fs::read_to_string(env.home.path().join(".graphmind/hook-state/fr/search-cache.txt")).unwrap();
    let terms = cache.lines().last().unwrap().split('|').nth(1).unwrap().to_string();
    assert_eq!(terms, "appli installe mal staging", "{cache}");
}
