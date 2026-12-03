## Mandatory: Code exploration via graphmind

In any graphmind-registered project, code exploration goes through the graphmind MCP tools FIRST, before grep/rg/find, Glob, reading whole files or spawning Explore agents:

| Need | Tool |
|------|------|
| Find a symbol by name or intent | `gm_search` |
| Read one symbol: source + callers + callees | `gm_fn` (prefer it over Read when you know the name) |
| Structure of a file before reading it | `gm_outline` |
| Who reaches this function | `gm_who_calls_chain`, `gm_query` |
| Blast radius before changing a function or file | `gm_fn_impact`, `gm_impact` |
| Impact of the current diff, before a commit or PR | `gm_diff_impact` |
| A symbol in another registered project | `gm_cross_query` |

Grep stays right for string literals, config values, env vars, logs and non-code files. In a registered project, a grep for a code symbol is refused by the graphmind hook; if graphmind can't answer, re-run it with `# graphmind-tried` appended (Grep tool: `|graphmind-tried` appended to the pattern).

When you delegate code work to a sub-agent, tell it to use these tools. In another git worktree, pass `project=<absolute path of the worktree>`.

Outside a registered project (`graphmind which` prints nothing and exits with code 1), use `gm_list_projects` and pass `project=<slug>` for questions about a registered project. For the current folder when it is not registered, use your normal tools (and suggest `graphmind init` to index it). The user can also type `/gm <query>`.

**Memory**: when a durable decision, convention or bug emerges, save it with `gm_memory_add` (type decision, convention, pattern or bug), project-scoped by default, `global=true` for cross-project or personal facts. When the user corrects a decision, update its fact (`gm_memory_update`) instead of adding another. `priority` only for the few facts every session needs. Skip task progress and anything derivable from code or git.