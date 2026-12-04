//! Judging anchors when facts are recalled, against a real checkout and its graph.

mod common;

use common::Project;
use graphmind_memory::anchoring::{anchor_fact, Checkout};
use graphmind_memory::anchors::{AnchorStatus, MAX_HASHES};
use graphmind_memory::recall::{judge, suffixes};
use graphmind_memory::reanchor::{apply_edit, Edit};
use graphmind_memory::store::{AddOptions, MemoryEntry, MemoryStore, MemoryUpdate};
use std::time::Duration;

const KEY: &str = "proj";
const STORE: &str = "pub fn handle_query(n: u32) -> u32 {\n    n + 1\n}\n\npub fn other() {}\n";

/// A fact of project `KEY` anchored on `p`'s code as it is now, in its own store.
struct Fact {
    entry: MemoryEntry,
    store: MemoryStore,
    _dir: tempfile::TempDir,
}

fn fact(p: &Project, content: &str) -> Fact {
    let dir = tempfile::tempdir().unwrap();
    let anchors = anchor_fact(content, &[], &p.checkout()).anchors;
    let store = MemoryStore::new(dir.path());
    let entry = store.add(content, AddOptions { project: Some(KEY.into()), anchors, ..Default::default() }).unwrap();
    Fact { entry, store, _dir: dir }
}

impl Fact {
    /// Applies `edit` as a surface would (checkout of project `key`) and saves its anchors.
    fn edit_as(&mut self, p: &Project, key: &str, edit: Option<Edit>) -> Result<Vec<String>, String> {
        let mut changes = MemoryUpdate::default();
        let checkout = p.checkout();
        let report = apply_edit(&self.store, &self.entry.id, Some(KEY), edit, Some((&checkout, key)), &mut changes, hint)?;
        if !changes.is_empty() {
            self.entry = self.store.update(&self.entry.id, Some(KEY), changes).unwrap();
        }
        Ok(report)
    }

    fn edit(&mut self, p: &Project, edit: Option<Edit>) -> Result<Vec<String>, String> {
        self.edit_as(p, KEY, edit)
    }

    fn suffix(&self, p: &Project) -> Option<String> {
        suffixes([&self.entry], || Some((p.checkout(), KEY.to_string()))).remove(&self.entry.id)
    }
}

fn hint(n: &str) -> String {
    format!("anchors=[\"{n}@<file>\"]")
}

fn change_and_rebuild(p: &Project, from: &str, to: &str) {
    p.write("src/store.rs", &STORE.replace(from, to));
    p.commit();
    p.build();
}

#[test]
fn a_fact_is_flagged_once_the_changed_code_is_rebuilt_and_not_before() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let f = fact(&p, "`handle_query` adds one");
    assert_eq!(f.entry.anchors.len(), 1);
    assert_eq!(f.suffix(&p), None);

    p.write("src/store.rs", &STORE.replace("n + 1", "n + 3"));
    assert_eq!(f.suffix(&p), None, "the working tree is ahead of the graph: no verdict yet");
    p.commit();
    p.build();
    assert_eq!(f.suffix(&p).as_deref(), Some(" ⚠ changed: handle_query"));
}

#[test]
fn a_fact_saved_before_the_commit_never_alerts() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    p.write("src/store.rs", &STORE.replace("n + 1", "n + 2"));
    let f = fact(&p, "`handle_query` now adds two");
    assert_eq!(f.suffix(&p), None, "pending");
    p.commit();
    p.build();
    assert_eq!(f.suffix(&p), None, "the rebuilt graph has the body that was fingerprinted");
}

#[test]
fn confirming_accepts_the_new_code_and_keeps_the_old_one() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let mut f = fact(&p, "`handle_query` adds a number");
    let first = f.entry.anchors[0].hashes[0].clone();
    change_and_rebuild(&p, "n + 1", "n + 3");
    assert!(f.suffix(&p).is_some());

    assert_eq!(f.edit(&p, Some(Edit::Confirm)).unwrap(), ["Confirmed: handle_query"]);
    assert_eq!(f.entry.anchors[0].hashes.len(), 2);
    assert_eq!(f.entry.anchors[0].hashes[0], first, "oldest first");
    assert_eq!(f.suffix(&p), None);

    change_and_rebuild(&p, "n + 3", "n + 1");
    assert_eq!(f.suffix(&p), None, "going back to the first version is still accepted");
}

#[test]
fn an_anchor_keeps_the_latest_versions_only() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let mut f = fact(&p, "`handle_query` adds a number");
    let first = f.entry.anchors[0].hashes[0].clone();
    for k in 2..=MAX_HASHES + 2 {
        p.write("src/store.rs", &STORE.replace("n + 1", &format!("n + {k}")));
        f.edit(&p, Some(Edit::Confirm)).unwrap();
    }
    assert_eq!(f.entry.anchors[0].hashes.len(), MAX_HASHES);
    assert!(!f.entry.anchors[0].hashes.contains(&first), "the oldest version was dropped");
}

#[test]
fn a_deleted_function_is_gone_and_a_moved_one_is_shown_without_a_warning() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let f = fact(&p, "`handle_query` adds one");

    p.write("src/store.rs", "pub fn other() {}\n");
    p.write("src/moved.rs", "pub fn handle_query(n: u32) -> u32 {\n    n + 1\n}\n");
    assert_eq!(f.suffix(&p), None, "neither file is rebuilt yet");
    p.commit();
    p.build();
    assert_eq!(f.suffix(&p).as_deref(), Some(" → moved to src/moved.rs"));

    p.write("src/moved.rs", "pub fn renamed() {}\n");
    p.commit();
    p.build();
    assert_eq!(f.suffix(&p).as_deref(), Some(" ⚠ gone: handle_query"));
}

#[test]
fn a_file_ahead_of_the_graph_for_too_long_is_stale() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let f = fact(&p, "`handle_query` adds one");
    p.write("src/store.rs", &STORE.replace("n + 1", "n + 3"));
    let old = std::time::SystemTime::now() - Duration::from_secs(2 * 3600);
    std::fs::File::options().write(true).open(p.root.join("src/store.rs")).unwrap().set_modified(old).unwrap();

    let c = p.checkout();
    assert_eq!(judge(&f.entry.anchors[0], &c, Duration::from_secs(3 * 3600)).status, AnchorStatus::Pending);
    let stale = judge(&f.entry.anchors[0], &c, Duration::from_secs(3600));
    assert_eq!((stale.status, stale.detail.as_str()), (AnchorStatus::Stale, "src/store.rs"));
}

#[test]
fn a_line_anchor_is_judged_on_the_file_as_it_is_on_disk() {
    let fmt = "pub const LIMIT_MATCHES: usize = 5;\n\npub fn cap() -> usize {\n    LIMIT_MATCHES\n}\n";
    let p = Project::new(&[("src/formatting.rs", fmt)], true);
    let f = fact(&p, "`LIMIT_MATCHES` in formatting.rs caps matches");
    assert!(f.entry.anchors[0].line);
    assert_eq!(f.suffix(&p), None);
    p.write("src/formatting.rs", &fmt.replace("= 5", "= 10"));
    assert_eq!(f.suffix(&p).as_deref(), Some(" ⚠ changed: LIMIT_MATCHES"), "no rebuild needed");
    p.write("src/formatting.rs", "pub fn cap() {}\n");
    assert_eq!(f.suffix(&p).as_deref(), Some(" ⚠ gone: LIMIT_MATCHES"));
}

#[test]
fn only_the_facts_of_this_checkouts_project_are_judged() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let f = fact(&p, "`handle_query` adds one");
    change_and_rebuild(&p, "n + 1", "n + 3");
    assert!(f.suffix(&p).is_some());

    let judged = |e: &MemoryEntry| suffixes([e], || Some((p.checkout(), KEY.to_string()))).is_empty();
    let with = |change: fn(&mut MemoryEntry)| {
        let mut copy = f.entry.clone();
        change(&mut copy);
        copy
    };
    assert!(judged(&with(|e| e.project = Some("elsewhere".into()))), "another project's fact");
    assert!(judged(&with(|e| e.global = true)), "a global fact");
    assert!(judged(&with(|e| e.anchors.clear())), "a fact without anchors");
    let no_graph = Checkout::open(&p.root, &p.root.join("missing.db"));
    assert!(suffixes([&f.entry], || Some((no_graph, KEY.to_string()))).is_empty(), "no graph: as before");
    assert!(suffixes([&f.entry], || None).is_empty());
}

#[test]
fn new_text_anchors_the_fact_again() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let mut f = fact(&p, "`handle_query` adds one");
    let report = f.edit(&p, Some(Edit::Reanchor("`store::other` does nothing"))).unwrap();
    assert_eq!(report, ["Anchored: other (src/store.rs)"]);
    assert_eq!(f.entry.anchors.iter().map(|a| a.symbol.as_str()).collect::<Vec<_>>(), ["other"]);

    let report = f.edit(&p, Some(Edit::Reanchor("`nope_nothing` is a ghost"))).unwrap();
    assert_eq!(report, ["Not anchored: nope_nothing (not a symbol; pass anchors=[\"nope_nothing@<file>\"])"]);
    assert!(f.entry.anchors.is_empty());
}

#[test]
fn confirming_needs_anchors_of_this_project_and_code_that_is_still_there() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let mut f = fact(&p, "`handle_query` adds one");
    assert!(f.edit(&p, None).unwrap().is_empty(), "nothing asked");
    assert!(f.edit_as(&p, "elsewhere", Some(Edit::Confirm)).unwrap_err().contains("not of the project"));

    p.write("src/store.rs", "pub fn other() {}\n");
    let err = f.edit(&p, Some(Edit::Confirm)).unwrap_err();
    assert!(err.contains("Not confirmed: handle_query") && err.contains("rewrite the fact"), "{err}");

    let mut bare = fact(&p, "plain prose");
    assert!(bare.edit(&p, Some(Edit::Confirm)).unwrap_err().contains("no anchors"));
}

#[test]
fn an_edit_cannot_both_reanchor_and_confirm() {
    assert!(Edit::from_request(Some("text"), true).is_err());
    assert!(matches!(Edit::from_request(Some("text"), false), Ok(Some(Edit::Reanchor("text")))));
    assert!(matches!(Edit::from_request(None, true), Ok(Some(Edit::Confirm))));
    assert!(matches!(Edit::from_request(None, false), Ok(None)));
}

#[test]
fn a_store_update_can_replace_the_anchors() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let f = fact(&p, "`handle_query` adds one");
    let updated = f.store.update(&f.entry.id, Some(KEY), MemoryUpdate { anchors: Some(vec![]), ..Default::default() }).unwrap();
    assert!(updated.anchors.is_empty());
}
