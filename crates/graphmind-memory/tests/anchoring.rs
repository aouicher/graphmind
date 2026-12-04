//! Anchoring a fact when it is saved, against a real checkout and its graph.

use graphmind_db::builder::{BuildOptions, GraphBuilder};
use graphmind_memory::anchoring::{anchor_fact, Anchoring, Checkout, MAX_SCANNED_FILES};
use graphmind_memory::anchors::{status, AnchorStatus};
use std::path::PathBuf;
use std::process::Command;

struct Project {
    _dir: tempfile::TempDir,
    root: PathBuf,
    db: PathBuf,
    cache: PathBuf,
}

impl Project {
    /// A checkout with `files`, committed (when `git`) and built.
    fn new(files: &[(&str, &str)], git: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        let p = Project { root, db: dir.path().join("graph.db"), cache: dir.path().join("cache"), _dir: dir };
        for (path, text) in files {
            p.write(path, text);
        }
        if git {
            p.git(&["init", "-q"]);
            p.commit();
        }
        p.build();
        p
    }

    fn write(&self, path: &str, text: &str) {
        let full = self.root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .env("GIT_CEILING_DIRECTORIES", self._dir.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "c"]);
    }

    fn build(&self) {
        std::fs::create_dir_all(&self.cache).unwrap();
        let mut b = GraphBuilder::new(self.db.to_str().unwrap(), self.cache.to_str().unwrap());
        b.build(self.root.to_str().unwrap(), &BuildOptions { full: true, ..Default::default() });
    }

    fn anchor(&self, content: &str, explicit: &[&str]) -> Anchoring {
        let explicit: Vec<String> = explicit.iter().map(|s| s.to_string()).collect();
        anchor_fact(content, &explicit, &Checkout::open(&self.root, &self.db))
    }

    /// The recall-time status of every anchor of `a`, against the graph as built now.
    fn statuses(&self, a: &Anchoring) -> Vec<AnchorStatus> {
        let conn = graphmind_db::schema::init_database(&self.db.to_string_lossy()).unwrap();
        let g = graphmind_db::queries::GraphQueries::new(&conn);
        a.anchors
            .iter()
            .map(|x| status(x, &g.symbol_fingerprints(&x.symbol, &self.root).unwrap(), g.is_file_fresh(&x.file, &self.root).unwrap()))
            .collect()
    }
}

fn anchored(a: &Anchoring) -> Vec<(String, String, bool)> {
    a.anchors.iter().map(|x| (x.symbol.clone(), x.file.clone(), x.line)).collect()
}

fn report(a: &Anchoring) -> Vec<String> {
    a.report(|n| n.to_string())
}

fn note_for(a: &Anchoring, name: &str) -> String {
    report(a).into_iter().find(|n| n.starts_with(&format!("Not anchored: {name} "))).unwrap_or_default()
}

const STORE: &str = "pub struct Store;\n\nimpl Store {\n    pub fn new() -> Self {\n        Store\n    }\n}\n\npub fn handle_query(n: u32) -> u32 {\n    n + 1\n}\n";
const CACHE: &str = "pub struct Cache;\n\nimpl Cache {\n    pub fn new() -> Self {\n        Cache\n    }\n}\n";

#[test]
fn a_unique_symbol_is_anchored_and_recalls_ok() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let a = p.anchor("`handle_query` caps results at 5", &[]);
    assert_eq!(anchored(&a), [("handle_query".into(), "src/store.rs".into(), false)]);
    assert_eq!(report(&a), ["Anchored: handle_query (src/store.rs)"]);
    assert_eq!(p.statuses(&a), [AnchorStatus::Ok]);
}

#[test]
fn a_fact_saved_before_the_commit_is_pending_then_ok() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    p.write("src/store.rs", &STORE.replace("n + 1", "n + 2"));
    let a = p.anchor("`handle_query` now adds 2", &[]);
    assert_eq!(p.statuses(&a), [AnchorStatus::Pending], "working tree ahead of the graph");
    p.commit();
    p.build();
    assert_eq!(p.statuses(&a), [AnchorStatus::Ok], "the rebuilt graph has the body that was fingerprinted");
    p.write("src/store.rs", &STORE.replace("n + 1", "n + 3"));
    p.commit();
    p.build();
    assert_eq!(p.statuses(&a), [AnchorStatus::Changed]);
}

#[test]
fn a_qualifier_picks_the_definition_and_a_bare_homonym_is_not_anchored() {
    let p = Project::new(&[("src/store.rs", STORE), ("src/cache.rs", CACHE)], true);
    let a = p.anchor("`Cache::new` is cheap; `new` is everywhere", &[]);
    assert_eq!(anchored(&a), [("new".into(), "src/cache.rs".into(), false)]);
    assert!(note_for(&a, "new").contains("2 definitions"), "{:?}", report(&a));
}

#[test]
fn prose_words_are_never_anchored() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let a = p.anchor("status and consolidate work; new things", &[]);
    assert!(a.anchors.is_empty() && a.skipped.is_empty(), "{a:?}");
}

#[test]
fn a_constant_gets_a_line_anchor_explicitly_or_through_a_cited_file() {
    let fmt = "pub(crate) const LIMIT_MATCHES: usize = 5;\n\npub fn cap(v: &[u8]) -> &[u8] {\n    &v[..LIMIT_MATCHES]\n}\n";
    let p = Project::new(&[("src/formatting.rs", fmt)], true);
    let explicit = p.anchor("gm_fn caps matches", &["LIMIT_MATCHES@src/formatting.rs"]);
    assert_eq!(anchored(&explicit), [("LIMIT_MATCHES".into(), "src/formatting.rs".into(), true)]);
    let cited = p.anchor("`LIMIT_MATCHES` in formatting.rs caps matches", &[]);
    assert_eq!(cited.anchors, explicit.anchors);
    let alone = p.anchor("`LIMIT_MATCHES` caps matches", &[]);
    assert!(note_for(&alone, "LIMIT_MATCHES").contains("not a symbol"), "{:?}", report(&alone));

    p.write("src/formatting.rs", &fmt.replace("= 5", "= 10"));
    let changed = p.anchor("", &["LIMIT_MATCHES@src/formatting.rs"]);
    assert_ne!(changed.anchors[0].hashes, explicit.anchors[0].hashes);
}

#[test]
fn a_function_created_in_the_session_is_found_in_changed_files() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    p.write("src/fresh.rs", "pub fn brand_new() -> u8 {\n    1\n}\n");
    let a = p.anchor("`brand_new` returns 1", &[]);
    assert_eq!(anchored(&a), [("brand_new".into(), "src/fresh.rs".into(), false)]);
    p.commit();
    p.build();
    assert_eq!(p.statuses(&a), [AnchorStatus::Ok]);
}

#[test]
fn the_scan_cap_and_a_missing_checkout_are_reported_distinctly() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    p.write("src/oldest.rs", "pub fn far_away() {}\n");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options().write(true).open(p.root.join("src/oldest.rs")).unwrap().set_modified(old).unwrap();
    for i in 0..MAX_SCANNED_FILES {
        p.write(&format!("src/f{i}.rs"), &format!("pub fn f{i}() {{}}\n"));
    }
    let capped = p.anchor("`far_away` is defined", &[]);
    assert!(note_for(&capped, "far_away").contains("session touches more files than scanned"), "{:?}", report(&capped));

    let no_git = Project::new(&[("src/store.rs", STORE)], false);
    let a = no_git.anchor("`far_away` is defined", &[]);
    assert!(note_for(&a, "far_away").contains("no git checkout for the working-tree scan"), "{:?}", report(&a));
    assert_eq!(no_git.anchor("`handle_query` works", &[]).anchors.len(), 1, "names in the graph need no git");
}

#[test]
fn a_qualifier_that_is_no_symbol_does_not_anchor_a_lone_homonym() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    // `new` exists once, in store.rs, but `Elsewhere` is neither that file nor a symbol in it.
    let a = p.anchor("`Elsewhere::new` builds it", &[]);
    assert!(a.anchors.is_empty(), "{a:?}");
    assert!(note_for(&a, "new").contains("not a symbol"));
    assert_eq!(anchored(&p.anchor("`Store::new` builds it and `self.handle_query` too", &[])).len(), 2);
}

#[test]
fn a_qualified_call_does_not_make_its_tail_a_strong_name() {
    let p = Project::new(&[("src/store.rs", STORE), ("src/cache.rs", CACHE)], true);
    let a = p.anchor("Call Store::new() to open it", &[]);
    assert_eq!(anchored(&a), [("new".into(), "src/store.rs".into(), false)]);
    assert!(a.skipped.is_empty(), "{a:?}");
}

#[test]
fn explicit_files_are_normalized_and_only_indexed_or_changed_files_are_read() {
    let p = Project::new(&[("src/store.rs", STORE), (".env", "SECRET_KEY=abc\n")], true);
    let abs = p.root.join("src/store.rs");
    for spec in ["handle_query@./src/store.rs".to_string(), format!("handle_query@{}", abs.display())] {
        let a = p.anchor("", &[&spec]);
        assert_eq!(anchored(&a), [("handle_query".into(), "src/store.rs".into(), false)], "{spec}");
    }
    let env = p.anchor("", &["SECRET_KEY@.env"]);
    assert!(env.anchors.is_empty());
    assert!(note_for(&env, "SECRET_KEY").contains("neither indexed nor changed"), "{:?}", report(&env));
    let outside = p.anchor("", &["x@../outside.rs"]);
    assert!(outside.anchors.is_empty());
}

#[test]
fn the_scan_skips_default_excluded_and_hidden_files() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    p.write("node_modules/dep/index.js", "function vendored() {}\n");
    p.write(".hidden/x.rs", "pub fn secret_fn() {}\n");
    assert!(p.anchor("`vendored` and `secret_fn`", &[]).anchors.is_empty());
}

#[test]
fn a_cited_file_that_matches_several_files_gives_no_line_anchor() {
    let a = "pub const LIMIT_MATCHES: usize = 5;\n";
    let p = Project::new(&[("src/a/formatting.rs", a), ("src/b/formatting.rs", a)], true);
    assert!(p.anchor("`LIMIT_MATCHES` lives in formatting.rs", &[]).anchors.is_empty());
    let one = p.anchor("`LIMIT_MATCHES` lives in a/formatting.rs", &[]);
    assert_eq!(anchored(&one), [("LIMIT_MATCHES".into(), "src/a/formatting.rs".into(), true)]);
}

#[test]
fn a_keyword_is_not_a_line_anchor_through_a_cited_file() {
    let p = Project::new(&[("src/formatting.rs", "pub const LIMIT: usize = 5;\n")], true);
    assert!(p.anchor("`pub` is used in formatting.rs", &[]).anchors.is_empty());
}

#[test]
fn tests_are_left_out_and_a_fact_gets_five_anchors_at_most() {
    let src: String = (0..6).map(|i| format!("pub fn g{i}() {{}}\n")).collect();
    let p = Project::new(&[("src/lib.rs", &src), ("tests/t.rs", "fn g0() {}\n")], true);
    let a = p.anchor("`g0` `g1` `g2` `g3` `g4` `g5`", &[]);
    assert_eq!(a.anchors.len(), 5);
    assert_eq!(a.anchors[0].file, "src/lib.rs", "the test file's g0 is not a definition to anchor on");
    assert!(note_for(&a, "g5").contains("5 anchors at most"), "{:?}", report(&a));
}

#[test]
fn a_twin_added_in_the_session_makes_a_graph_name_ambiguous() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    p.write("src/twin.rs", "pub fn handle_query() {}\n");
    let a = p.anchor("`handle_query` caps results", &[]);
    assert!(a.anchors.is_empty(), "{a:?}");
    assert!(note_for(&a, "handle_query").contains("2 definitions"), "{:?}", report(&a));
}

#[test]
fn a_symbol_moved_in_the_session_is_found_in_its_new_file() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    std::fs::remove_file(p.root.join("src/store.rs")).unwrap();
    p.write("src/moved.rs", STORE);
    let a = p.anchor("`handle_query` caps results", &[]);
    assert_eq!(anchored(&a), [("handle_query".into(), "src/moved.rs".into(), false)]);
}

#[test]
fn a_changed_tracked_file_the_graph_does_not_index_is_not_read() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    p.write(".graphmind-excluded.rs", "pub fn hidden_fn() {}\n");
    p.write("notes.rs", "pub fn tracked_later() {}\n");
    p.commit();
    p.write("notes.rs", "pub fn tracked_later() {}\npub fn tracked_later_two() {}\n");
    // Tracked, modified, and absent from the graph built before it existed: not read.
    assert!(p.anchor("`tracked_later_two`", &[]).anchors.is_empty());
    assert!(p.anchor("", &["tracked_later@notes.rs"]).anchors.is_empty());
}

#[test]
fn a_capped_scan_does_not_vouch_for_a_single_hit() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for i in 0..MAX_SCANNED_FILES {
        p.write(&format!("src/g{i}.rs"), &format!("pub fn g{i}() {{}}\n"));
        std::fs::File::options().write(true).open(p.root.join(format!("src/g{i}.rs"))).unwrap().set_modified(old).unwrap();
    }
    p.write("src/lonely.rs", "pub fn lonely_fn() {}\n");
    // Read (newest), but an unread changed file could define it too: no anchor.
    let a = p.anchor("`lonely_fn` is defined", &[]);
    assert!(a.anchors.is_empty(), "{a:?}");
    assert!(note_for(&a, "lonely_fn").contains("more files than scanned"), "{:?}", report(&a));
}
