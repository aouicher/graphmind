//! Memory anchors: a fact names the code it is about, and recall compares that code's current
//! fingerprint with the ones accepted for the fact. An alert means "re-check", never "false".

use serde::{Deserialize, Serialize};

pub use graphmind_db::fingerprint::{fingerprint, Definition};

/// Most accepted fingerprints an anchor keeps: a confirmation past that drops the oldest, so a
/// checkout still on that version sees "re-check" again (an alert too many, never one missed).
pub const MAX_HASHES: usize = 8;

/// A code location a fact depends on: a symbol, or the lines of a file that name it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Anchor {
    pub symbol: String,
    pub file: String,
    /// Line anchor: the name is not a graph symbol; the fingerprint covers the lines of `file`
    /// that contain it as a whole word.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub line: bool,
    /// Accepted fingerprints (rule v1), oldest first. At most [`MAX_HASHES`].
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

impl AnchorStatus {
    /// How the status reads in `memory check`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Pending => "pending",
            Self::Moved => "moved",
            Self::Changed => "changed",
            Self::Gone => "gone",
            Self::Stale => "graph needs rebuild",
        }
    }
}

/// Status of a symbol anchor (line anchors are judged on the file's lines, not here).
/// `file_fresh`: whether the graph is current for the anchored file (`is_file_fresh`); `defs`:
/// every definition of the anchor's name (`symbol_fingerprints`). A definition without a
/// fingerprint gives no verdict: in the anchored file it makes the anchor Pending, elsewhere it
/// keeps a homonym in a file not rebuilt yet from deciding Moved against Gone.
pub fn status(a: &Anchor, defs: &[Definition], file_fresh: bool) -> AnchorStatus {
    if !file_fresh {
        return AnchorStatus::Pending;
    }
    let known = |d: &Definition| d.hash.as_ref().is_some_and(|h| a.hashes.contains(h));
    let (here, elsewhere): (Vec<&Definition>, Vec<&Definition>) = defs.iter().partition(|d| d.file == a.file);
    let judged = if here.is_empty() { &elsewhere } else { &here };
    if judged.iter().any(|d| d.hash.is_none()) {
        return AnchorStatus::Pending;
    }
    match (here.is_empty(), judged.iter().any(|d| known(d))) {
        (false, true) => AnchorStatus::Ok,
        (false, false) => AnchorStatus::Changed,
        (true, true) => AnchorStatus::Moved,
        (true, false) => AnchorStatus::Gone,
    }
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

    fn def(file: &str, hash: Option<&str>) -> Definition {
        Definition { file: file.into(), hash: hash.map(Into::into) }
    }

    #[test]
    fn ok_when_the_anchored_file_has_an_accepted_fingerprint() {
        let a = anchor("a.rs", &["h0", "h1"]);
        assert_eq!(status(&a, &[def("a.rs", Some("h1"))], true), AnchorStatus::Ok);
        assert_eq!(status(&a, &[def("a.rs", Some("hx")), def("a.rs", Some("h0"))], true), AnchorStatus::Ok);
        // A homonym in a file not rebuilt yet does not block a verdict on the anchored file.
        assert_eq!(status(&a, &[def("a.rs", Some("h0")), def("b.rs", None)], true), AnchorStatus::Ok);
    }

    #[test]
    fn changed_when_the_anchored_file_has_only_unknown_fingerprints() {
        let a = anchor("a.rs", &["h0"]);
        assert_eq!(status(&a, &[def("a.rs", Some("h9"))], true), AnchorStatus::Changed);
        // A known copy elsewhere does not make a changed definition Ok or Moved.
        assert_eq!(status(&a, &[def("a.rs", Some("h9")), def("b.rs", Some("h0"))], true), AnchorStatus::Changed);
    }

    #[test]
    fn moved_when_an_accepted_fingerprint_is_in_another_fresh_file() {
        let a = anchor("a.rs", &["h0"]);
        assert_eq!(status(&a, &[def("b.rs", Some("h0"))], true), AnchorStatus::Moved);
    }

    #[test]
    fn gone_when_no_fresh_file_has_an_accepted_fingerprint() {
        let a = anchor("a.rs", &["h0"]);
        assert_eq!(status(&a, &[], true), AnchorStatus::Gone);
        // Deleted symbol, homonym elsewhere in a fresh file: Gone, not Changed.
        assert_eq!(status(&a, &[def("b.rs", Some("h7"))], true), AnchorStatus::Gone);
    }

    #[test]
    fn pending_when_the_anchored_file_or_a_homonym_is_not_fresh() {
        let a = anchor("a.rs", &["h0"]);
        // The anchored file changed since the build, with or without a definition left in the graph.
        assert_eq!(status(&a, &[], false), AnchorStatus::Pending);
        assert_eq!(status(&a, &[def("a.rs", Some("h9"))], false), AnchorStatus::Pending);
        // Moved, but the target file is not rebuilt yet (acceptance #7).
        assert_eq!(status(&a, &[def("b.rs", None)], true), AnchorStatus::Pending);
        // Deleted, homonym in a file not rebuilt yet (acceptance #8).
        assert_eq!(status(&a, &[def("b.rs", Some("h7")), def("c.rs", None)], true), AnchorStatus::Pending);
    }

    #[test]
    fn missing_content_is_pending_never_changed_or_gone() {
        // symbol_fingerprints gives no fingerprint for a row without content (acceptance #15).
        let a = anchor("a.rs", &["h0"]);
        assert_eq!(status(&a, &[def("a.rs", None)], true), AnchorStatus::Pending);
        assert_eq!(status(&a, &[def("a.rs", None), def("a.rs", Some("h9"))], true), AnchorStatus::Pending);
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
