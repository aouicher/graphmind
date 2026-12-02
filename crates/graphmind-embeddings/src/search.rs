use crate::engine::EmbeddingEngine;
use crate::store::{EmbeddingStore, NewEmbeddingRow, bytes_to_float32, float32_to_bytes};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub symbol_name: String,
    pub symbol_kind: String,
    pub file: String,
    pub text: String,
    pub score: f64,
}

fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    let mut dot = 0.0_f64;
    let mut norm_a = 0.0_f64;
    let mut norm_b = 0.0_f64;
    for i in 0..a.len().min(b.len()) {
        let ai = a[i] as f64;
        let bi = b[i] as f64;
        dot += ai * bi;
        norm_a += ai * ai;
        norm_b += bi * bi;
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom == 0.0 { 0.0 } else { dot / denom }
}

fn search_single(query_vec: &[f32], rows: &[(String, String, String, String, Vec<f32>)], limit: usize) -> Vec<SearchResult> {
    let mut scored: Vec<SearchResult> = rows
        .iter()
        .map(|(name, kind, file, text, emb)| SearchResult {
            symbol_name: name.clone(),
            symbol_kind: kind.clone(),
            file: file.clone(),
            text: text.clone(),
            score: cosine_similarity(query_vec, emb),
        })
        .collect();
    scored.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.symbol_name.cmp(&b.symbol_name))
    });
    scored.truncate(limit);
    scored
}

fn rrf_merge(rankings: &[Vec<SearchResult>], k: usize) -> Vec<SearchResult> {
    let mut scores: HashMap<String, (SearchResult, f64)> = HashMap::new();

    for ranking in rankings {
        for (i, r) in ranking.iter().enumerate() {
            let key = format!("{}:{}", r.file, r.symbol_name);
            let rrf_score = 1.0 / (k + i + 1) as f64;
            scores
                .entry(key)
                .and_modify(|(_, s)| *s += rrf_score)
                .or_insert_with(|| (r.clone(), rrf_score));
        }
    }

    let mut results: Vec<SearchResult> = scores
        .into_values()
        .map(|(mut r, s)| {
            r.score = s;
            r
        })
        .collect();
    results.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.symbol_name.cmp(&b.symbol_name))
    });
    results
}

/// Semantic search over memory entries stored in a flat embedding DB.
/// Memory entries use `symbol_name` = entry id, `symbol_kind` = "memory", `file` = "".
pub fn semantic_search_memory(
    db_path: &Path,
    query: &str,
    embed_fn: &dyn Fn(&str) -> Option<Vec<f32>>,
    limit: usize,
) -> Vec<SearchResult> {
    semantic_search(db_path, query, embed_fn, limit, Some("memory"))
}

/// Store the vector of memory entry `id` for `text`, replacing any previous one. Embeds first,
/// then swaps the row in one transaction: a failed embed or write leaves the old row (stale, but
/// search ignores rows whose text no longer matches the entry) rather than none. Returns whether
/// the row was written.
pub fn reindex_memory(db_path: &Path, engine: &dyn EmbeddingEngine, id: &str, text: &str) -> bool {
    let Ok(vector) = engine.embed(text) else { return false };
    let Ok(store) = EmbeddingStore::open(db_path) else { return false };
    store
        .replace_symbol(&NewEmbeddingRow {
            symbol_name: id.to_string(),
            symbol_kind: "memory".to_string(),
            file: String::new(),
            text: text.to_string(),
            embedding: float32_to_bytes(&vector),
        })
        .is_ok()
}

/// Drop the vectors of deleted memory entries (best-effort, like `reindex_memory`): a row left
/// behind keeps the entry's old text in the file. Opens nothing when the file doesn't exist.
/// Returns the rows deleted.
pub fn forget_memories(db_path: &Path, ids: &[String]) -> usize {
    if ids.is_empty() || !db_path.exists() {
        return 0;
    }
    EmbeddingStore::open(db_path).and_then(|s| s.delete_symbols(ids)).unwrap_or(0)
}

/// What `reindex_memories` found and did. Counts only: never entry text.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MemoryReindexReport {
    /// Entries with no vector.
    pub missing: usize,
    /// Entries with empty (or whitespace-only) text: not sent, since providers refuse empty input
    /// and one would fail its whole batch. A vector left from their earlier text is deleted with
    /// the orphans: it still holds that text.
    pub empty: usize,
    /// Entries whose vector was made from other text (or that have more than one row).
    pub stale: usize,
    /// Entries embedded and written (on a dry run: 0).
    pub embedded: usize,
    /// Entries whose batch failed to embed or write; they keep their old row, if any.
    pub failed: usize,
    /// Rows whose entry no longer exists (deleted on a real run).
    pub orphans: usize,
    /// Free pages before and after the compaction (on a dry run: both the current count).
    pub free_pages_before: i64,
    pub free_pages_after: i64,
    /// The first embedding or write error, for the caller to show.
    pub first_error: Option<String>,
}

/// Bring the memory vector file in step with the entries: embed entries with no row or a stale
/// one, in batches of `batch` (`all` re-embeds every entry, for a model change), delete rows of
/// entries that no longer exist, then compact the file so deleted text isn't left in free pages.
///
/// `entries` is every memory entry as (id, text). Pass `entries_complete = false` when a memory
/// file couldn't be read in full: orphans are then counted but not deleted, since their entries
/// may be the unread ones. A batch that fails loses only itself; the rest go on.
pub fn reindex_memories(
    db_path: &Path,
    engine: &dyn EmbeddingEngine,
    entries: &[(String, String)],
    entries_complete: bool,
    options: ReindexOptions,
) -> rusqlite::Result<MemoryReindexReport> {
    let store = EmbeddingStore::open(db_path)?;
    let mut rows: HashMap<String, Vec<String>> = HashMap::new();
    for row in store.all()?.into_iter().filter(|r| r.symbol_kind == "memory") {
        rows.entry(row.symbol_name).or_default().push(row.text);
    }

    let mut report = MemoryReindexReport::default();
    let mut todo: Vec<&(String, String)> = Vec::new();
    let mut emptied: Vec<String> = Vec::new();
    for entry in entries {
        if entry.1.trim().is_empty() {
            report.empty += 1;
            if rows.contains_key(&entry.0) {
                emptied.push(entry.0.clone());
            }
            continue;
        }
        match rows.get(&entry.0) {
            None => {
                report.missing += 1;
                todo.push(entry);
            }
            Some(texts) if texts.len() != 1 || texts[0] != entry.1 => {
                report.stale += 1;
                todo.push(entry);
            }
            Some(_) if options.all => todo.push(entry),
            Some(_) => {}
        }
    }
    let live: HashSet<&str> = entries.iter().map(|e| e.0.as_str()).collect();
    let orphans: Vec<String> = rows.keys().filter(|id| !live.contains(id.as_str())).cloned().collect();
    report.orphans = orphans.len();

    if options.dry_run {
        report.free_pages_before = store.free_pages()?;
        report.free_pages_after = report.free_pages_before;
        return Ok(report);
    }

    for chunk in todo.chunks(options.batch.max(1)) {
        let texts: Vec<&str> = chunk.iter().map(|e| e.1.as_str()).collect();
        let vectors = match engine.embed_batch(&texts) {
            Ok(v) if v.len() == chunk.len() => v,
            Ok(v) => {
                report.failed += chunk.len();
                report.first_error.get_or_insert_with(|| format!("{} vectors returned for {} texts", v.len(), chunk.len()));
                continue;
            }
            Err(e) => {
                report.failed += chunk.len();
                report.first_error.get_or_insert_with(|| e.to_string());
                continue;
            }
        };
        for (entry, vector) in chunk.iter().zip(vectors) {
            let written = store.replace_symbol(&NewEmbeddingRow {
                symbol_name: entry.0.clone(),
                symbol_kind: "memory".to_string(),
                file: String::new(),
                text: entry.1.clone(),
                embedding: float32_to_bytes(&vector),
            });
            match written {
                Ok(()) => report.embedded += 1,
                Err(e) => {
                    report.failed += 1;
                    report.first_error.get_or_insert_with(|| e.to_string());
                }
            }
        }
    }

    if entries_complete && !orphans.is_empty() {
        store.delete_symbols(&orphans)?;
    }
    store.delete_symbols(&emptied)?;
    report.free_pages_before = store.free_pages()?;
    report.free_pages_after = store.compact()?;
    Ok(report)
}

/// Options for `reindex_memories`.
#[derive(Debug, Clone, Copy)]
pub struct ReindexOptions {
    /// Entries per embedding call.
    pub batch: usize,
    /// Re-embed every entry, not only missing and stale ones.
    pub all: bool,
    /// Count only; change nothing.
    pub dry_run: bool,
}

pub fn semantic_search(
    db_path: &Path,
    query: &str,
    embed_fn: &dyn Fn(&str) -> Option<Vec<f32>>,
    limit: usize,
    kind_filter: Option<&str>,
) -> Vec<SearchResult> {
    semantic_search_excluding(db_path, query, embed_fn, limit, kind_filter, &HashSet::new())
}

/// Like `semantic_search`, leaving out symbols in `exclude_files` before ranking, so excluded
/// hits don't take places in the top `limit`.
pub fn semantic_search_excluding(
    db_path: &Path,
    query: &str,
    embed_fn: &dyn Fn(&str) -> Option<Vec<f32>>,
    limit: usize,
    kind_filter: Option<&str>,
    exclude_files: &HashSet<String>,
) -> Vec<SearchResult> {
    let store = match EmbeddingStore::open(db_path) {
        Ok(s) => s,
        Err(_) => return vec![],
    };

    let all = match store.all() {
        Ok(rows) => rows,
        Err(_) => return vec![],
    };

    let decoded: Vec<(String, String, String, String, Vec<f32>)> = all
        .into_iter()
        .filter(|r| kind_filter.is_none_or(|k| r.symbol_kind == k) && !exclude_files.contains(&r.file))
        .map(|r| {
            let emb = bytes_to_float32(&r.embedding);
            (r.symbol_name, r.symbol_kind, r.file, r.text, emb)
        })
        .collect();

    if decoded.is_empty() {
        return vec![];
    }

    let queries: Vec<&str> = query.split(';').map(|q| q.trim()).filter(|q| !q.is_empty()).collect();

    if queries.len() == 1 {
        let query_vec = match embed_fn(queries[0]) {
            Some(v) => v,
            None => return vec![],
        };
        return search_single(&query_vec, &decoded, limit);
    }

    let mut rankings = Vec::new();
    for q in &queries {
        if let Some(query_vec) = embed_fn(q) {
            rankings.push(search_single(&query_vec, &decoded, limit * 2));
        }
    }

    let mut results = rrf_merge(&rankings, 60);
    results.truncate(limit);
    results
}

#[cfg(test)]
mod reindex_memory_tests {
    use super::*;
    use crate::engine::EmbedError;

    /// Embeds every text as [1.0], or fails every call.
    struct Fake(bool);
    impl EmbeddingEngine for Fake {
        fn embed(&self, _: &str) -> Result<Vec<f32>, EmbedError> {
            if self.0 { Ok(vec![1.0]) } else { Err(EmbedError::ApiError("down".into())) }
        }
        fn embed_batch(&self, ts: &[&str]) -> Result<Vec<Vec<f32>>, EmbedError> {
            ts.iter().map(|t| self.embed(t)).collect()
        }
        fn dimensions(&self) -> usize { 1 }
        fn model_id(&self) -> &str { "fake" }
        fn provider_name(&self) -> &str { "test" }
        fn is_available(&self) -> bool { true }
    }

    fn memory_texts(db: &Path) -> Vec<String> {
        EmbeddingStore::open(db).unwrap().all().unwrap().into_iter().map(|r| r.text).collect()
    }

    /// A new text replaces the entry's vector; a failed embed leaves the old one in place.
    #[test]
    fn replaces_on_success_keeps_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("memory.db");
        assert!(reindex_memory(&db, &Fake(true), "id-1", "old wording"));
        assert!(reindex_memory(&db, &Fake(true), "id-1", "new wording"));
        assert_eq!(memory_texts(&db), ["new wording"]);
        assert!(!reindex_memory(&db, &Fake(false), "id-1", "newer wording"));
        assert_eq!(memory_texts(&db), ["new wording"], "a failed embed must not drop the vector");
    }

    /// The old row is deleted and the new one inserted together: a failed insert keeps the old row.
    #[test]
    fn failed_write_keeps_old_row() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("memory.db");
        assert!(reindex_memory(&db, &Fake(true), "id-1", "old wording"));
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER refuse BEFORE INSERT ON embeddings WHEN NEW.text = 'unwritable'
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )
            .unwrap();
        assert!(!reindex_memory(&db, &Fake(true), "id-1", "unwritable"));
        assert_eq!(memory_texts(&db), ["old wording"], "a failed insert must not drop the vector");
    }
}

#[cfg(test)]
mod reindex_memories_tests {
    use super::*;
    use crate::engine::EmbedError;

    /// Embeds every text as [1.0]; fails any batch holding a text that contains "FAIL".
    struct Fake;
    impl EmbeddingEngine for Fake {
        fn embed(&self, t: &str) -> Result<Vec<f32>, EmbedError> {
            if t.contains("FAIL") { Err(EmbedError::ApiError("refused".into())) } else { Ok(vec![1.0]) }
        }
        fn embed_batch(&self, ts: &[&str]) -> Result<Vec<Vec<f32>>, EmbedError> {
            ts.iter().map(|t| self.embed(t)).collect()
        }
        fn dimensions(&self) -> usize { 1 }
        fn model_id(&self) -> &str { "fake" }
        fn provider_name(&self) -> &str { "test" }
        fn is_available(&self) -> bool { true }
    }

    fn entries(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(i, t)| (i.to_string(), t.to_string())).collect()
    }

    fn rows(db: &Path) -> Vec<(String, String)> {
        let mut r: Vec<_> = EmbeddingStore::open(db).unwrap().all().unwrap().into_iter().map(|r| (r.symbol_name, r.text)).collect();
        r.sort();
        r
    }

    const RUN: ReindexOptions = ReindexOptions { batch: 2, all: false, dry_run: false };

    /// Missing and stale entries are embedded, current ones left alone, orphans deleted, and the
    /// file is compacted so the orphans' text isn't left in free pages.
    #[test]
    fn embeds_missing_and_stale_deletes_orphans_and_compacts() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("memory.db");
        assert!(reindex_memory(&db, &Fake, "current", "same text"));
        assert!(reindex_memory(&db, &Fake, "stale", "old text"));
        for i in 0..50 {
            assert!(reindex_memory(&db, &Fake, &format!("gone-{i}"), &"deleted entry text ".repeat(40)));
        }
        let live = entries(&[("current", "same text"), ("stale", "new text"), ("missing", "never embedded")]);

        let report = reindex_memories(&db, &Fake, &live, true, RUN).unwrap();
        assert_eq!((report.missing, report.stale, report.embedded, report.failed, report.orphans), (1, 1, 2, 0, 50));
        assert_eq!(report.free_pages_after, 0);
        assert_eq!(rows(&db), entries(&[("current", "same text"), ("missing", "never embedded"), ("stale", "new text")]));
        let bytes = std::fs::read(&db).unwrap();
        assert!(!bytes.windows(13).any(|w| w == b"deleted entry"), "orphan text must not survive in free pages");

        let again = reindex_memories(&db, &Fake, &live, true, RUN).unwrap();
        assert_eq!((again.missing, again.stale, again.embedded, again.orphans), (0, 0, 0, 0), "a second run has nothing to do");
    }

    /// A dry run counts and changes nothing.
    #[test]
    fn dry_run_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("memory.db");
        assert!(reindex_memory(&db, &Fake, "gone", "orphan"));
        let live = entries(&[("missing", "text")]);
        let report = reindex_memories(&db, &Fake, &live, true, ReindexOptions { dry_run: true, ..RUN }).unwrap();
        assert_eq!((report.missing, report.orphans, report.embedded), (1, 1, 0));
        assert_eq!(rows(&db), entries(&[("gone", "orphan")]));
    }

    /// A failing batch loses only itself; the other batches are written.
    #[test]
    fn failed_batch_loses_only_itself() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("memory.db");
        let live = entries(&[("a", "one"), ("b", "two FAIL"), ("c", "three"), ("d", "four")]);
        let report = reindex_memories(&db, &Fake, &live, true, RUN).unwrap();
        assert_eq!((report.embedded, report.failed), (2, 2));
        assert!(report.first_error.unwrap().contains("refused"));
        assert_eq!(rows(&db), entries(&[("c", "three"), ("d", "four")]));
    }

    /// With entries that couldn't all be read, orphans are counted but kept: their entries may be
    /// the unread ones.
    #[test]
    fn incomplete_entries_keep_orphans() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("memory.db");
        assert!(reindex_memory(&db, &Fake, "unread", "text"));
        let report = reindex_memories(&db, &Fake, &[], false, RUN).unwrap();
        assert_eq!(report.orphans, 1);
        assert_eq!(rows(&db), entries(&[("unread", "text")]));
    }

    /// An entry with empty text is skipped, not sent: providers refuse empty input, and one in a
    /// batch would fail every entry in it.
    #[test]
    fn empty_entries_are_skipped_not_sent() {
        struct RefusesEmpty;
        impl EmbeddingEngine for RefusesEmpty {
            fn embed(&self, t: &str) -> Result<Vec<f32>, EmbedError> {
                if t.trim().is_empty() { Err(EmbedError::ApiError("empty input".into())) } else { Ok(vec![1.0]) }
            }
            fn embed_batch(&self, ts: &[&str]) -> Result<Vec<Vec<f32>>, EmbedError> {
                ts.iter().map(|t| self.embed(t)).collect()
            }
            fn dimensions(&self) -> usize { 1 }
            fn model_id(&self) -> &str { "fake" }
            fn provider_name(&self) -> &str { "test" }
            fn is_available(&self) -> bool { true }
        }
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("memory.db");
        assert!(reindex_memory(&db, &RefusesEmpty, "empty", "text from before it was emptied"));
        let live = entries(&[("a", "one"), ("blank", "  "), ("empty", ""), ("b", "two")]);
        let report = reindex_memories(&db, &RefusesEmpty, &live, true, RUN).unwrap();
        assert_eq!((report.empty, report.missing, report.embedded, report.failed), (2, 2, 2, 0));
        assert_eq!(rows(&db), entries(&[("a", "one"), ("b", "two")]), "an emptied entry's old vector and text go");
    }

    /// `all` re-embeds current entries too.
    #[test]
    fn all_reembeds_current_entries() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("memory.db");
        assert!(reindex_memory(&db, &Fake, "current", "text"));
        let report = reindex_memories(&db, &Fake, &entries(&[("current", "text")]), true, ReindexOptions { all: true, ..RUN }).unwrap();
        assert_eq!((report.missing, report.stale, report.embedded), (0, 0, 1));
    }

    /// Deleted entries lose their rows; a missing file isn't created.
    #[test]
    fn forget_memories_deletes_rows_and_creates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("memory.db");
        assert_eq!(forget_memories(&db, &["x".to_string()]), 0);
        assert!(!db.exists());
        assert!(reindex_memory(&db, &Fake, "keep", "a"));
        assert!(reindex_memory(&db, &Fake, "drop", "b"));
        assert_eq!(forget_memories(&db, &["drop".to_string()]), 1);
        assert_eq!(rows(&db), entries(&[("keep", "a")]));
    }
}
