//! Anchoring a fact when it is saved, against a real checkout and its graph.

mod common;

use common::Project;
use graphmind_memory::anchoring::{anchor_fact, Anchoring, Checkout, MAX_SCANNED_FILES};
use graphmind_memory::anchors::{status, AnchorStatus};

impl Project {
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
fn a_ruby_module_reopened_in_several_files_is_a_namespace_and_left_out_quietly() {
    let deposits = "module Bank\n  module BankTransactions\n    class Deposit\n      def amount; end\n    end\n  end\nend\n";
    let imports = "module Bank\n  module BankTransactions\n    class Import\n      def rows; end\n    end\n  end\nend\n";
    let client = "module Dfns\n  def self.call; end\nend\n";
    let p = Project::new(
        &[("app/models/bank_transactions/deposit.rb", deposits), ("app/forms/bank_transactions/import.rb", imports), ("app/lib/dfns.rb", client)],
        true,
    );
    let a = p.anchor("Deposits live under `BankTransactions`; `Dfns` wraps the custody API", &[]);
    assert_eq!(anchored(&a), [("Dfns".into(), "app/lib/dfns.rb".into(), false)], "a module defined once still anchors");
    assert_eq!(report(&a), ["Anchored: Dfns (app/lib/dfns.rb)"]);
    assert!(a.missing().is_empty());
    let asked = p.anchor("", &["Bank::BankTransactions"]);
    assert_eq!(report(&asked), ["Not anchored: BankTransactions (a namespace; pass BankTransactions to anchor one of its files)"]);
    p.write("app/forms/bank_transactions/import.rb", &imports.replace("rows", "lines"));
    let edited = p.anchor("Deposits live under `BankTransactions`", &[]);
    assert!(report(&edited).is_empty(), "a namespace file changed in the session: {:?}", report(&edited));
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
fn a_qualifier_picks_the_definition_and_a_bare_generic_word_is_not_reported() {
    let p = Project::new(&[("src/store.rs", STORE), ("src/cache.rs", CACHE)], true);
    let a = p.anchor("`Cache::new` is cheap; `new` is everywhere", &[]);
    assert_eq!(anchored(&a), [("new".into(), "src/cache.rs".into(), false)]);
    assert!(!report(&a).iter().any(|l| l.contains("Not anchored: new")), "{:?}", report(&a));
}

#[test]
fn a_name_not_found_is_reported_once() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let a = p.anchor("`a.toLowerCase()` and `b.toLowerCase()`", &[]);
    assert_eq!(report(&a).iter().filter(|l| l.starts_with("Not anchored: toLowerCase ")).count(), 1, "{:?}", report(&a));
}

#[test]
fn prose_words_are_never_anchored() {
    let p = Project::new(&[("src/store.rs", STORE)], true);
    let a = p.anchor("status and consolidate work; new things", &[]);
    assert!(a.anchors.is_empty() && a.skipped.is_empty(), "{a:?}");
}

#[test]
fn a_name_the_graph_does_not_define_gets_a_line_anchor_explicitly_or_through_a_cited_file() {
    // Python module constants are not graph symbols, so they get line anchors.
    let fmt = "LIMIT_MATCHES = 5\n\ndef cap(v):\n    return v[:LIMIT_MATCHES]\n";
    let p = Project::new(&[("src/formatting.py", fmt)], true);
    let explicit = p.anchor("gm_fn caps matches", &["LIMIT_MATCHES@src/formatting.py"]);
    assert_eq!(anchored(&explicit), [("LIMIT_MATCHES".into(), "src/formatting.py".into(), true)]);
    let cited = p.anchor("`LIMIT_MATCHES` in formatting.py caps matches", &[]);
    assert_eq!(cited.anchors, explicit.anchors);
    let alone = p.anchor("`LIMIT_MATCHES` caps matches", &[]);
    assert!(note_for(&alone, "LIMIT_MATCHES").contains("not a symbol"), "{:?}", report(&alone));

    p.write("src/formatting.py", &fmt.replace("= 5", "= 10"));
    let changed = p.anchor("", &["LIMIT_MATCHES@src/formatting.py"]);
    assert_ne!(changed.anchors[0].hashes, explicit.anchors[0].hashes);
}

#[test]
fn a_rust_constant_or_enum_variant_is_anchored_on_its_definition() {
    let src = "pub const LIMIT_MATCHES: usize = 5;\n\npub enum Skip {\n    NotASymbol,\n    Ambiguous(usize),\n}\n";
    let p = Project::new(&[("src/formatting.rs", src)], true);
    let a = p.anchor("`LIMIT_MATCHES` caps matches; `Skip::Ambiguous` counts them", &[]);
    assert_eq!(
        anchored(&a),
        [("LIMIT_MATCHES".into(), "src/formatting.rs".into(), false), ("Ambiguous".into(), "src/formatting.rs".into(), false)]
    );
    assert!(a.missing().is_empty(), "{:?}", report(&a));
}

#[test]
fn a_ruby_constant_is_anchored_on_its_definition() {
    let src = "class Customer\n  TAG_TILVEST = 'tilvest'.freeze\n\n  def tilvest?\n    tags.include?(TAG_TILVEST)\n  end\nend\n";
    let p = Project::new(&[("app/models/customer.rb", src)], true);
    let a = p.anchor("Only `Customer::TAG_TILVEST` names Tilvest", &[]);
    assert_eq!(anchored(&a), [("TAG_TILVEST".into(), "app/models/customer.rb".into(), false)]);
    assert!(a.missing().is_empty(), "{:?}", report(&a));
}

#[test]
fn a_cited_file_picks_among_several_definitions() {
    let customer = "class Customer\n  STATUSES = %w[active closed].freeze\nend\n";
    let wallet = "class Wallet\n  STATUSES = %w[open].freeze\nend\n";
    let p = Project::new(&[("app/models/customer.rb", customer), ("app/models/wallet.rb", wallet)], true);
    let a = p.anchor("`STATUSES` in `app/models/customer.rb` must match the enum", &[]);
    assert_eq!(anchored(&a), [("STATUSES".into(), "app/models/customer.rb".into(), false)]);
}

#[test]
fn a_qualified_constant_is_anchored_even_when_a_class_elsewhere_has_its_name() {
    let payments = "module Payments\n  NotFound = Class.new(StandardError)\nend\n";
    let other = "class NotFound\n  def message; end\nend\n";
    let p = Project::new(&[("app/lib/payments.rb", payments), ("app/lib/not_found.rb", other)], true);
    let a = p.anchor("`Payments::NotFound` is rescued by the controller", &[]);
    assert_eq!(anchored(&a), [("NotFound".into(), "app/lib/payments.rb".into(), false)]);
}

#[test]
fn a_struct_wins_over_the_variant_of_the_same_name_next_to_it() {
    let src = "pub struct Request;\n\npub enum Message {\n    Request(Request),\n}\n";
    let p = Project::new(&[("src/message.rs", src)], true);
    let expected = [("Request".to_string(), "src/message.rs".to_string(), false)];
    assert_eq!(anchored(&p.anchor("`Request` is sent as is", &[])), expected);
    assert_eq!(anchored(&p.anchor("", &["Request@src/message.rs"])), expected);
    let qualified = p.anchor("`Message::Request` wraps it", &[]);
    assert_eq!(qualified.anchors[0].hashes, p.anchor("`Request`", &[]).anchors[0].hashes, "the struct's body");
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
    assert!(note_for(&a, "new").contains("not under that qualifier"), "{a:?}");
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
    let a = "LIMIT_MATCHES = 5\n";
    let p = Project::new(&[("src/a/formatting.py", a), ("src/b/formatting.py", a)], true);
    assert!(p.anchor("`LIMIT_MATCHES` lives in formatting.py", &[]).anchors.is_empty());
    let one = p.anchor("`LIMIT_MATCHES` lives in a/formatting.py", &[]);
    assert_eq!(anchored(&one), [("LIMIT_MATCHES".into(), "src/a/formatting.py".into(), true)]);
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
