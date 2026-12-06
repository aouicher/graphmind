//! Editing a fact's anchors: new text anchors it again on the current code, `--confirm` says "still
//! true" and accepts the current code, whichever surface (CLI, MCP) the edit comes from.

use crate::anchoring::{anchor_fact, code_language, hashes_of, line_anchor, Checkout, Skip};
use crate::anchors::{Anchor, MAX_HASHES};
use crate::store::{MemoryStore, MemoryUpdate};
use graphmind_db::fingerprint::file_definitions;

/// What an edit does to a fact's anchors.
pub enum Edit<'a> {
    /// The fact has new text: anchor it again on the names the text cites; the accepted
    /// fingerprints start over.
    Reanchor(&'a str),
    /// The fact is still true: the current fingerprint of each anchor joins its accepted ones.
    Confirm,
}

impl<'a> Edit<'a> {
    /// The edit a request asks for; `Err` when it asks for both.
    pub fn from_request(content: Option<&'a str>, confirm: bool) -> Result<Option<Self>, String> {
        match (content, confirm) {
            (Some(_), true) => Err("content and confirm cannot be combined: new content anchors the fact again".into()),
            (Some(content), false) => Ok(Some(Self::Reanchor(content))),
            (None, true) => Ok(Some(Self::Confirm)),
            (None, false) => Ok(None),
        }
    }
}

/// The anchors an edit sets, and the report lines to show after it.
#[derive(Debug)]
struct Refreshed {
    anchors: Vec<Anchor>,
    report: Vec<String>,
}

/// Sets `changes.anchors` for `edit` of fact `id`, and returns the report lines to show once the
/// update is saved. `checkout` is the checkout of the project whose memory key is its second
/// element; a fact of another project, or a global one, is left as it is (`Err` for a confirm: it
/// has nothing to confirm there). An unknown `id` is left to `MemoryStore::update` to report.
pub fn apply_edit(
    store: &MemoryStore,
    id: &str,
    project: Option<&str>,
    edit: Option<Edit>,
    checkout: Option<(&Checkout, &str)>,
    changes: &mut MemoryUpdate,
    hint: impl Fn(&str) -> String,
) -> Result<Vec<String>, String> {
    let (Some(edit), Ok(entry)) = (edit, store.get(id, project)) else { return Ok(Vec::new()) };
    let here = checkout.filter(|(_, key)| entry.belongs_to(key)).map(|(c, _)| c);
    let refreshed = match edit {
        Edit::Reanchor(content) => here.map(|c| {
            let a = anchor_fact(content, &[], c);
            let report = a.report(hint);
            Refreshed { anchors: a.anchors, report }
        }),
        Edit::Confirm if entry.anchors.is_empty() => return Err("Nothing to confirm: this fact has no anchors".into()),
        Edit::Confirm => {
            let c = here.ok_or("Nothing to confirm here: this fact is not of the project this checkout belongs to")?;
            Some(confirm(&entry.anchors, c)?)
        }
    };
    Ok(refreshed.map_or_else(Vec::new, |r| {
        changes.anchors = Some(r.anchors);
        r.report
    }))
}

/// The fingerprints of what `a` names in the working tree now: one per definition of the symbol in
/// its file, or the one of its lines. They come from the file on disk, which may be ahead of the
/// graph recall judges against.
fn current_hashes(checkout: &Checkout, a: &Anchor) -> Result<Vec<String>, Skip> {
    let rel = checkout.relative(&a.file).ok_or_else(|| Skip::NotIndexed(a.file.clone()))?;
    let text = checkout.read(&rel)?;
    if a.line {
        return line_anchor(&a.symbol, &rel, &text).map(|l| l.hashes);
    }
    let language = code_language(checkout, &rel).ok_or_else(|| Skip::NotInFile(rel.clone()))?;
    let defs = file_definitions(&rel, &text, &language).map_err(|e| Skip::Failed(format!("{rel}: {e}")))?;
    let hashes: Vec<String> = hashes_of(&defs, &a.symbol).into_iter().map(String::from).collect();
    if hashes.is_empty() {
        Err(Skip::NotInFile(rel))
    } else {
        Ok(hashes)
    }
}

/// Why `skip` left an anchor unconfirmed.
fn why_not(skip: Skip) -> String {
    match skip {
        Skip::NotInFile(file) => format!("not found in {file}; rewrite the fact"),
        Skip::NotIndexed(file) => format!("{file} is not readable in this checkout"),
        Skip::Failed(e) => e,
        Skip::Ambiguous(_) | Skip::Namespace | Skip::NotASymbol | Skip::OtherQualifier | Skip::NoGit | Skip::ScanCapped | Skip::TooMany => "cannot be checked".into(),
    }
}

/// Says "still true" for each anchor: its current fingerprint joins the accepted ones, the oldest
/// dropped past [`MAX_HASHES`]. An anchor whose code is gone from its file is left as it was and
/// reported; `Err` when no anchor could be confirmed.
fn confirm(anchors: &[Anchor], checkout: &Checkout) -> Result<Refreshed, String> {
    let mut confirmed = Vec::new();
    let mut failed = Vec::new();
    let out = anchors
        .iter()
        .map(|a| match current_hashes(checkout, a) {
            Ok(current) => {
                let mut next = a.clone();
                for h in current {
                    next.hashes.retain(|old| *old != h);
                    next.hashes.push(h);
                }
                next.hashes.drain(..next.hashes.len().saturating_sub(MAX_HASHES));
                confirmed.push(a.symbol.clone());
                next
            }
            Err(why) => {
                failed.push(format!("Not confirmed: {} ({})", a.symbol, why_not(why)));
                a.clone()
            }
        })
        .collect();
    if confirmed.is_empty() {
        return Err(failed.join("\n"));
    }
    let report = std::iter::once(format!("Confirmed: {}", confirmed.join(", "))).chain(failed).collect();
    Ok(Refreshed { anchors: out, report })
}
