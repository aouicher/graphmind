//! Memory anchors: a fact names the code it is about, and recall compares that code's current
//! fingerprint with the ones accepted for the fact. An alert means "re-check", never "false".

use serde::{Deserialize, Serialize};

/// The single fingerprint function (rule v1), used on the working-tree text when a fact is saved
/// and on `symbols.content` when it is recalled. It lives in `graphmind-db`, which this crate
/// depends on, so that `GraphQueries::symbol_fingerprints` can call it too.
pub use graphmind_db::fingerprint::fingerprint;

/// A code location a fact depends on: a symbol, or the lines of a file that name it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Anchor {
    pub symbol: String,
    pub file: String,
    /// Line anchor: the name is not a graph symbol; the fingerprint covers the lines of `file`
    /// that contain it as a whole word.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub line: bool,
    /// Accepted fingerprints (rule v1), oldest first. At most 8.
    pub hashes: Vec<String>,
}

/// State of an anchor against the current checkout, from best to worst. Never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AnchorStatus {
    Ok,
    /// The graph is not current for a file involved: no verdict yet.
    Pending,
    /// Not in the anchored file any more, found unchanged in another (fresh) file.
    Moved,
    /// Still defined in the anchored file, with a fingerprint the fact never accepted.
    Changed,
    /// Defined nowhere with an accepted fingerprint, and every candidate file is fresh.
    Gone,
    /// Pending for too long: the graph needs a rebuild.
    Stale,
}

/// Status of a symbol anchor. `defs` holds `(file, fingerprint, file_is_fresh)` for every
/// definition of the anchor's name in the graph, as `GraphQueries::symbol_fingerprints` returns
/// them. A definition that is not fresh (file newer than the graph, or no `content`) never gives
/// a verdict: in the anchored file it makes the anchor Pending instead of Ok/Changed, elsewhere
/// it keeps Moved and Gone apart. The anchored file's own freshness when it has no definition
/// left is the caller's check.
pub fn status(a: &Anchor, defs: &[(String, String, bool)]) -> AnchorStatus {
    let known = |h: &String| a.hashes.contains(h);
    let here: Vec<_> = defs.iter().filter(|(f, _, _)| *f == a.file).collect();
    if !here.is_empty() {
        if here.iter().any(|(_, _, fresh)| !fresh) {
            return AnchorStatus::Pending;
        }
        return if here.iter().any(|(_, h, _)| known(h)) { AnchorStatus::Ok } else { AnchorStatus::Changed };
    }
    // Nothing left in the anchored file: look elsewhere, but only once every candidate file is
    // current, so that a homonym in a file not rebuilt yet never decides Moved against Gone.
    if defs.iter().any(|(_, _, fresh)| !fresh) {
        return AnchorStatus::Pending;
    }
    if defs.iter().any(|(_, h, _)| known(h)) { AnchorStatus::Moved } else { AnchorStatus::Gone }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor(file: &str, hashes: &[&str]) -> Anchor {
        Anchor {
            symbol: "handle".into(),
            file: file.into(),
            line: false,
            hashes: hashes.iter().map(|h| h.to_string()).collect(),
        }
    }

    fn def(file: &str, hash: &str, fresh: bool) -> (String, String, bool) {
        (file.into(), hash.into(), fresh)
    }

    #[test]
    fn ok_when_the_anchored_file_has_an_accepted_fingerprint() {
        let a = anchor("a.rs", &["h0", "h1"]);
        assert_eq!(status(&a, &[def("a.rs", "h1", true)]), AnchorStatus::Ok);
        assert_eq!(status(&a, &[def("a.rs", "hx", true), def("a.rs", "h0", true)]), AnchorStatus::Ok);
    }

    #[test]
    fn changed_when_the_anchored_file_has_only_unknown_fingerprints() {
        let a = anchor("a.rs", &["h0"]);
        assert_eq!(status(&a, &[def("a.rs", "h9", true)]), AnchorStatus::Changed);
        // A known copy elsewhere does not make a changed definition Ok or Moved.
        assert_eq!(status(&a, &[def("a.rs", "h9", true), def("b.rs", "h0", true)]), AnchorStatus::Changed);
    }

    #[test]
    fn moved_when_an_accepted_fingerprint_is_in_another_fresh_file() {
        let a = anchor("a.rs", &["h0"]);
        assert_eq!(status(&a, &[def("b.rs", "h0", true)]), AnchorStatus::Moved);
    }

    #[test]
    fn gone_when_no_fresh_file_has_an_accepted_fingerprint() {
        let a = anchor("a.rs", &["h0"]);
        assert_eq!(status(&a, &[]), AnchorStatus::Gone);
        // Deleted symbol, homonym elsewhere in a fresh file: Gone, not Changed.
        assert_eq!(status(&a, &[def("b.rs", "h7", true)]), AnchorStatus::Gone);
    }

    #[test]
    fn pending_when_the_target_or_a_homonym_is_not_fresh() {
        let a = anchor("a.rs", &["h0"]);
        // Moved, but the target file is not rebuilt yet (acceptance #7).
        assert_eq!(status(&a, &[def("b.rs", "h0", false)]), AnchorStatus::Pending);
        // Deleted, homonym in a file not rebuilt yet (acceptance #8).
        assert_eq!(status(&a, &[def("b.rs", "h7", false)]), AnchorStatus::Pending);
        assert_eq!(status(&a, &[def("b.rs", "h7", true), def("c.rs", "h8", false)]), AnchorStatus::Pending);
        // The anchored file itself is newer than the graph.
        assert_eq!(status(&a, &[def("a.rs", "h9", false)]), AnchorStatus::Pending);
    }

    #[test]
    fn missing_content_is_pending_never_changed_or_gone() {
        // symbol_fingerprints reports a definition without content as ("", not fresh) (acceptance #15).
        let a = anchor("a.rs", &["h0"]);
        assert_eq!(status(&a, &[def("a.rs", "", false)]), AnchorStatus::Pending);
        assert_eq!(status(&a, &[def("b.rs", "", false)]), AnchorStatus::Pending);
    }

    #[test]
    fn worst_status_orders_last() {
        let all = [AnchorStatus::Ok, AnchorStatus::Pending, AnchorStatus::Moved, AnchorStatus::Changed, AnchorStatus::Gone, AnchorStatus::Stale];
        assert!(all.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn line_flag_is_omitted_when_false() {
        let json = serde_json::to_string(&anchor("a.rs", &["h0"])).unwrap();
        assert_eq!(json, r#"{"symbol":"handle","file":"a.rs","hashes":["h0"]}"#);
        let back: Anchor = serde_json::from_str(&json).unwrap();
        assert!(!back.line);
    }
}
