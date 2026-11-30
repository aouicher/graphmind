//! Scripts named without an extension (`bin/deploy`, a repo's CLI) are indexed by their `#!`
//! line; other extensionless files are left out, and reading the line never leaves the project
//! or blocks on a special file.
#![cfg(unix)]

use graphmind_db::builder::{BuildOptions, GraphBuilder};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

/// Builds `project` into a fresh database under `work` (on another thread, so a build that
/// blocks fails the test instead of hanging it) and returns the indexed (file, symbol) pairs.
fn build_and_list(work: &Path, project: &Path) -> Vec<(String, String)> {
    let db_path = work.join("graph.db");
    let cache_dir = work.join("cache");
    std::fs::create_dir_all(&cache_dir).unwrap();
    let (tx, rx) = mpsc::channel();
    let (db, cache, proj) = (
        db_path.to_string_lossy().to_string(),
        cache_dir.to_string_lossy().to_string(),
        project.to_string_lossy().to_string(),
    );
    std::thread::spawn(move || {
        let mut builder = GraphBuilder::new(&db, &cache);
        builder.build(&proj, &BuildOptions { full: true, ..Default::default() });
        tx.send(()).ok();
    });
    rx.recv_timeout(Duration::from_secs(60)).expect("build did not finish");

    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let mut stmt = conn.prepare("SELECT file, name FROM symbols ORDER BY file, name").unwrap();
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rows
}

fn has(rows: &[(String, String)], file: &str, name: &str) -> bool {
    rows.iter().any(|(f, n)| f == file && n == name)
}

#[test]
fn extensionless_shell_scripts_are_indexed_by_their_shebang() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("proj");
    std::fs::create_dir_all(project.join("bin")).unwrap();
    std::fs::write(project.join("mycli"), "#!/bin/bash\nmain_cmd() {\n  echo hi\n}\n").unwrap();
    std::fs::write(project.join("bin/deploy"), "#!/usr/bin/env sh\ndeploy_step() { :; }\n").unwrap();
    std::fs::write(project.join("bin/crlf"), "#!/usr/bin/env -S zsh -e\r\ncrlf_fn() { :; }\r\n").unwrap();
    // Not shell scripts: no `#!`, or another interpreter.
    std::fs::write(project.join("NOTES"), "plain_fn() { :; }\n").unwrap();
    std::fs::write(project.join("bin/tool"), "#!/usr/bin/env python3\ndef py_fn():\n    pass\n").unwrap();

    let rows = build_and_list(&dir.path().join("work"), &project);
    assert!(has(&rows, "mycli", "main_cmd"), "{rows:?}");
    assert!(has(&rows, "bin/deploy", "deploy_step"), "{rows:?}");
    assert!(has(&rows, "bin/crlf", "crlf_fn"), "a CRLF first line still reads: {rows:?}");
    assert!(rows.iter().all(|(f, _)| f != "NOTES" && f != "bin/tool"), "only shell scripts: {rows:?}");
}

/// A link without an extension is not read for its `#!` line, whether it points outside the
/// project or at a script inside it: only the regular file is indexed.
#[test]
fn an_extensionless_symlink_is_never_indexed() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("real"), "#!/bin/sh\nreal_fn() { :; }\n").unwrap();
    symlink("real", project.join("alias")).unwrap();
    std::fs::write(dir.path().join("outside"), "#!/bin/sh\noutside_secret_fn() { :; }\n").unwrap();
    symlink(dir.path().join("outside"), project.join("leak")).unwrap();

    let rows = build_and_list(&dir.path().join("work"), &project);
    assert!(rows.iter().all(|(f, n)| f != "leak" && n != "outside_secret_fn"), "content outside the project leaked: {rows:?}");
    assert!(has(&rows, "real", "real_fn"), "{rows:?}");
    assert!(rows.iter().all(|(f, _)| f != "alias"), "an in-project link was indexed: {rows:?}");
}

#[test]
fn an_extensionless_fifo_neither_blocks_nor_is_indexed() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("run"), "#!/bin/sh\nrun_fn() { :; }\n").unwrap();
    let fifo = project.join("pipe");
    let status = std::process::Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(status.success());

    let rows = build_and_list(&dir.path().join("work"), &project);
    assert!(has(&rows, "run", "run_fn"), "{rows:?}");
    assert!(rows.iter().all(|(f, _)| f != "pipe"), "{rows:?}");
}

/// A script that loses its `#!` line leaves the graph on the next build of that file alone, as
/// `build --watch` runs it: its symbols, edges and file row are gone.
#[test]
fn a_script_that_loses_its_shebang_leaves_the_graph_on_an_only_files_build() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    let project = dir.path().join("proj");
    std::fs::create_dir_all(project.join("bin")).unwrap();
    std::fs::write(project.join("bin/tool"), "#!/bin/bash\nhelper() { :; }\nrun_tool() {\n  helper\n}\n").unwrap();
    let rows = build_and_list(&work, &project);
    assert!(has(&rows, "bin/tool", "run_tool"), "{rows:?}");

    std::fs::write(project.join("bin/tool"), "helper() { :; }\nrun_tool() {\n  helper\n}\n").unwrap();
    let mut builder = GraphBuilder::new(&work.join("graph.db").to_string_lossy(), &work.join("cache").to_string_lossy());
    let options = BuildOptions { only_files: Some(vec!["bin/tool".to_string()]), ..Default::default() };
    builder.build(&project.to_string_lossy(), &options);

    let conn = rusqlite::Connection::open(work.join("graph.db")).unwrap();
    let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT COUNT(*) FROM symbols WHERE file = 'bin/tool'"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM edges WHERE file = 'bin/tool'"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM files WHERE path = 'bin/tool'"), 0);
}
