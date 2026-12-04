//! Judging anchors when facts are recalled: each anchor is compared with the code of the checkout
//! now, from the graph and the disk (never git), and the worst one becomes a short suffix on the
//! fact's line in `memory search` and `memory list`.

use crate::anchoring::Checkout;
use crate::anchors::{status, Anchor, AnchorStatus};
use crate::store::MemoryEntry;
use graphmind_db::builder::skipped_by_default;
use graphmind_db::fingerprint::line_fingerprint;
use graphmind_db::paths::indexed_project_file;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

/// Longest suffix a line gets (leading space included); `--max-chars` leaves this much room.
pub const SUFFIX_MAX_CHARS: usize = 50;
/// Longest anchor name or file in a suffix.
const DETAIL_MAX_CHARS: usize = 32;
/// Days a file may stay ahead of the graph before the anchor is reported (`Stale`).
const DEFAULT_STALE_DAYS: u64 = 21;
const STALE_DAYS_ENV: &str = "GRAPHMIND_ANCHOR_STALE_DAYS";

/// How long an anchor may stay `Pending` before it is `Stale`: 21 days, or
/// `GRAPHMIND_ANCHOR_STALE_DAYS`.
pub fn stale_after() -> Duration {
    let days = std::env::var(STALE_DAYS_ENV).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(DEFAULT_STALE_DAYS);
    Duration::from_secs(days.saturating_mul(24 * 3600))
}

/// The state of one anchor, and what to show with it: the symbol for `Changed` and `Gone`, the file
/// for `Moved` (where it went) and `Stale` (what to rebuild).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judgement {
    pub status: AnchorStatus,
    pub detail: String,
}

impl Judgement {
    fn new(status: AnchorStatus, detail: &str) -> Self {
        Self { status, detail: detail.to_string() }
    }

    /// No verdict: the graph is not current for the code, or cannot be read.
    fn pending() -> Self {
        Self::new(AnchorStatus::Pending, "")
    }

    /// Whether the anchor asks for a re-check (or a rebuild), as opposed to `Moved`, which is shown
    /// without a warning.
    pub fn alerts(&self) -> bool {
        self.status >= AnchorStatus::Changed
    }
}

/// Whether `path` exists and was last modified more than `age` ago.
fn older_than(path: &Path, age: Duration) -> bool {
    std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e > age)
}

/// The state of `a` in `checkout` now. Without a usable graph there is no verdict (`Pending`).
pub fn judge(a: &Anchor, checkout: &Checkout, stale_after: Duration) -> Judgement {
    let Some(graph) = checkout.graph() else { return Judgement::pending() };
    let root = checkout.root();
    // A line anchor reads the file itself, so it has no rebuild to wait for.
    if a.line {
        return judge_lines(a, root, |p| graph.is_indexed_file(p));
    }
    if !graph.is_file_fresh(&a.file, root).unwrap_or(false) {
        // A file no build indexes (hidden, excluded) is never going to be current: not a reason to rebuild.
        let indexable = !skipped_by_default(root)(&a.file);
        return if indexable && older_than(&root.join(&a.file), stale_after) {
            Judgement::new(AnchorStatus::Stale, &a.file)
        } else {
            Judgement::pending()
        };
    }
    let Ok(defs) = graph.symbol_fingerprints(&a.symbol, root) else { return Judgement::pending() };
    match status(a, &defs, true) {
        AnchorStatus::Moved => {
            let to = defs.iter().find(|d| d.hash.as_ref().is_some_and(|h| a.hashes.contains(h))).map_or("", |d| d.file.as_str());
            Judgement::new(AnchorStatus::Moved, to)
        }
        other => Judgement::new(other, &a.symbol),
    }
}

/// A line anchor is judged on the lines of its file as they are on disk: there is nothing to wait
/// for a rebuild of.
fn judge_lines(a: &Anchor, root: &Path, indexed: impl Fn(&str) -> bool) -> Judgement {
    let Ok(path) = indexed_project_file(root, &a.file, indexed) else {
        return if root.join(&a.file).exists() { Judgement::pending() } else { Judgement::new(AnchorStatus::Gone, &a.symbol) };
    };
    let Ok(text) = std::fs::read_to_string(path) else { return Judgement::pending() };
    match line_fingerprint(&text, &a.symbol) {
        None => Judgement::new(AnchorStatus::Gone, &a.symbol),
        Some(h) if a.hashes.contains(&h) => Judgement::new(AnchorStatus::Ok, &a.symbol),
        Some(_) => Judgement::new(AnchorStatus::Changed, &a.symbol),
    }
}

/// Every anchor of `entry` with its state, in the entry's order.
pub fn judge_all<'a>(entry: &'a MemoryEntry, checkout: &Checkout, stale_after: Duration) -> Vec<(&'a Anchor, Judgement)> {
    entry.anchors.iter().map(|a| (a, judge(a, checkout, stale_after))).collect()
}

/// The suffix `entry`'s line gets: its worst anchor, `(+n)` for the other anchors that alert; none
/// when no anchor is worse than `Pending`. A moved symbol shows where it went, without a warning.
fn suffix(judged: &[(&Anchor, Judgement)]) -> Option<String> {
    let (_, worst) = judged.iter().max_by_key(|(_, j)| j.status)?;
    let others = judged.iter().filter(|(_, j)| j.alerts()).count().saturating_sub(1);
    let more = if others > 0 { format!(" (+{others})") } else { String::new() };
    let (prefix, tail_kept) = match worst.status {
        AnchorStatus::Changed => (" ⚠ changed: ", false),
        AnchorStatus::Gone => (" ⚠ gone: ", false),
        AnchorStatus::Stale => (" ⚠ graph needs rebuild: ", true),
        AnchorStatus::Moved => (" → moved to ", true),
        AnchorStatus::Ok | AnchorStatus::Pending => return None,
    };
    let room = SUFFIX_MAX_CHARS.saturating_sub(prefix.chars().count() + more.chars().count());
    Some(format!("{prefix}{}{more}", fit(&worst.detail, room.min(DETAIL_MAX_CHARS), tail_kept)))
}

/// `text` within `max` characters, cut with `…` at the end, or at the start when `keep_tail` (the
/// end of a path says more than its start).
fn fit(text: &str, max: usize, keep_tail: bool) -> String {
    // Names come from a file anyone may have edited: no line break may leave the suffix.
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let n = text.chars().count();
    if n <= max {
        return text;
    }
    let kept = max.saturating_sub(1);
    if keep_tail {
        format!("…{}", text.chars().skip(n - kept).collect::<String>())
    } else {
        format!("{}…", text.chars().take(kept).collect::<String>())
    }
}

/// The suffix of every entry of `entries` that has one, by id. The checkout is opened only when an
/// entry has anchors: `open` gives it with the memory key of its project, and only the facts of that
/// project are judged (an anchor says nothing about another checkout's code).
pub fn suffixes<'a>(
    entries: impl IntoIterator<Item = &'a MemoryEntry>,
    open: impl FnOnce() -> Option<(Checkout, String)>,
) -> HashMap<String, String> {
    let anchored: Vec<&MemoryEntry> = entries.into_iter().filter(|e| !e.anchors.is_empty() && !e.global).collect();
    if anchored.is_empty() {
        return HashMap::new();
    }
    let Some((checkout, key)) = open() else { return HashMap::new() };
    suffixes_in(anchored, &checkout, &key)
}

/// As [`suffixes`], for a checkout already open under memory key `key`.
pub fn suffixes_in<'a>(entries: impl IntoIterator<Item = &'a MemoryEntry>, checkout: &Checkout, key: &str) -> HashMap<String, String> {
    let stale = stale_after();
    entries
        .into_iter()
        .filter(|e| e.belongs_to(key))
        .filter_map(|e| suffix(&judge_all(e, checkout, stale)).map(|s| (e.id.clone(), s)))
        .collect()
}

/// The facts of the project with memory key `key` that carry a symbol anchor on `symbol` defined in
/// `file`, newest first. A line anchor says nothing about a definition.
pub fn facts_on_symbol<'a>(entries: &'a [MemoryEntry], key: &str, symbol: &str, file: &str) -> Vec<&'a MemoryEntry> {
    let on = |a: &Anchor| !a.line && a.symbol == symbol && a.file == file;
    let mut facts: Vec<&MemoryEntry> = entries.iter().filter(|e| e.belongs_to(key) && e.anchors.iter().any(on)).collect();
    facts.sort_by(|a, b| b.created.cmp(&a.created));
    facts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor(symbol: &str) -> Anchor {
        Anchor { symbol: symbol.into(), file: "a.rs".into(), line: false, hashes: vec![] }
    }

    fn j(status: AnchorStatus, detail: &str) -> Judgement {
        Judgement { status, detail: detail.into() }
    }

    #[test]
    fn the_worst_anchor_gives_the_suffix_and_the_others_are_counted() {
        let (a, b, c) = (anchor("a"), anchor("b"), anchor("c"));
        let judged = [(&a, j(AnchorStatus::Ok, "a")), (&b, j(AnchorStatus::Changed, "b")), (&c, j(AnchorStatus::Gone, "c"))];
        assert_eq!(suffix(&judged).as_deref(), Some(" ⚠ gone: c (+1)"));
    }

    #[test]
    fn ok_pending_and_no_anchor_have_no_suffix() {
        let a = anchor("a");
        assert_eq!(suffix(&[(&a, j(AnchorStatus::Ok, "a")), (&a, j(AnchorStatus::Pending, ""))]), None);
        assert_eq!(suffix(&[]), None);
    }

    #[test]
    fn moved_has_no_warning_and_keeps_the_end_of_the_path() {
        let a = anchor("a");
        let long = "crates/graphmind-mcp/src/handlers/some_long_file_name.rs";
        let s = suffix(&[(&a, j(AnchorStatus::Moved, long))]).unwrap();
        assert!(s.starts_with(" → moved to …") && s.ends_with("file_name.rs") && !s.contains('⚠'), "{s}");
    }

    #[test]
    fn no_suffix_is_longer_than_fifty_characters() {
        let a = anchor("a");
        let long = "x".repeat(80);
        for status in [AnchorStatus::Changed, AnchorStatus::Gone, AnchorStatus::Stale, AnchorStatus::Moved] {
            let judged = [(&a, j(status, &long)), (&a, j(AnchorStatus::Gone, &long)), (&a, j(AnchorStatus::Gone, &long))];
            let s = suffix(&judged).unwrap();
            assert!(s.chars().count() <= SUFFIX_MAX_CHARS, "{status:?}: {s} ({})", s.chars().count());
        }
    }

    #[test]
    fn a_name_with_a_line_break_stays_on_one_line() {
        let a = anchor("a");
        let s = suffix(&[(&a, j(AnchorStatus::Changed, "evil\nname"))]).unwrap();
        assert_eq!(s, " ⚠ changed: evil name");
    }

    #[test]
    fn fit_cuts_on_characters() {
        assert_eq!(fit("héllo wörld", 6, false), "héllo…");
        assert_eq!(fit("héllo wörld", 6, true), "…wörld");
        assert_eq!(fit("short", 32, false), "short");
    }
}
