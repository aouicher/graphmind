use crate::handlers;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, Content, Implementation, ListToolsResult,
    ServerCapabilities, ServerInfo, Tool,
};
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, ServiceExt, transport::stdio};
use serde_json::json;
use std::sync::{Arc, OnceLock};

static SESSION_NOTICE_SHOWN: OnceLock<()> = OnceLock::new();

fn take_session_notice() -> Option<String> {
    if SESSION_NOTICE_SHOWN.set(()).is_err() {
        return None; // already shown this session
    }
    handlers::update_notice()
}

#[derive(Debug, Clone)]
pub struct GraphmindServer;

fn make_tool(name: &'static str, description: &'static str, schema: serde_json::Value) -> Tool {
    let input_schema: Arc<serde_json::Map<String, serde_json::Value>> = match schema {
        serde_json::Value::Object(map) => Arc::new(map),
        _ => Arc::new(serde_json::Map::new()),
    };
    Tool::new(name, description, input_schema)
}

/// The tools the server lists, with their input schemas.
pub fn tool_defs() -> Vec<Tool> {
    vec![
        make_tool("gm_query", "Resolve a symbol to its location + direct callers/callees as compact 5-line snippets (no full source). Use when you need the call graph but not the implementation. For full source, use gm_fn. Use file= or kind= to disambiguate overloaded names. When the name resolves to one definition, also lists the facts anchored on it.", json!({
            "type": "object",
            "properties": {
                "symbol": { "type": "string", "description": "Symbol name to find" },
                "file": { "type": "string", "description": "Filter by file path to disambiguate common symbol names" },
                "kind": { "type": "string", "description": "Filter by symbol kind: Function, Method, Class, Interface, Type, Constant, Variant" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional — defaults to this server's project; \"*\" for every registered project)" },
                "limit": { "type": "integer", "description": "Max matching symbols (default 5) and callers/callees (default 15) to return" },
                "offset": { "type": "integer", "description": "Skip N callers/callees for pagination (default 0)" }
            },
            "required": ["symbol"]
        })),
        make_tool("gm_fn", "Returns full source code + direct callers + direct callees for ONE symbol. Use when you need to read the implementation. Returns more data than gm_query (full source vs 5-line snippets). Pass file= or kind= when the name is ambiguous. When the name resolves to one definition, also lists the facts anchored on it.", json!({
            "type": "object",
            "properties": {
                "symbol": { "type": "string", "description": "Function name" },
                "file": { "type": "string", "description": "Filter by file path to disambiguate common symbol names" },
                "kind": { "type": "string", "description": "Filter by symbol kind: Function, Method, Class, Interface, Type, Constant, Variant" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional — defaults to this server's project; \"*\" for every registered project)" },
                "limit": { "type": "integer", "description": "Max matching symbols (default 5) and callers/callees (default 15) to return" },
                "offset": { "type": "integer", "description": "Skip N callers/callees for pagination (default 0)" }
            },
            "required": ["symbol"]
        })),
        make_tool("gm_deps", "Returns all symbols a file imports or uses (outgoing dependencies). Use before refactoring to understand what a file depends on. Reverse direction: gm_impact (what depends on this file).", json!({
            "type": "object",
            "properties": {
                "file": { "type": "string", "description": "File path" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" },
                "limit": { "type": "integer", "description": "Max symbols to return (default 100)" }
            },
            "required": ["file"]
        })),
        make_tool("gm_impact", "Returns all files that transitively depend on a given file (incoming, reverse of gm_deps). Use before deleting or changing a file's public API to understand blast radius.", json!({
            "type": "object",
            "properties": {
                "file": { "type": "string", "description": "File path" },
                "depth": { "type": "integer", "description": "Max traversal depth (default 5)" },
                "limit": { "type": "integer", "description": "Max files listed, sorted by path (default 100; 0 counts as 1)" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" }
            },
            "required": ["file"]
        })),
        make_tool("gm_fn_impact", "Returns all transitive callers of a function (full blast radius at symbol level). Use before changing a function's signature or behavior. Complements gm_impact (file-level) — this is symbol-level. Pass file= when the name is ambiguous (matches multiple symbols across the codebase). Compact text: one line per caller, no source unless include_content=true.", json!({
            "type": "object",
            "properties": {
                "symbol": { "type": "string", "description": "Function name" },
                "file": { "type": "string", "description": "Filter by file path to disambiguate common symbol names" },
                "limit": { "type": "integer", "description": "Max callers and files listed (default 50)" },
                "include_content": { "type": "boolean", "description": "Include each caller's source, 100 lines at most (longer ones show their first 60 and last 20) (default false)" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" }
            },
            "required": ["symbol"]
        })),
        make_tool("gm_map", "Lists the most connected files in the project ranked by edge count (imports + importers). Use as the first step to understand project architecture. Returns file names with connectivity scores — not a full dependency graph.", json!({
            "type": "object",
            "properties": {
                "limit": { "type": "integer", "description": "Max results (default 20)" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" }
            }
        })),
        make_tool("gm_cycles", "Detects circular dependencies between files in the project. Reports groups of files that depend on each other (any loop length, calls and imports), each with one concrete cycle; test and doc files excluded by default. Use when diagnosing build issues, layering violations, or before major refactors.", json!({
            "type": "object",
            "properties": {
                "include_tests": { "type": "boolean", "description": "Also report cycles through test and documentation files (default false)" },
                "limit": { "type": "integer", "description": "Max cycle groups listed (default 20)" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" }
            }
        })),
        make_tool("gm_memory_search", "Searches saved memory entries by keyword (decisions, patterns, conventions, bugs). Call at session start with relevant topic keywords to recall prior context. Returns ranked entries with type and tags. Use gm_memory_list to browse all entries without filtering.", json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Search query" },
                "limit": { "type": "integer", "description": "Max results (default 20)" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" }
            },
            "required": ["query"]
        })),
        make_tool("gm_memory_add", "Save a durable fact to persistent memory: a decision, pattern, convention, preference or bug that a future session needs. Not task progress or anything derivable from code or git. No confirmation needed — saves immediately. Backtick the code names the fact is about to anchor it.", json!({
            "type": "object",
            "properties": {
                "content": { "type": "string", "description": "The fact/decision/pattern to remember. Keep atomic: one clear fact per entry." },
                "type": { "type": "string", "description": "Memory type: decision, pattern, convention, bug, context, session" },
                "tags": { "type": "array", "items": { "type": "string" }, "description": "Tags for categorization" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional — for project-scoped facts)" },
                "global": { "type": "boolean", "description": "Store as global memory (default false) — use for user preferences, cross-project knowledge" },
                "priority": { "type": "boolean", "description": "Always-inject memory (shown at every session start). Only for the few facts every session needs." },
                "anchors": { "type": "array", "items": { "type": "string" }, "description": "Code the fact depends on, as \"name\" or \"name@file\" (optional; names in backticks are anchored automatically). graphmind flags the fact when that code changes." }
            },
            "required": ["content"]
        })),
        make_tool("gm_memory_update", "Edit a saved memory fact in place. Use ONLY when the user changes or corrects a decision, or asks to change a stored fact; never to tidy, reword or reorganize memory while working on another task. Keeps the fact's id and created date. Changing the type resets the expiry when the new type has a different lifetime; removing priority resets the recall count.", json!({
            "type": "object",
            "properties": {
                "id": { "type": "string", "description": "Entry id, or its 8-character prefix as shown in search results" },
                "content": { "type": "string", "description": "New text (optional)" },
                "tags": { "type": "array", "items": { "type": "string" }, "description": "Replace the tags; [] removes them all (optional)" },
                "type": { "type": "string", "description": "New type: decision, pattern, convention, bug, context, session (optional)" },
                "priority": { "type": "boolean", "description": "Set or clear always-inject (optional)" },
                "confirm": { "type": "boolean", "description": "For a fact marked ⚠: say it is still true, so the code it names as it is now is accepted (optional). New content anchors the fact again on the current code instead." },
                "project": { "type": "string", "description": "Project slug (optional)" }
            },
            "required": ["id"]
        })),
        make_tool("gm_memory_list", "Lists all memory entries for a project without filtering (paginated). Use to audit what has been saved or when you don't have a specific search keyword. For keyword-based recall, prefer gm_memory_search.", json!({
            "type": "object",
            "properties": {
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" },
                "limit": { "type": "integer", "description": "Max results (default 20)" }
            }
        })),
        make_tool("gm_session_analyze", "Batch-save multiple facts from a session in one call with automatic dedup. Pass an array of facts (content, type, tags, priority). Skips entries too similar to existing ones (Jaccard>0.80). Use at the end of a session, when several durable facts emerged, instead of multiple gm_memory_add calls.", json!({
            "type": "object",
            "properties": {
                "facts": {
                    "type": "array",
                    "description": "Array of facts to save",
                    "items": {
                        "type": "object",
                        "properties": {
                            "content": { "type": "string", "description": "The fact — atomic, specific, one clear statement" },
                            "type": { "type": "string", "description": "Memory type: decision, pattern, convention, bug, context" },
                            "tags": { "type": "array", "items": { "type": "string" }, "description": "Optional tags" },
                            "priority": { "type": "boolean", "description": "Always-inject memory (shown at every session start). Only for the few facts every session needs." },
                            "anchors": { "type": "array", "items": { "type": "string" }, "description": "Code the fact depends on, as \"name\" or \"name@file\" (optional)" }
                        },
                        "required": ["content"]
                    }
                },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional — scopes to project)" },
                "global": { "type": "boolean", "description": "Store as global memory (default false)" }
            },
            "required": ["facts"]
        })),
        make_tool("gm_list_projects", "Lists all projects registered with graphmind (name, slug, root path, last build time). Use to discover available project slugs before calling project-scoped tools. No parameters required.", json!({
            "type": "object",
            "properties": {}
        })),
        make_tool("gm_status", "Returns graph health stats for a project: symbol count, edge count, file count, last build time, and schema version. Use to verify the index is up to date before a complex analysis session.", json!({
            "type": "object",
            "properties": {
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" }
            }
        })),
        make_tool("gm_context", "Returns a combined session bootstrap payload: graph stats, recent memory entries, and cross-project links in one call. Use at session start when you need full project context quickly.", json!({
            "type": "object",
            "properties": {
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" }
            }
        })),
        make_tool("gm_cross_query", "Searches for a symbol by name across ALL registered projects. Use when you don't know which project owns a symbol, or when tracing a call that crosses project boundaries. Returns matches with project slug and file location.", json!({
            "type": "object",
            "properties": {
                "symbol": { "type": "string", "description": "Symbol name to find" },
                "limit": { "type": "integer", "description": "Max matches listed per project (default 5)" },
                "include_content": { "type": "boolean", "description": "Include each match's source, 100 lines at most (longer ones show their first 60 and last 20) (default false)" }
            },
            "required": ["symbol"]
        })),
        make_tool("gm_cross_deps", "Lists all known cross-project dependency links for a specific project (what other projects it references or is referenced by). Use when analyzing inter-repo coupling or planning cross-project refactors. Requires project slug.", json!({
            "type": "object",
            "properties": {
                "project": { "type": "string", "description": "Project slug or absolute checkout path" }
            },
            "required": ["project"]
        })),
        make_tool("gm_cross_links", "Lists all cross-project dependency links across every registered project in one call. Use for a global view of inter-repo relationships. For links scoped to one project, use gm_cross_deps instead.", json!({
            "type": "object",
            "properties": {
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional — keeps only that project's links)" }
            }
        })),
        make_tool("gm_diff_impact", "Analyzes the current git diff and returns which symbols and files are affected, plus their transitive dependents. Use before committing or reviewing a PR to understand the real blast radius of staged changes.", json!({
            "type": "object",
            "properties": {
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" },
                "depth": { "type": "integer", "description": "Max trace depth (default 5)" }
            }
        })),
        make_tool("gm_search", "Full-text + semantic search of symbols by name or intent keyword, in this server's project unless project= says otherwise. Use for discovery when you don't know the exact name. Returns ranked list with file and line. When exactly 1 result matches, auto-expands with callers/callees. Use gm_fn once you know the exact name.", json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Search query (natural language or FTS5 syntax, use ; for multi-query)" },
                "limit": { "type": "integer", "description": "Max results (default 20)" },
                "kind": { "type": "string", "description": "Filter by symbol kind: function, class, method, interface, type" },
                "include_content": { "type": "boolean", "description": "Include full source code in results (default false)" },
                "code_only": { "type": "boolean", "description": "Only source-code symbols: skip markdown, yaml, toml and html files (default false)" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional — defaults to this server's project only; \"*\" for every registered project)" }
            },
            "required": ["query"]
        })),
        make_tool("gm_listeners", "Finds all functions/methods registered as listeners for a named domain event. Returns qualified names (e.g. Payments::BankCardPaymentListener#buy_order_created) with file locations. Use when tracing event-driven flows or mapping side effects of an event.", json!({
            "type": "object",
            "properties": {
                "event": { "type": "string", "description": "Event name (e.g. buy_order_created, order_created)" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional — defaults to this server's project only; \"*\" for every registered project)" }
            },
            "required": ["event"]
        })),
        make_tool("gm_outline", "Returns the hierarchical symbol structure of a file (Class > Methods, Module > Functions) with line numbers and qualified names. Use before reading or editing a file to understand its shape without loading full source. Prefer over gm_file when you only need structure.", json!({
            "type": "object",
            "properties": {
                "file": { "type": "string", "description": "File path (relative to project root)" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" }
            },
            "required": ["file"]
        })),
        make_tool("gm_who_calls_chain", "Traces transitive callers of a symbol up to N hops (BFS). Answers 'how is this function reached?' Returns the call tree from entry points down. Use gm_fn_impact for a flat list; use this when you need the path structure.", json!({
            "type": "object",
            "properties": {
                "symbol": { "type": "string", "description": "Symbol name to trace callers for" },
                "depth": { "type": "integer", "description": "Max traversal depth (default 3)" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" }
            },
            "required": ["symbol"]
        })),
        make_tool("gm_dead_code", "Finds symbols (functions/methods/classes) with zero incoming call edges — likely dead code candidates. Returns name, kind, and file location. Results are heuristic: public API symbols or test helpers may appear here even if used externally.", json!({
            "type": "object",
            "properties": {
                "kind": { "type": "string", "description": "Filter by symbol kind: Function, Method, Class (default: Function+Method)" },
                "limit": { "type": "integer", "description": "Max results (default 50)" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" }
            }
        })),
        make_tool("gm_export", "Exports a file's dependency subgraph or a symbol's call neighborhood as Mermaid or DOT graph text. Use for visualizing architecture in docs or diagrams. Provide either file= (file subgraph) or symbol= (call neighborhood). Not for querying — use gm_deps or gm_fn for that.", json!({
            "type": "object",
            "properties": {
                "file": { "type": "string", "description": "File path (exports file subgraph)" },
                "symbol": { "type": "string", "description": "Symbol name (exports neighborhood)" },
                "format": { "type": "string", "description": "Output format: mermaid (default) or dot" },
                "depth": { "type": "integer", "description": "Neighborhood depth for symbol mode (default 2)" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" }
            }
        })),
        make_tool("gm_file", "Returns the raw source content of an indexed file of a registered project, given by its path relative to the project root as gm_outline and gm_search report it. Files graphmind doesn't index (dotfiles, gitignored files, files it doesn't parse) are not served. Use when you need to read a file's source, not just symbols. Prefer gm_outline when you only need structure, and gm_fn when you need a specific symbol. Returns pages of about 10k tokens, cut after the last whole line that fits; a page that stops before the end of the file ends with a note giving the offset (and, inside a very long line, the column) to continue from.", json!({
            "type": "object",
            "properties": {
                "file": { "type": "string", "description": "Path of an indexed file, relative to the project root" },
                "offset": { "type": "integer", "minimum": 1, "description": "1-based line number to start from (default 1)" },
                "column": { "type": "integer", "minimum": 1, "description": "1-based byte column within that line to start from (default 1); the continuation note fills it in for lines longer than a page" },
                "limit": { "type": "integer", "minimum": 0, "description": "Max lines to return (default 0: no line limit; a page is still about 10k tokens at most)" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" }
            },
            "required": ["file"]
        })),
        make_tool("gm_similar", "Finds structurally similar symbols to a given one — same kind, comparable size and callee count. Use to detect duplication, find parallel implementations, or spot refactoring candidates. Returns symbols ranked by structural similarity score.", json!({
            "type": "object",
            "properties": {
                "symbol": { "type": "string", "description": "Symbol name to find similar matches for" },
                "limit": { "type": "integer", "description": "Max results (default 10)" },
                "project": { "type": "string", "description": "Project slug or absolute checkout path (optional)" }
            },
            "required": ["symbol"]
        })),
    ]
}

impl ServerHandler for GraphmindServer {
    fn get_info(&self) -> ServerInfo {
        let capabilities = ServerCapabilities::builder()
            .enable_tools()
            .build();
        ServerInfo::new(capabilities)
            .with_server_info(Implementation::new("graphmind", env!("CARGO_PKG_VERSION")))
            .with_instructions("Local-first code intelligence with persistent memory.\n\nCODE EXPLORATION — use these tools FIRST, before grep/rg/find, Glob, reading whole files or Explore agents:\n- gm_search: find a symbol by name or intent. Start here when you don't know the exact name.\n- gm_fn: ONE symbol's source + callers + callees. Prefer it over reading the whole file. Pass file= to disambiguate common names.\n- gm_outline: a file's structure, before reading it.\n- gm_who_calls_chain / gm_query: how a function is reached.\n- gm_map: the project's main files, to get oriented. gm_deps / gm_impact: what a file uses / what depends on it.\n- gm_listeners: who handles a domain event (e.g. order_created).\n- gm_fn_impact / gm_impact: blast radius before changing a function or file.\n- gm_diff_impact: impact of the current git diff, before committing or opening a PR.\n- Do NOT chain gm_fn after every gm_search: for simple lookups, gm_search results are enough.\nGrep stays right for string literals, config values, env vars, logs and non-code files. When you delegate code work to a sub-agent, tell it to use these tools.\nFRESHNESS: graphmind's git hooks rebuild the graph after each commit, merge and checkout; code changed and not yet committed is not in it, so read that code directly.\n\nWORKTREES: tools target the checkout this server was started in. When you work in another git worktree (e.g. after switching into .claude/worktrees/<name>), pass project=<absolute path of that worktree> so answers come from its branch.\n\nMEMORY:\n1. RECALL: when past decisions or conventions would change your answer, call gm_memory_search with relevant keywords.\n2. SAVE: when a durable decision, convention, pattern or bug emerges, call gm_memory_add. No confirmation needed. Skip task progress and anything derivable from code or git. Put the names of the code a fact is about in backticks (`handle_query`): graphmind anchors the fact to that code.\n3. CHANGE: when the user changes or corrects a decision, update its fact with gm_memory_update (find its id with gm_memory_search) instead of adding a contradicting one next to it: saved facts carry no dates, so two contradicting facts can't be told apart. A fact marked ⚠ names code that changed or is gone: read the code, then rewrite the fact, or, if it is still true, confirm it (`gm_memory_update` with `confirm=true`).\n4. PRIORITY: set priority only on the few facts every session needs. Priority facts are injected into every session, so each extra one crowds out the others.\n5. SCOPE: Use project=<slug> for project-specific facts. Use global=true for cross-project knowledge.")
    }

    async fn on_initialized(&self, context: rmcp::service::NotificationContext<RoleServer>) {
        // Not awaited here: the reply to `roots/list` is read by the loop this runs in.
        tokio::spawn(crate::roots::refresh(context.peer));
    }

    async fn on_roots_list_changed(&self, context: rmcp::service::NotificationContext<RoleServer>) {
        tokio::spawn(crate::roots::refresh(context.peer));
    }

    fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: rmcp::service::RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ListToolsResult, McpError>> + Send + '_ {
        std::future::ready(Ok(ListToolsResult {
            meta: None,
            next_cursor: None,
            tools: tool_defs(),
        }))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: rmcp::service::RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        if !crate::graph_helpers::env_decides_project() {
            crate::roots::ensure(context.peer.clone()).await;
        }
        let name = &request.name;
        let args = serde_json::to_value(&request.arguments).unwrap_or_default();
        let result = handlers::dispatch_tool(name, &args);

        let is_error = result.get("isError").and_then(|v| v.as_bool()).unwrap_or(false);
        let text = if let Some(content_arr) = result.get("content").and_then(|v| v.as_array()) {
            content_arr
                .iter()
                .filter_map(|c| c.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            serde_json::to_string_pretty(&result).unwrap_or_default()
        };

        let text = if let Some(notice) = take_session_notice() {
            format!("{notice}\n\n{text}")
        } else {
            text
        };
        let content = vec![Content::text(text)];
        if is_error {
            Ok(CallToolResult::error(content))
        } else {
            Ok(CallToolResult::success(content))
        }
    }
}

pub async fn run_mcp_server() -> Result<(), Box<dyn std::error::Error>> {
    graphmind_config::on_worktree_linked(graphmind_config::spawn_background_build);
    // Check for a new release in the background, so MCP-only users get update notices.
    std::thread::spawn(|| graphmind_config::releases::check_latest_version(5));

    let (stdin, mut stdout) = stdio();
    let mut stdin = tokio::io::BufReader::new(stdin);

    // Some clients probe with a vendor-specific request before `initialize`
    // (Copilot CLI sends `server/discover`). rmcp's handshake accepts only
    // `ping` before `initialize` and aborts on anything else, so answer those
    // probes with -32601 here and hand rmcp a stream that starts at the first
    // message it can handle. See handshake.rs and issue #109.
    let carry = crate::handshake::answer_preinit_probes(&mut stdin, &mut stdout).await;

    // Replay the message that ended the probe phase, then the live stdin.
    let input = crate::handshake::prepend(carry, stdin);

    let service = GraphmindServer.serve((input, stdout)).await?;
    service.waiting().await?;
    Ok(())
}
