<!-- GM:START -->
<!-- GM:VERSION:0.3.17 -->

## Mandatory: Code exploration via graphmind

In a graphmind-registered project (`graphmind which` exits 0), explore code with graphmind FIRST, before grep/rg/find, Glob, reading whole files or spawning Explore agents. The MCP tools are `mcp__graphmind__gm_*` (load them with ToolSearch when they are deferred); without MCP, the CLI column does the same.

| When you need | MCP tool | CLI |
|---|---|---|
| A symbol, by name or intent | `gm_search` | `graphmind search "<query>"` |
| One symbol's source + callers + callees (over Read) | `gm_fn` | `graphmind fn <name>` |
| Where a symbol is and who calls it, without source | `gm_query` | `graphmind query <name>` |
| A file's structure, before reading it | `gm_outline` | `graphmind outline <file>` |
| The project's main files, to get oriented | `gm_map` | `graphmind map` |
| What a file uses / what depends on it | `gm_deps` / `gm_impact` | `graphmind deps <file>` / `graphmind impact <file>` |
| Who handles a domain event (e.g. `order_created`) | `gm_listeners` | `graphmind listeners <event>` |
| How a function is reached, from its entry points | `gm_who_calls_chain` | `graphmind who-calls <name>` |
| Blast radius, before changing a function | `gm_fn_impact` | `graphmind fn-impact <name>` |
| Impact of the current diff, before a commit or PR | `gm_diff_impact` | `graphmind diff-impact` |
| Dead code, import cycles, look-alike code (refactoring) | `gm_dead_code`, `gm_cycles`, `gm_similar` | `graphmind dead-code`, `graphmind cycles`, `graphmind similar <name>` |
| A symbol in another registered project | `gm_cross_query` | `graphmind cross query <name>` |
| A past decision or convention | `gm_memory_search` | `graphmind memory search "<query>"` |

Grep stays right for string literals, config values, env vars, logs and non-code files. A grep for a code symbol is refused by the graphmind hook; if graphmind can't answer, re-run it with `# graphmind-tried` appended (Grep tool: `|graphmind-tried` appended to the pattern).

graphmind's git hooks rebuild the graph after each commit, merge and checkout: code changed in this session and not yet committed is not in it. Read that code directly, or run `graphmind build` after a large change.

When you delegate code work to a sub-agent, tell it to use these tools. In another git worktree, pass `project=<absolute path of the worktree>`. Outside a registered project, use `gm_list_projects` and pass `project=<slug>` for questions about a registered project; for an unregistered folder, use your normal tools (and suggest `graphmind init`). The user can also type `/gm <query>`.

**Memory**: when a durable decision, convention or bug emerges, save it with `gm_memory_add` (type decision, convention, pattern or bug), project-scoped by default: outside a registered project, pass `project=<slug>` when the fact is about one, `global=true` only for cross-project or personal facts. When the user corrects a decision, update its fact (`gm_memory_update`) instead of adding another. `priority` only for the few facts every session needs. Skip task progress and anything derivable from code or git.

## graphmind

Last build: 2026-12-04 | 56 symbols | 36 edges | 9 files
Languages: typescript (5), rust (1), ruby (1), python (1), go (1)
MCP: `graphmind mcp` (stdio)


| Need | MCP tool | CLI equivalent |
|------|----------|----------------|
| Find symbol | `gm_fn` | `graphmind fn <name>` |
| Search by intent | `gm_search` | `graphmind search "<query>"` |
| File dependencies | `gm_deps` | `graphmind deps <file>` |
| Symbol resolution | `gm_query` | `graphmind query <name>` |
| Blast radius | `gm_fn_impact` | `graphmind fn-impact <name>` |
| Git diff impact | `gm_diff_impact` | `graphmind diff-impact` |
| Project overview | `gm_map` | `graphmind map` |
| File outline | `gm_outline` | `graphmind outline <file>` |
| Raw file content | `gm_file` | `graphmind file <file>` |
| Who calls chain | `gm_who_calls_chain` | — |
| Dead code | `gm_dead_code` | — |
| Cross-project | `gm_cross_query` | `graphmind cross query` |
| Memory search | `gm_memory_search` | `graphmind memory search` |

Only fall back to grep/find for: string literals, config values, non-code patterns.

### Rebuild when
Structural changes, new modules, after merge.
Command: `graphmind build`
<!-- GM:END -->