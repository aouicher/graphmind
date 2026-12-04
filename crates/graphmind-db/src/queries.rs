use rusqlite::{params, Connection};
use std::collections::{HashSet, VecDeque};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SymbolRow {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub file: String,
    pub line_start: i64,
    pub line_end: i64,
    pub signature: Option<String>,
    pub doc: Option<String>,
    pub content: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SymbolWithEdge {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub file: String,
    pub line_start: i64,
    pub line_end: i64,
    pub signature: Option<String>,
    pub doc: Option<String>,
    pub content: Option<String>,
    pub edge_kind: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FileDep {
    pub file: String,
    pub kind: String,
    pub count: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FileConnection {
    pub file: String,
    pub connections: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CyclePair {
    pub from_file: String,
    pub to_file: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Stats {
    pub symbols: i64,
    pub edges: i64,
    pub files: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LanguageCount {
    pub language: String,
    pub count: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OutlineNode {
    pub id: i64,
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub line_start: i64,
    pub line_end: i64,
    pub signature: Option<String>,
    pub children: Vec<OutlineNode>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CallerChainNode {
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub file: String,
    pub line_start: i64,
    pub depth: usize,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EdgeRow {
    pub from_id: i64,
    pub from_name: String,
    pub to_id: i64,
    pub to_name: String,
    pub kind: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SimilarResult {
    pub id: i64,
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub file: String,
    pub line_start: i64,
    pub line_end: i64,
    pub score: f64,
}

pub struct GraphQueries<'a> {
    db: &'a Connection,
}

impl<'a> GraphQueries<'a> {
    pub fn new(db: &'a Connection) -> Self {
        Self { db }
    }

    pub fn find_symbol(&self, name: &str) -> Vec<SymbolRow> {
        self.find_symbol_filtered(name, None, None)
    }

    pub fn find_symbol_filtered(&self, name: &str, file: Option<&str>, kind: Option<&str>) -> Vec<SymbolRow> {
        let results = self.find_symbol_by_name(name, file, kind, false);
        if !results.is_empty() {
            return results;
        }
        // Fallback: match object literal methods like "authService.refreshToken" when searching "refreshToken"
        if !name.contains('.') {
            return self.find_symbol_by_name(name, file, kind, true);
        }
        results
    }

    fn find_symbol_by_name(&self, name: &str, file: Option<&str>, kind: Option<&str>, suffix_match: bool) -> Vec<SymbolRow> {
        let name_clause = if suffix_match {
            "name LIKE ?1".to_string()
        } else {
            "name = ?1".to_string()
        };
        let name_param = if suffix_match {
            format!("%.{name}")
        } else {
            name.to_string()
        };

        let mut sql = format!("SELECT id, name, kind, file, line_start, line_end, signature, doc, content FROM symbols WHERE {name_clause}");
        let mut param_idx = 2;
        if file.is_some() {
            sql.push_str(&format!(" AND file = ?{param_idx}"));
            param_idx += 1;
        }
        if kind.is_some() {
            sql.push_str(&format!(" AND kind = ?{param_idx} COLLATE NOCASE"));
        }
        let mut stmt = match self.db.prepare(&sql) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        let mut params_vec: Vec<Box<dyn rusqlite::types::ToSql>> = vec![Box::new(name_param)];
        if let Some(f) = file {
            params_vec.push(Box::new(f.to_string()));
        }
        if let Some(k) = kind {
            params_vec.push(Box::new(k.to_string()));
        }
        let param_refs: Vec<&dyn rusqlite::types::ToSql> = params_vec.iter().map(|p| p.as_ref()).collect();
        stmt.query_map(param_refs.as_slice(), |row| {
            Ok(SymbolRow {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                file: row.get(3)?,
                line_start: row.get(4)?,
                line_end: row.get(5)?,
                signature: row.get(6)?,
                doc: row.get(7)?,
                content: row.get(8)?,
            })
        })
        .unwrap()
        .filter_map(|r| r.ok())
        .collect()
    }

    /// For each definition named `name`: `(file, fingerprint, fresh)`, for the memory anchors.
    /// `fresh` says the graph is current for that file: it is in `files` and on disk under `root`,
    /// not modified after `last_parsed`. A definition without `content` gets an empty
    /// fingerprint and `fresh = false`, so it can never produce a verdict.
    pub fn symbol_fingerprints(&self, name: &str, root: &std::path::Path) -> Vec<(String, String, bool)> {
        let mut stmt = match self.db.prepare(
            "SELECT s.file, s.content, f.last_parsed FROM symbols s
             LEFT JOIN files f ON f.path = s.file
             WHERE s.name = ?1 ORDER BY s.file, s.line_start",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        let rows = stmt.query_map(params![name], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, Option<i64>>(2)?))
        });
        let Ok(rows) = rows else { return vec![] };
        rows.filter_map(Result::ok)
            .map(|(file, content, last_parsed)| match content {
                Some(c) => {
                    let fresh = last_parsed.is_some_and(|t| file_is_fresh(&root.join(&file), t));
                    (file, crate::fingerprint::fingerprint(&c), fresh)
                }
                None => (file, String::new(), false),
            })
            .collect()
    }

    pub fn search_symbols(&self, query: &str, limit: i64) -> Vec<SymbolRow> {
        self.search_symbols_filtered(query, limit, None, &[])
    }

    /// FTS search, optionally limited to one symbol kind and leaving out files in
    /// `exclude_languages` (as stored in `files.language`, e.g. `builder::DOC_LANGUAGES`).
    pub fn search_symbols_filtered(
        &self,
        query: &str,
        limit: i64,
        kind: Option<&str>,
        exclude_languages: &[&str],
    ) -> Vec<SymbolRow> {
        let mut sql = String::from(
            "SELECT s.id, s.name, s.kind, s.file, s.line_start, s.line_end, s.signature, s.doc, s.content
             FROM symbols_fts f
             JOIN symbols s ON s.id = f.rowid
             WHERE symbols_fts MATCH ?1",
        );
        let mut args: Vec<&dyn rusqlite::ToSql> = vec![&query, &limit];
        if let Some(k) = &kind {
            args.push(k);
            sql.push_str(&format!(" AND s.kind = ?{}", args.len()));
        }
        if !exclude_languages.is_empty() {
            let first = args.len() + 1;
            args.extend(exclude_languages.iter().map(|l| l as &dyn rusqlite::ToSql));
            let placeholders: Vec<String> = (first..=args.len()).map(|i| format!("?{i}")).collect();
            sql.push_str(&format!(
                " AND s.file NOT IN (SELECT path FROM files WHERE language IN ({}))",
                placeholders.join(", ")
            ));
        }
        sql.push_str(" ORDER BY bm25(symbols_fts, 10.0, 5.0, 3.0, 1.0), s.id LIMIT ?2");
        let mut stmt = self.db.prepare(&sql).unwrap();
        stmt.query_map(args.as_slice(), |row| {
            Ok(SymbolRow {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                file: row.get(3)?,
                line_start: row.get(4)?,
                line_end: row.get(5)?,
                signature: row.get(6)?,
                doc: row.get(7)?,
                content: row.get(8)?,
            })
        })
        .unwrap()
        .filter_map(|r| r.ok())
        .collect()
    }

    /// Whether `path` (relative to the project root, as the builder stores it) is an indexed file.
    pub fn is_indexed_file(&self, path: &str) -> bool {
        self.db.query_row("SELECT 1 FROM files WHERE path = ?1", [path], |_| Ok(())).is_ok()
    }

    /// Paths of the indexed files whose language is one of `languages`.
    pub fn files_in_languages(&self, languages: &[&str]) -> HashSet<String> {
        if languages.is_empty() {
            return HashSet::new();
        }
        let placeholders: Vec<String> = (1..=languages.len()).map(|i| format!("?{i}")).collect();
        let sql = format!("SELECT path FROM files WHERE language IN ({})", placeholders.join(", "));
        let mut stmt = self.db.prepare(&sql).unwrap();
        stmt.query_map(rusqlite::params_from_iter(languages), |row| row.get(0))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect()
    }

    pub fn callers(&self, symbol_name: &str) -> Vec<SymbolWithEdge> {
        self.callers_filtered(symbol_name, None)
    }

    pub fn callers_filtered(&self, symbol_name: &str, file: Option<&str>) -> Vec<SymbolWithEdge> {
        let sql = if file.is_some() {
            "SELECT s.id, s.name, s.kind, s.file, s.line_start, s.line_end, s.signature, s.doc, s.content, e.kind as edge_kind
             FROM edges e
             JOIN symbols s ON s.id = e.from_id
             JOIN symbols target ON target.id = e.to_id
             WHERE target.name = ?1 AND target.file = ?2"
        } else {
            "SELECT s.id, s.name, s.kind, s.file, s.line_start, s.line_end, s.signature, s.doc, s.content, e.kind as edge_kind
             FROM edges e
             JOIN symbols s ON s.id = e.from_id
             JOIN symbols target ON target.id = e.to_id
             WHERE target.name = ?1"
        };
        let mut stmt = self.db.prepare(sql).unwrap();
        let map_row = |row: &rusqlite::Row| {
            Ok(SymbolWithEdge {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                file: row.get(3)?,
                line_start: row.get(4)?,
                line_end: row.get(5)?,
                signature: row.get(6)?,
                doc: row.get(7)?,
                content: row.get(8)?,
                edge_kind: row.get(9)?,
            })
        };
        if let Some(f) = file {
            stmt.query_map(params![symbol_name, f], map_row)
        } else {
            stmt.query_map(params![symbol_name], map_row)
        }
        .unwrap()
        .filter_map(|r| r.ok())
        .collect()
    }

    pub fn callees(&self, symbol_name: &str) -> Vec<SymbolWithEdge> {
        self.callees_filtered(symbol_name, None)
    }

    pub fn callees_filtered(&self, symbol_name: &str, file: Option<&str>) -> Vec<SymbolWithEdge> {
        let sql = if file.is_some() {
            "SELECT s.id, s.name, s.kind, s.file, s.line_start, s.line_end, s.signature, s.doc, s.content, e.kind as edge_kind
             FROM edges e
             JOIN symbols s ON s.id = e.to_id
             JOIN symbols source ON source.id = e.from_id
             WHERE source.name = ?1 AND source.file = ?2 AND e.confidence >= 0.5"
        } else {
            "SELECT s.id, s.name, s.kind, s.file, s.line_start, s.line_end, s.signature, s.doc, s.content, e.kind as edge_kind
             FROM edges e
             JOIN symbols s ON s.id = e.to_id
             JOIN symbols source ON source.id = e.from_id
             WHERE source.name = ?1 AND e.confidence >= 0.5"
        };
        let mut stmt = self.db.prepare(sql).unwrap();
        let map_row = |row: &rusqlite::Row| {
            Ok(SymbolWithEdge {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                file: row.get(3)?,
                line_start: row.get(4)?,
                line_end: row.get(5)?,
                signature: row.get(6)?,
                doc: row.get(7)?,
                content: row.get(8)?,
                edge_kind: row.get(9)?,
            })
        };
        if let Some(f) = file {
            stmt.query_map(params![symbol_name, f], map_row)
        } else {
            stmt.query_map(params![symbol_name], map_row)
        }
        .unwrap()
        .filter_map(|r| r.ok())
        .collect()
    }

    pub fn resolve_qualified_name(&self, sym: &SymbolRow) -> String {
        let mut stmt = self.db.prepare(
            "SELECT name, kind FROM symbols
             WHERE file = ?1
             AND kind IN ('Class', 'Interface', 'Module')
             AND line_start < ?2
             AND line_end > ?3
             AND id != ?4
             ORDER BY line_start ASC"
        ).unwrap();
        let parents: Vec<String> = stmt.query_map(
            params![sym.file, sym.line_start, sym.line_end, sym.id],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
        .filter_map(|r| r.ok())
        .collect();
        if parents.is_empty() {
            return sym.name.clone();
        }
        let sep = if sym.kind == "Method" || sym.kind == "Function" { "#" } else { "::" };
        format!("{}{}{}",parents.join("::"), sep, sym.name)
    }

    pub fn find_listeners(&self, event_name: &str) -> Vec<SymbolRow> {
        let mut stmt = self.db.prepare(
            "SELECT id, name, kind, file, line_start, line_end, signature, doc, content
             FROM symbols
             WHERE name = ?1 AND kind IN ('Function', 'Method')"
        ).unwrap();
        stmt.query_map(params![event_name], |row| {
            Ok(SymbolRow {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                file: row.get(3)?,
                line_start: row.get(4)?,
                line_end: row.get(5)?,
                signature: row.get(6)?,
                doc: row.get(7)?,
                content: row.get(8)?,
            })
        })
        .unwrap()
        .filter_map(|r| r.ok())
        .collect()
    }

    pub fn file_deps(&self, file_path: &str) -> Vec<FileDep> {
        let mut stmt = self.db.prepare(
            "SELECT target_s.file as file, e.kind, COUNT(*) as count
             FROM edges e
             JOIN symbols source_s ON source_s.id = e.from_id
             JOIN symbols target_s ON target_s.id = e.to_id
             WHERE source_s.file = ?1 AND target_s.file != ?1
             GROUP BY target_s.file, e.kind
             ORDER BY count DESC"
        ).unwrap();
        stmt.query_map(params![file_path], |row| {
            Ok(FileDep {
                file: row.get(0)?,
                kind: row.get(1)?,
                count: row.get(2)?,
            })
        })
        .unwrap()
        .filter_map(|r| r.ok())
        .collect()
    }

    pub fn file_reverse_deps(&self, file_path: &str) -> Vec<FileDep> {
        let mut stmt = self.db.prepare(
            "SELECT source_s.file as file, e.kind, COUNT(*) as count
             FROM edges e
             JOIN symbols source_s ON source_s.id = e.from_id
             JOIN symbols target_s ON target_s.id = e.to_id
             WHERE target_s.file = ?1 AND source_s.file != ?1
             GROUP BY source_s.file, e.kind
             ORDER BY count DESC"
        ).unwrap();
        stmt.query_map(params![file_path], |row| {
            Ok(FileDep {
                file: row.get(0)?,
                kind: row.get(1)?,
                count: row.get(2)?,
            })
        })
        .unwrap()
        .filter_map(|r| r.ok())
        .collect()
    }

    pub fn impact(&self, file_path: &str, max_depth: usize) -> Vec<String> {
        let mut visited = HashSet::new();
        visited.insert(file_path.to_string());
        let mut queue = vec![file_path.to_string()];
        let mut depth = 0;

        while !queue.is_empty() && depth < max_depth {
            let batch: Vec<String> = std::mem::take(&mut queue);
            for file in &batch {
                let deps = self.file_reverse_deps(file);
                for dep in deps {
                    if visited.insert(dep.file.clone()) {
                        queue.push(dep.file);
                    }
                }
            }
            depth += 1;
        }

        visited.remove(file_path);
        visited.into_iter().collect()
    }

    pub fn symbols_in_file(&self, file_path: &str) -> Vec<SymbolRow> {
        let mut stmt = self.db.prepare("SELECT id, name, kind, file, line_start, line_end, signature, doc, content FROM symbols WHERE file = ?1").unwrap();
        stmt.query_map(params![file_path], |row| {
            Ok(SymbolRow {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                file: row.get(3)?,
                line_start: row.get(4)?,
                line_end: row.get(5)?,
                signature: row.get(6)?,
                doc: row.get(7)?,
                content: row.get(8)?,
            })
        })
        .unwrap()
        .filter_map(|r| r.ok())
        .collect()
    }

    pub fn top_connected(&self, limit: i64) -> Vec<FileConnection> {
        let mut stmt = self.db.prepare(
            "SELECT s.file, COUNT(DISTINCT e.id) as connections
             FROM symbols s
             LEFT JOIN edges e ON e.from_id = s.id OR e.to_id = s.id
             GROUP BY s.file
             ORDER BY connections DESC
             LIMIT ?1"
        ).unwrap();
        stmt.query_map(params![limit], |row| {
            Ok(FileConnection {
                file: row.get(0)?,
                connections: row.get(1)?,
            })
        })
        .unwrap()
        .filter_map(|r| r.ok())
        .collect()
    }

    pub fn detect_cycles(&self) -> Vec<CyclePair> {
        let mut stmt = self.db.prepare(
            "SELECT DISTINCT s1.file as from_file, s2.file as to_file
             FROM edges e1
             JOIN symbols s1 ON s1.id = e1.from_id
             JOIN symbols s2 ON s2.id = e1.to_id
             WHERE s1.file != s2.file
             AND EXISTS (
               SELECT 1 FROM edges e2
               JOIN symbols s3 ON s3.id = e2.from_id
               JOIN symbols s4 ON s4.id = e2.to_id
               WHERE s3.file = s2.file AND s4.file = s1.file
             )"
        ).unwrap();
        stmt.query_map([], |row| {
            Ok(CyclePair {
                from_file: row.get(0)?,
                to_file: row.get(1)?,
            })
        })
        .unwrap()
        .filter_map(|r| r.ok())
        .collect()
    }

    /// Every (importing file, imported file) pair of the graph, any edge kind, sorted.
    pub fn file_dependency_edges(&self) -> Vec<(String, String)> {
        let mut stmt = self.db.prepare(
            "SELECT DISTINCT s1.file, s2.file
             FROM edges e
             JOIN symbols s1 ON s1.id = e.from_id
             JOIN symbols s2 ON s2.id = e.to_id
             WHERE s1.file != s2.file
             ORDER BY 1, 2"
        ).unwrap();
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect()
    }

    pub fn stats(&self) -> Stats {
        let symbols: i64 = self.db.query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0)).unwrap_or(0);
        let edges: i64 = self.db.query_row("SELECT COUNT(*) FROM edges", [], |r| r.get(0)).unwrap_or(0);
        let files: i64 = self.db.query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0)).unwrap_or(0);
        Stats { symbols, edges, files }
    }

    pub fn language_breakdown(&self) -> Vec<LanguageCount> {
        let mut stmt = self.db.prepare(
            "SELECT language, COUNT(*) as count FROM files WHERE language IS NOT NULL GROUP BY language ORDER BY count DESC"
        ).unwrap();
        stmt.query_map([], |row| {
            Ok(LanguageCount {
                language: row.get(0)?,
                count: row.get(1)?,
            })
        })
        .unwrap()
        .filter_map(|r| r.ok())
        .collect()
    }

    // --- Feature 1: Outline ---

    pub fn outline(&self, file_path: &str) -> Vec<OutlineNode> {
        let symbols = self.symbols_in_file(file_path);
        let mut sorted = symbols.clone();
        sorted.sort_by_key(|s| (s.line_start, -(s.line_end as i128) as i64));

        let mut roots: Vec<OutlineNode> = Vec::new();
        let mut stack: Vec<OutlineNode> = Vec::new();

        for sym in &sorted {
            let qualified = self.resolve_qualified_name(sym);
            let node = OutlineNode {
                id: sym.id,
                name: sym.name.clone(),
                qualified_name: qualified,
                kind: sym.kind.clone(),
                line_start: sym.line_start,
                line_end: sym.line_end,
                signature: sym.signature.clone(),
                children: Vec::new(),
            };

            while let Some(top) = stack.last() {
                if top.line_end >= sym.line_end {
                    break;
                }
                let popped = stack.pop().unwrap();
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(popped);
                } else {
                    roots.push(popped);
                }
            }

            stack.push(node);
        }

        while let Some(popped) = stack.pop() {
            if let Some(parent) = stack.last_mut() {
                parent.children.push(popped);
            } else {
                roots.push(popped);
            }
        }

        roots
    }

    // --- Feature 2: Who calls chain ---

    pub fn who_calls_chain(&self, symbol_name: &str, max_depth: usize) -> (Vec<CallerChainNode>, bool) {
        let mut visited: HashSet<String> = HashSet::new();
        let mut queue: VecDeque<(String, Option<String>, usize)> = VecDeque::new();
        let mut result: Vec<CallerChainNode> = Vec::new();
        let mut max_reached = false;

        let initial_symbols = self.find_symbol(symbol_name);
        for s in &initial_symbols {
            let key = format!("{}:{}", s.file, s.name);
            visited.insert(key);
        }
        queue.push_back((symbol_name.to_string(), None, 0));

        while let Some((name, file, depth)) = queue.pop_front() {
            if depth >= max_depth {
                max_reached = true;
                continue;
            }
            let callers = self.callers_filtered(&name, file.as_deref());
            for c in &callers {
                let key = format!("{}:{}", c.file, c.name);
                if visited.contains(&key) {
                    continue;
                }
                visited.insert(key);
                let as_row = SymbolRow {
                    id: c.id, name: c.name.clone(), kind: c.kind.clone(),
                    file: c.file.clone(), line_start: c.line_start, line_end: c.line_end,
                    signature: c.signature.clone(), doc: c.doc.clone(), content: c.content.clone(),
                };
                let qualified = self.resolve_qualified_name(&as_row);
                result.push(CallerChainNode {
                    name: c.name.clone(),
                    qualified_name: qualified,
                    kind: c.kind.clone(),
                    file: c.file.clone(),
                    line_start: c.line_start,
                    depth: depth + 1,
                });
                queue.push_back((c.name.clone(), Some(c.file.clone()), depth + 1));
                if result.len() >= 200 {
                    return (result, true);
                }
            }
        }

        (result, max_reached)
    }

    // --- Feature 4: Dead code ---

    pub fn dead_code(&self, kind_filter: Option<&str>, limit: i64) -> Vec<SymbolRow> {
        let (sql, use_kind) = if let Some(k) = kind_filter {
            (
                "SELECT s.id, s.name, s.kind, s.file, s.line_start, s.line_end, s.signature, s.doc, s.content
                 FROM symbols s
                 LEFT JOIN edges e ON e.to_id = s.id
                 WHERE e.to_id IS NULL AND s.kind = ?1 COLLATE NOCASE
                 ORDER BY s.file, s.line_start
                 LIMIT ?2".to_string()
            , Some(k.to_string()))
        } else {
            (
                "SELECT s.id, s.name, s.kind, s.file, s.line_start, s.line_end, s.signature, s.doc, s.content
                 FROM symbols s
                 LEFT JOIN edges e ON e.to_id = s.id
                 WHERE e.to_id IS NULL AND s.kind IN ('Function', 'Method')
                 ORDER BY s.file, s.line_start
                 LIMIT ?1".to_string()
            , None)
        };
        let mut stmt = self.db.prepare(&sql).unwrap();
        if let Some(k) = use_kind {
            stmt.query_map(params![k, limit], |row| {
                Ok(SymbolRow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    kind: row.get(2)?,
                    file: row.get(3)?,
                    line_start: row.get(4)?,
                    line_end: row.get(5)?,
                    signature: row.get(6)?,
                    doc: row.get(7)?,
                    content: row.get(8)?,
                })
            }).unwrap().filter_map(|r| r.ok()).collect()
        } else {
            stmt.query_map(params![limit], |row| {
                Ok(SymbolRow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    kind: row.get(2)?,
                    file: row.get(3)?,
                    line_start: row.get(4)?,
                    line_end: row.get(5)?,
                    signature: row.get(6)?,
                    doc: row.get(7)?,
                    content: row.get(8)?,
                })
            }).unwrap().filter_map(|r| r.ok()).collect()
        }
    }

    // --- Feature 6: Export neighborhood ---

    pub fn neighborhood(&self, symbol_id: i64, depth: usize) -> (Vec<SymbolRow>, Vec<EdgeRow>) {
        let mut visited_ids: HashSet<i64> = HashSet::new();
        let mut edges: Vec<EdgeRow> = Vec::new();
        let mut queue: VecDeque<(i64, usize)> = VecDeque::new();

        visited_ids.insert(symbol_id);
        queue.push_back((symbol_id, 0));

        while let Some((sid, d)) = queue.pop_front() {
            if d >= depth { continue; }
            let mut stmt = self.db.prepare(
                "SELECT e.from_id, s1.name, e.to_id, s2.name, e.kind
                 FROM edges e
                 JOIN symbols s1 ON s1.id = e.from_id
                 JOIN symbols s2 ON s2.id = e.to_id
                 WHERE e.from_id = ?1 OR e.to_id = ?1"
            ).unwrap();
            let found: Vec<EdgeRow> = stmt.query_map(params![sid], |row| {
                Ok(EdgeRow {
                    from_id: row.get(0)?,
                    from_name: row.get(1)?,
                    to_id: row.get(2)?,
                    to_name: row.get(3)?,
                    kind: row.get(4)?,
                })
            }).unwrap().filter_map(|r| r.ok()).collect();

            for edge in found {
                let other = if edge.from_id == sid { edge.to_id } else { edge.from_id };
                edges.push(edge);
                if visited_ids.insert(other) {
                    queue.push_back((other, d + 1));
                }
            }
        }

        let symbols: Vec<SymbolRow> = visited_ids.iter().filter_map(|id| {
            self.db.query_row(
                "SELECT id, name, kind, file, line_start, line_end, signature, doc, content FROM symbols WHERE id = ?1",
                params![id],
                |row| Ok(SymbolRow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    kind: row.get(2)?,
                    file: row.get(3)?,
                    line_start: row.get(4)?,
                    line_end: row.get(5)?,
                    signature: row.get(6)?,
                    doc: row.get(7)?,
                    content: row.get(8)?,
                })
            ).ok()
        }).collect();

        (symbols, edges)
    }

    pub fn file_subgraph(&self, file_path: &str) -> (Vec<SymbolRow>, Vec<EdgeRow>) {
        let symbols = self.symbols_in_file(file_path);
        let ids: HashSet<i64> = symbols.iter().map(|s| s.id).collect();
        let mut edges: Vec<EdgeRow> = Vec::new();

        let mut stmt = self.db.prepare(
            "SELECT e.from_id, s1.name, e.to_id, s2.name, e.kind
             FROM edges e
             JOIN symbols s1 ON s1.id = e.from_id
             JOIN symbols s2 ON s2.id = e.to_id
             WHERE s1.file = ?1 OR s2.file = ?1"
        ).unwrap();
        let found: Vec<EdgeRow> = stmt.query_map(params![file_path], |row| {
            Ok(EdgeRow {
                from_id: row.get(0)?,
                from_name: row.get(1)?,
                to_id: row.get(2)?,
                to_name: row.get(3)?,
                kind: row.get(4)?,
            })
        }).unwrap().filter_map(|r| r.ok()).collect();

        // Include external symbols referenced by edges
        let mut all_symbols = symbols;
        let mut seen_ids = ids;
        for edge in &found {
            for id in [edge.from_id, edge.to_id] {
                if seen_ids.insert(id) {
                    if let Ok(sym) = self.db.query_row(
                        "SELECT id, name, kind, file, line_start, line_end, signature, doc, content FROM symbols WHERE id = ?1",
                        params![id],
                        |row| Ok(SymbolRow {
                            id: row.get(0)?,
                            name: row.get(1)?,
                            kind: row.get(2)?,
                            file: row.get(3)?,
                            line_start: row.get(4)?,
                            line_end: row.get(5)?,
                            signature: row.get(6)?,
                            doc: row.get(7)?,
                            content: row.get(8)?,
                        })
                    ) {
                        all_symbols.push(sym);
                    }
                }
            }
        }
        edges.extend(found);

        (all_symbols, edges)
    }

    // --- Feature 7: Similar symbols ---

    pub fn similar_symbols(&self, symbol_id: i64, limit: i64) -> Vec<SimilarResult> {
        let target = match self.db.query_row(
            "SELECT id, name, kind, file, line_start, line_end FROM symbols WHERE id = ?1",
            params![symbol_id],
            |row| Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        ) {
            Ok(t) => t,
            Err(_) => return Vec::new(),
        };
        let (_id, _name, target_kind, _file, target_start, target_end) = target;
        let target_lines = target_end - target_start;

        let target_callees: i64 = self.db.query_row(
            "SELECT COUNT(*) FROM edges WHERE from_id = ?1",
            params![symbol_id],
            |r| r.get(0),
        ).unwrap_or(0);

        let mut stmt = self.db.prepare(
            "SELECT s.id, s.name, s.kind, s.file, s.line_start, s.line_end,
                    (SELECT COUNT(*) FROM edges WHERE from_id = s.id) as callee_count
             FROM symbols s
             WHERE s.kind = ?1 COLLATE NOCASE AND s.id != ?2
             ORDER BY ABS((s.line_end - s.line_start) - ?3)
             LIMIT ?4"
        ).unwrap();

        let candidates: Vec<(i64, String, String, String, i64, i64, i64)> = stmt.query_map(
            params![target_kind, symbol_id, target_lines, limit * 3],
            |row| Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        ).unwrap().filter_map(|r| r.ok()).collect();

        let mut results: Vec<SimilarResult> = candidates.iter().map(|(id, name, kind, file, ls, le, cc)| {
            let line_diff = ((le - ls) - target_lines).unsigned_abs() as f64;
            let callee_diff = (*cc - target_callees).unsigned_abs() as f64;
            let score = 1.0 / (1.0 + line_diff + callee_diff * 2.0);
            let sym = SymbolRow {
                id: *id, name: name.clone(), kind: kind.clone(),
                file: file.clone(), line_start: *ls, line_end: *le,
                signature: None, doc: None, content: None,
            };
            let qualified = self.resolve_qualified_name(&sym);
            SimilarResult {
                id: *id,
                name: name.clone(),
                qualified_name: qualified,
                kind: kind.clone(),
                file: file.clone(),
                line_start: *ls,
                line_end: *le,
                score,
            }
        }).collect();

        results.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        results.truncate(limit as usize);
        results
    }

    pub fn all_symbols(&self) -> Vec<SymbolRow> {
        let mut stmt = match self.db.prepare(
            "SELECT id, name, kind, file, line_start, line_end, signature, doc, content FROM symbols"
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = match stmt.query_map([], |row| {
            Ok(SymbolRow {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                file: row.get(3)?,
                line_start: row.get(4)?,
                line_end: row.get(5)?,
                signature: row.get(6)?,
                doc: row.get(7)?,
                content: row.get(8)?,
            })
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };
        rows.filter_map(|r| r.ok()).collect()
    }
}

/// Turn free text into an FTS5 prefix query: every word becomes a quoted prefix term, joined
/// with OR. Quoting keeps punctuation and keywords literal, so `user-service`, `X.php`,
/// `App\Models` and the word `AND` search for themselves instead of raising an FTS5 syntax
/// error (which made the search silently return nothing). `;` separates sub-queries.
pub fn fts_prefix_query(raw: &str) -> String {
    raw.split(';')
        .flat_map(|part| part.split_whitespace())
        .filter(|w| w.chars().count() > 1)
        .map(|w| format!("\"{}\"*", w.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// Whether `path` exists and was not modified after `last_parsed` (Unix seconds).
fn file_is_fresh(path: &std::path::Path, last_parsed: i64) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .is_some_and(|d| d.as_secs() as i64 <= last_parsed)
}

#[cfg(test)]
mod fts_query_tests {
    use super::fts_prefix_query;

    #[test]
    fn quotes_each_term() {
        assert_eq!(fts_prefix_query("wallet balance"), r#""wallet"* OR "balance"*"#);
        assert_eq!(fts_prefix_query("a; user-service"), r#""user-service"*"#);
        assert_eq!(fts_prefix_query(r#"say "hi""#), r#""say"* OR """hi"""*"#);
        assert_eq!(fts_prefix_query(""), "");
    }
}

#[cfg(test)]
mod language_filter_tests {
    use super::*;
    use crate::builder::DOC_LANGUAGES;

    #[test]
    fn search_leaves_out_excluded_languages() {
        let db = crate::schema::init_database(":memory:").unwrap();
        db.execute_batch(
            "INSERT INTO files (path, language) VALUES ('README.md', 'markdown'), ('src/deploy.ts', 'typescript');
             INSERT INTO symbols (name, kind, file, line_start, line_end) VALUES
               ('Deploy pipeline', 'Section', 'README.md', 1, 3),
               ('deployPipeline', 'Function', 'src/deploy.ts', 1, 5);",
        )
        .unwrap();
        let q = GraphQueries::new(&db);
        let files = |rows: Vec<SymbolRow>| rows.into_iter().map(|r| r.file).collect::<Vec<_>>();

        assert_eq!(files(q.search_symbols_filtered("deploy*", 10, None, &[])).len(), 2);
        assert_eq!(files(q.search_symbols_filtered("deploy*", 10, None, DOC_LANGUAGES)), ["src/deploy.ts"]);
        assert_eq!(files(q.search_symbols_filtered("deploy*", 10, Some("Section"), DOC_LANGUAGES)), Vec::<String>::new());
        assert_eq!(q.files_in_languages(DOC_LANGUAGES), HashSet::from(["README.md".to_string()]));
        assert!(q.files_in_languages(&[]).is_empty());
    }
}
