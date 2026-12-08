# Changelog

User-facing changes per release. Each entry becomes the release notes on GitHub.
Releases before 0.3.0: see [GitHub releases](https://github.com/aouicher/graphmind/releases).

## [Unreleased]

### Fixed

- **`graphmind memory add` now embeds the new entry**, as `gm_memory_add` and `memory update` already did. Entries saved from the CLI used to have no vector, so `gm_memory_search` found them by keywords only.
- **`memory delete` and consolidate (`memory clean`, `memory consolidate`, `memory list --clean` and the daily background clean) now delete the vectors of the entries they remove.** Before, `memory_embeddings.db` kept those vectors, and the deleted entries' text with them.

### Added

- **`graphmind memory reindex`** embeds entries that have no vector or a stale one, deletes vectors whose entry is gone or whose text was emptied, then compacts the file (`VACUUM` and a WAL checkpoint), so deleted text doesn't stay readable in its free pages. `--dry-run` only counts; `--all` re-embeds every entry, for example after changing the embedding model. It prints counts only, never entry text, and exits 1 when an embedding failed.

### Upgrading

Run `graphmind memory reindex --dry-run` to see how many entries have no vector, then `graphmind memory reindex` to embed them. It sends those entries' text to your embedding provider, as saving them through the MCP tools does.

## [0.3.26] - 2026-12-07

### Fixed
- The Linux CLI binary runs on Ubuntu 22.04 and 24.04 LTS again; releases since 0.3.8 required glibc 2.43. The release now builds on Ubuntu 22.04 and fails if the binary needs a newer glibc than 2.35.

### Upgrading
- `graphmind update` keeps the installed binary if the downloaded one does not start. To recover a broken install, reinstall 0.3.7 or build from source.

## [0.3.25] - 2026-12-07

### Fixed
- The pre-push hook no longer blocks a push when `graphmind diff-impact` fails, for example in a checkout graphmind doesn't know (a scratch `git worktree`). Hook runners that run hooks with `sh -e`, such as husky, refused the push. The output is informational only.

### Upgrading
- Hooks installed by earlier versions are fixed in place by `graphmind update` or `graphmind setup`; only the old `diff-impact` line changes, so lines you added to the hook are kept.

## [0.3.24] - 2026-12-06

### Added
- Ruby constants (`TAG_TILVEST = ...`, `Point = Struct.new(...)`, a heredoc to its end) are symbols of kind `Constant`, and a memory fact naming one (`Customer::TAG_TILVEST`) is anchored on its definition instead of being listed as citing code not found.

### Changed
- The search hook leaves a grep for a constant to grep, as it does for an enum variant: the graph holds its definition, not its uses.
- A memory fact naming a symbol defined in several files is anchored on the one in a file the fact cites (`STATUSES` in `app/models/customer.rb`), and a qualified name (`Payments::NotFound`) finds a constant even when a class elsewhere has the same name.

### Fixed
- Memory anchors: a Ruby module reopened in several files (`BankTransactions`, a namespace) is no longer reported as "N definitions" when a fact names it, also while one of its files is being edited; naming it with `--anchor` still says why it is not anchored.
- Ruby: a comment above the first method or constant of a class or module is now its doc (it was dropped).

### Upgrading
- Run `graphmind build --reset --all` once so existing projects index Ruby constants.

## [0.3.23] - 2026-12-05

### Added
- Rust constants, statics and enum variants are symbols (kinds `Constant` and `Variant`): `gm_search`, `gm_fn`, `gm_query` and `gm_outline` find them.
- A memory fact naming a Rust constant or variant is anchored on its definition instead of being listed as citing code not found. A function or type wins over a variant of the same name.

### Upgrading
- Run `graphmind build --reset --all` once so existing projects index constants and variants (`build`, `update` and the session notice remind you).

## [0.3.22] - 2026-12-04

### Fixed
- Memory anchors: a short plain lowercase word in a fact (`create`, `find`, `if`, 6 letters at most) is no longer anchored or reported as "Not anchored": it more often means a library call or a keyword. Write it with a qualifier (`Store::create`) or a file (`create@src/store.rs`), or pass it with `--anchor`, to anchor it.
- The "Not anchored" report lists each name once, and a name defined only under another qualifier than the one written (`client.fetch_all`) says so instead of "not a symbol".
- `graphmind memory anchor --backfill` lists the facts that cite code no definition in the checkout matches (renamed or removed?), with their ids, instead of skipping them silently. The list needs a built graph.

## [0.3.21] - 2026-12-04

### Added
- **Memory anchors: a fact knows when the code it names has changed.** When a fact is saved (`gm_memory_add`, `gm_session_analyze`, `graphmind memory add`), the code it names in backticks is anchored: a function, method, class or type by a fingerprint of its body, a constant or config key by the lines of its file that use it. `--anchor name[@file]` (MCP: `anchors`) names code explicitly. Global facts are never anchored, and a fact that can't be anchored is still saved; the response says what was anchored and why the rest wasn't.
- When a fact is recalled (`memory search`, `memory list`, the hooks, `gm_memory_search`, `gm_memory_list`), its anchors are compared with the checkout's code, from the graph and the disk, never git. The worst one adds a short suffix to the fact's line: ` ⚠ changed: name`, ` ⚠ gone: name`, ` ⚠ graph needs rebuild: file` (a file ahead of the graph for 21 days, `GRAPHMIND_ANCHOR_STALE_DAYS`), or ` → moved to file` without a warning. A file newer than the graph gives no verdict until the next build. The suffix fits within `--max-chars`. `gm_memory_search` lines now show the fact's id.
- `graphmind memory check` lists the flagged facts; `memory update <id> --confirm` (MCP: `confirm=true`) accepts the current code of a changed fact that is still true (up to 8 versions per anchor); new text anchors the fact again. `graphmind memory anchor --backfill [--dry-run]` anchors existing facts on today's code.
- `gm_fn` and `gm_query` list the facts anchored on a definition (3 at most, flagged the same way) when the name resolves to one.
- The README, the MCP instructions and the CLAUDE.md block ask for code names in backticks and say what to do with a ⚠ fact.

### Upgrading

Nothing breaks: memory files without anchors are read and written as before. Run `graphmind memory anchor --backfill --dry-run`, then without `--dry-run`, to anchor the facts you already have (they get today's code as the reference, so only later changes are flagged). Auto-setup (setup version 11), or `graphmind setup`, rewrites an unedited CLAUDE.md block. A process of an older version that rewrites a memory file drops its anchors: restart MCP servers after upgrading.

## [0.3.20] - 2026-12-04

### Changed
- MCP: `gm_fn` and `gm_query` cap the matching symbols, not only the callers: 5 by default, or `limit` when given. `gm_fn symbol=create` on a large project used to return every match with its source (74,692 characters for 74 matches). A footer says how many more match and to narrow with `file=` or `kind=`; written code is listed before tests and docs, then by path. The answer is also cut at 40 KB. A call that matches one symbol (`file=` or an exact name) is unchanged. With `project="*"` the answer is always compact text (even with `format=json`) under one 40 KB cap for all projects.
- MCP: `gm_fn_impact`, `gm_impact`, `gm_cross_query` and `gm_context` answer in compact text instead of JSON that embedded the full source of every caller or symbol: name, kind, `file:line` and signature. `gm_fn_impact` and `gm_cross_query` take `include_content=true` and `limit`; `gm_impact` takes `limit` (files sorted by path). Source is shown the same way everywhere: in full up to 100 lines, else the first 60 and last 20. `gm_context` is bounded to about 8 KB (10 memory entries cut to 240 characters, 15 links); its update notice is a text line, and a graph that fails to open is reported as unreadable rather than missing.
- MCP: `gm_cycles` reports groups of files that depend on each other (calls and imports, loops of any length), each with one concrete cycle, instead of a flat list of 2-file pairs. Test and documentation files are left out; `include_tests=true` brings them back; `limit` caps the groups.
- MCP: a `limit` of 0 counts as 1 for these tools, so a list is never empty on purpose.

### Fixed
- MCP: a call without `project` now answers for the session's own project: `CLAUDE_PROJECT_DIR` first (when it resolves to a registered project or a worktree of one), then the client's roots, then the working directory. With `CLAUDE_PROJECT_DIR` set, extra directories in the client's roots no longer steer the default to another project, and the server no longer waits for `roots/list`. It is fixed when the server starts, so a session that moves into another worktree of that repo keeps answering from the env's project (a line on stderr says so): pass `project=<worktree path>`.
- MCP: without `CLAUDE_PROJECT_DIR`, roots in several projects (a worktree and its primary, or a project nested in another, count as one) make a call without `project` fail with the roots and projects found instead of taking the first root; this includes the Claude desktop app with two or more folders open. Pass `project=<absolute path or slug>`. The same repo gives the same answer whatever the order of the roots: a worktree root wins over its primary.

### Upgrading

Clients that parsed the JSON of `gm_fn_impact`, `gm_impact`, `gm_cross_query`, `gm_cycles` or `gm_context` (`caller_count`, `impacted_files`, `cycles`, `results`…) must read the text instead. Nothing in graphmind's own hooks or CLI does.

## [0.3.19] - 2026-12-04

### Fixed
- MCP: `gm_search`, `gm_listeners`, `gm_fn` and `gm_query` no longer search every registered project when the server's project can't be resolved or has no match. They stay in the server's project and say so; `project="*"` searches them all. `gm_search` also embeds the query once per call instead of once per project, which made a search over dozens of projects take ~25 s with a remote embedding model.
- MCP: when the client launches the server from `/` (some desktop MCP clients), the default project now comes from the client's roots (`roots/list`), then `CLAUDE_PROJECT_DIR`, then the working directory (this applies to every tool that takes `project`, memory tools included; only the first root that maps to a project is used). A root that is an unregistered worktree resolves to its repo. When nothing resolves, the error names the working directory and says to pass `project=<absolute path or slug>`.

### Upgrading

Nothing to do: the server picks up the new resolution on its next start. A tool call that relied on the old silent fallback to every project now has to pass `project="*"`.

## [0.3.18] - 2026-12-04

### Changed

- **A grep is refused only when graphmind knows the symbol, and the refusal says where it is.** The search hook looks the name up in the graph first (`graphmind query`). A name the graph holds is refused with its location (`` `listTransactions` (Function) in src/services/transaction.service.ts:120 ``), so the agent can go straight to `gm_fn`. A name the graph doesn't hold (a field, a library call such as `Command::new`, code written since the last build) only gets the once-per-session reminder. On a replay of real sessions, about one refusal in three was for such a name.
- **Every search of a command line is checked, quotes respected.** A `\|` or `|` alternation inside quotes no longer cuts the command in two (`grep -n "def full_name\|def corporate?"` was only reminded), every command of a `;` / `&&` line is checked, and so are searches inside `$(…)`. A search fed by a pipe is still left alone.
- **Fewer refusals of what isn't a symbol lookup:** a count flag anywhere in a short-flag cluster (`-cE`, `-rnc`), code fragments in the pattern (quotes, `=>`, `->`, `$name`), several `-e` patterns, and searches in folders graphmind never indexes (`node_modules`, `site-packages`, `vendor`, virtualenvs, `~/.cargo`, `/tmp`, `/private/tmp`, or a `cd $VAR` it can't follow).

### Fixed

- **`gm_search` and `gm_listeners` search the project you are working in.** Without `project`, they searched every registered project, each up to `limit`: with 47 projects and worktrees, `limit: 30` returned 1,259 results (144,000 characters), more than Claude Code shows, and mostly from other projects. They now search the project of the MCP server's working directory, like `gm_fn` and `gm_query`, and fall back to every project only when it has no match, saying so. `project="*"` searches every project on purpose.
- **`limit` is for the whole answer**, not per project. Across several projects, each project's best hits come first, rank by rank.
- **Generated code comes last** in search results (`generated.ts`, `*.generated.*`, `__generated__/`, `.pb.go`, `_pb2.py`, `.min.js`): its type names match almost any query and pushed the code people wrote out of the list.
- **A signature takes one line**, cut at 120 characters, in search and caller/callee lists: multi-line signatures made one hit take up to ten lines.

## [0.3.17] - 2026-12-04

### Changed

- **The CLAUDE.md block lists the graphmind tools agents were missing.** It now names, by need, `gm_map` (where to start), `gm_deps` / `gm_impact` (what a file uses / what depends on it), `gm_listeners` (who handles a domain event), `gm_query`, the refactoring tools (`gm_dead_code`, `gm_cycles`, `gm_similar`) and `gm_memory_search`, next to the ones already there. Claude Code often loads MCP tools on demand, showing agents only their names: a tool the block doesn't name for a need was rarely used.
- **A CLI column for every tool**, for sessions where the MCP tools aren't loaded (`graphmind search`, `graphmind fn`, `graphmind listeners`…).
- **The block says what the graph doesn't hold yet**: code changed and not yet committed. Agents read that code directly instead of concluding it doesn't exist. The MCP server instructions say the same and name `gm_map`, `gm_deps` and `gm_listeners`.
- **Saving a memory outside a registered project** goes to that project (`project=<slug>`) when the fact is about one; `global=true` stays for cross-project or personal facts.

### Upgrading

Auto-setup (or `graphmind setup`) rewrites the CLAUDE.md block. A block you edited is kept; delete it to get the current one.

## [0.3.16] - 2026-12-04

### Changed

- **A grep for a code symbol is refused in a registered project.** The Claude Code search hook now refuses a `grep`/`rg`/`ugrep`/`ag` (also after `git`, `sudo`, `env`) or Grep-tool search whose pattern names a code symbol (camelCase, snake_case, `Mod::Name`, `Class#method`, `def|class|fn … name`), every time, with the graphmind tool to use instead, once the project's graph is built. Only the pattern is classified: file names, string literals, `*_id`/`*_at`/`*_url`/`*_key` names, ALL_CAPS names, config, logs and non-code files are left alone, and so are counting searches (Grep tool included). A Bash command ending in `# graphmind-tried`, or a Grep pattern ending in `|graphmind-tried`, runs. `echo nudge > ~/.graphmind/search-hook-mode` turns the refusal back into a reminder and `off` switches the search hook off.
- **Reading a large source file whole gets a reminder.** A Read of a source file of 300 lines or more without offset or limit suggests `gm_outline` and `gm_fn`, once per file and at most five times per session.
- **One route for code exploration: the MCP tools.** The CLAUDE.md block, the session briefing, the search hook and the MCP server instructions all point to `gm_search`, `gm_fn`, `gm_outline`, the impact tools and `gm_diff_impact`, instead of the `/gm` skill for some and the tools for others. `/gm` stays for the person to type.
- **Memory is no longer pushed on every session.** The "MUST save" wording is gone, and the prompt hook no longer asks for a `gm_session_analyze` every 10 prompts. Saving a durable decision, convention or bug is unchanged.
- **Prompt search terms handle French.** Elisions (`l'appli`, `s'installe`) and common filler words (`mais`, `alors`, `par contre`…) no longer end up as search terms for the code and memory the prompt hook injects.

### Upgrading

Run `graphmind setup` (or let auto-setup run): it rewrites the hooks and the CLAUDE.md block. A block you edited is kept; delete it to get the current one. Sections written by `graphmind sync` in a project's CLAUDE.md are updated by the next `graphmind sync`.

## [0.3.15] - 2026-11-30

### Changed

- **No change to how graphmind behaves.** The desktop app's tests now run in CI on every pull request, and a release waits for them. The release public key is now always required to check a download, instead of being skippable when empty, which changes nothing for released builds.

### Upgrading

Nothing to do.

## [0.3.14] - 2026-11-30

### Changed

- **`graphmind update` and the desktop app now check the signature of `SHA256SUMS`.** The project's Ed25519 public key is built in, and the CLI download is refused when `SHA256SUMS.sig` is missing or doesn't verify, so a swapped `SHA256SUMS` can no longer vouch for a swapped binary. Releases from this one on are signed. The install script still checks the SHA-256 only. Versions up to 0.3.13 don't check the signature, and nothing prevents going back to an older signed release.

### Upgrading

Nothing to do. Updating from a version that checks signatures to a release published without `SHA256SUMS.sig` fails: reinstall with the install script or Homebrew.

## [0.3.13] - 2026-11-30

### Changed

- **The instruction block `graphmind setup` writes to `~/.claude/CLAUDE.md` asks for `--priority` only on the few facts every session needs.** It said to use it for "critical always-needed facts", while the hooks, the MCP server and the `/gm-memory` skill already asked for the few: every priority fact is injected into every session, so each extra one crowds out the others.
- **The install script checks the downloaded CLI against the release's `SHA256SUMS` before installing it**, like the desktop app and `graphmind update`. It refuses a binary that doesn't match, a release without `SHA256SUMS`, and a `SHA256SUMS` that doesn't list the binary or is malformed, and installs nothing. It needs `sha256sum` or `shasum`, and downloads over https only (curl, wget and gh), except when `GRAPHMIND_RELEASE_BASE` points the download elsewhere, which also turns that enforcement off. This protects against a corrupted or swapped download, not against a compromised release (`SHA256SUMS` is not signed).
- **Releases can ship `SHA256SUMS.sig`, an Ed25519 signature of `SHA256SUMS`.** Once the project's public key is set in graphmind (`RELEASE_PUBLIC_KEY_HEX` in `crates/graphmind-config/src/releases.rs`, published there once signing is enabled), the desktop app and `graphmind update` refuse a `SHA256SUMS` that isn't signed by it. Until then, the signature is not checked. The release CI fails rather than publish unsigned once the key is set, and verifies the signature before uploading. The signature binds no version, so an old signed release can be replayed (rollback is not prevented); rotating the key needs a reinstall for old versions; `install.sh` and the `curl | bash` path do not check it. `scripts/smoke-release.sh` only checks the `.sig` is 64 bytes. Check a release by hand: see `scripts/release-key.md`.

### Upgrading

Run `graphmind setup` to refresh the block in `~/.claude/CLAUDE.md`; a block you edited is left as you set it.

The install script no longer installs 0.3.10 or earlier (they have no `SHA256SUMS`), which reverses the advice in 0.3.11 to use it to go back to those versions. Download the binary from that release's GitHub page and put it in `~/.local/bin`, or build from source: both skip the checksum check.

## [0.3.12] - 2026-11-30

### Changed

- **Memory advice keeps stores small and current.** Agents are now told to update a fact that changed instead of adding a contradicting one, and to set priority only on the few facts every session needs, since priority facts are injected into every session. By @KennethWKZ in #207.

### Upgrading

Nothing to do: the hooks and the `/gm-memory` skill reinstall themselves at the first graphmind command.

## [0.3.11] - 2026-11-30

### Changed

- **Releases publish `SHA256SUMS`, and downloaded CLI binaries are checked against it.** The desktop app and `graphmind update` download the CLI over https only and check it against the release's `SHA256SUMS` before running it, refusing a binary that doesn't match. `graphmind update` to 0.3.10 or earlier, published without `SHA256SUMS`, fails: install those with the install script. This protects against a corrupted or swapped download, not against a compromised release (`SHA256SUMS` is not signed). Check a manual download with `shasum -a 256 -c SHA256SUMS --ignore-missing`.

### Upgrading

Nothing to do. From this version on, `graphmind update` refuses a release published without `SHA256SUMS`: to go back to 0.3.10 or earlier, use the install script.

## [0.3.10] - 2026-11-30

### Added

- **Shell scripts without an extension are indexed.** A regular file with no extension whose first line is a `sh`, `bash`, `zsh`, `dash` or `ksh` shebang, directly or through `env`, is indexed as bash: a repo's own CLI script, `bin/deploy` and the like. The next build picks existing scripts up, and a script that loses its `#!` line leaves the graph at the following build. By @KennethWKZ in #193 (merged as #202).
- **The prompt hook can skip prompts a guard of yours blocks.** In a registered project, if a file exists at `~/.graphmind/prompt-guard`, the `UserPromptSubmit` hook passes it its input on stdin and adds nothing to the prompt (no memories, no code search sent to the embedding provider) when the guard isn't executable, exits non-zero, prints `{"decision":"block"}` or `{"continue":false}`, or prints anything other than one JSON object. Empty output allows the prompt. Keep the guard fast: the hook's 30-second limit is its only timeout. Without the file nothing changes. See "Claude Code search hook" in the README. By @KennethWKZ in #195.
- **Opt a repo out of automatic worktree registration.** graphmind registers a new worktree of a registered repo the first time any command runs in it, the Claude Code hooks included, then builds its graph, which embeds its symbols when semantic search is on. `graphmind link-worktrees off` (in the repo, or with `--slug <project>`) stops that for the whole repo; `on` turns it back on, and `graphmind link-worktrees` prints the setting. Worktrees registered before stay registered; `graphmind unregister <slug>` drops one. In an opted-out worktree, commands, MCP tools and the Claude Code hooks find no project, so they give no memory or code context there. `graphmind list` marks the project `[worktrees not linked]`. By @KennethWKZ in #190.

### Changed

- **`gm_file` returns large files in pages.** A file over about 10k tokens (40,000 bytes) comes back one page at a time, cut after the last whole line (inside a line longer than a page, at a character boundary), with a note saying how to continue. The new `offset` (1-based line), `limit` and `column` (1-based byte within the line) parameters read any range. Smaller files come back exactly as before. By @KennethWKZ in #155 (merged as #201).
- **Resumed sessions are no longer briefed again.** The SessionStart hook exits at once when Claude Code resumes a session (`--resume`, `--continue`, `/resume`), since the briefing is already in its restored transcript. Startup, `/clear` and compaction still brief. By @KennethWKZ in #197.
- **The desktop app installs the CLI to `~/.local/bin`, like the install script**, and only when it finds no graphmind: one it already finds, Homebrew's included, is left alone. It downloads over https only, no longer edits your shell profiles (`graphmind setup` puts the folder on PATH) and no longer creates a `/usr/local/bin` symlink. App commands fail with "graphmind CLI not found: install it with Update CLI in Settings" when no CLI is installed. A failed download no longer leaves a `graphmind.tmp` file behind, and a folder, a non-executable file or a relative PATH entry no longer counts as an installed CLI. By @KennethWKZ in #147 and #152 (merged as #152).

### Fixed

- **Markdown written one paragraph per line is indexed.** Such a document averages over 500 bytes a line, like a minified file, and was left out of the graph. Markdown up to 2,000,000 bytes is now indexed; a larger one-line markdown file is still treated as minified. By @KennethWKZ in #159 (merged as #161).
- **Skipped files leave nothing stale behind.** A file the build skips as minified (over 5,000 bytes, lines averaging over 500 bytes), as not UTF-8, or because the parser refuses it is named on stderr (`Skipped <path>: <reason>`), counted as skipped, and what an earlier build stored for it is removed. Before, such a file kept its old symbols forever, or was dropped without a word. An incremental build prints the line only when the file had records to remove; `graphmind build --full` prints it every time. A file that can't be read (permissions, I/O error) is skipped with a warning and keeps its data. By @KennethWKZ in #159, #160 and #161 (merged as #161).
- **`graphmind build --watch` works for a project inside a `tmp`, `build`, `out`, `log` or `env` folder.** The excluded-folder check ran on the absolute path, so a project under `/tmp`, `~/build` or the like never rebuilt on any edit. Only the folders inside the project count now. It also rebuilds when a `Dockerfile` changes, and no longer rebuilds for a dotfile the build skips. By @KennethWKZ in #194 and #193 (merged as #202).
- **Parallel sessions no longer lose their shown-memory state.** When several Claude Code sessions started at once, one SessionStart hook could delete the state folder another had just made, so that session was offered its priority memories again. Empty state folders are now removed only once they are 10 minutes old. By @KennethWKZ in #196.
- **MCP entries point at a graphmind that exists** when it's installed in `~/.local/bin`, `/usr/local/bin` or Homebrew's folder and the process doesn't have that folder on PATH, as in the desktop app started from the Finder. By @KennethWKZ in #168.
- MCP results cut to size no longer panic when the cut falls inside a multi-byte character. By @KennethWKZ in #155 (merged as #201).
- `graphmind setup` and `graphmind uninstall all` also remove the `~/.graphmind/bin` PATH line older desktop app versions added to `.bash_profile` (with a backup first; `setup` only when `~/.graphmind/bin/graphmind` doesn't exist). By @KennethWKZ in #147 (merged as #152).

### Upgrading

- **Before upgrading, with semantic search on:** extensionless shell scripts and long-line markdown get embedded at the next build, including the automatic ones run by graphmind's git hooks: each function's or section's name, file path, signature and first 512 characters go to your embedding provider. Add `bin/`, `scripts/` or such folders to the project's `exclude` (or `.gitignore`) first if they must not leave the machine.
- **Run `graphmind build --all --full` once.** Any build indexes extensionless shell scripts and markdown written one paragraph per line, but only a full build links calls and links from unchanged files to them. Texts already embedded aren't sent again.
- **Upgrade every graphmind on the machine at once.** The Claude Code hooks reinstall themselves at the first graphmind command after the upgrade, but an older `graphmind` (a leftover `~/.graphmind/bin/graphmind`, an older desktop app, or a `graphmind mcp` server started before the upgrade) puts its own hooks back, which ignore the prompt guard, drops extensionless scripts from the graph, and removes a `link-worktrees off` setting when it rewrites the config. If `~/.graphmind/bin/graphmind --version` is older, delete it and run `graphmind setup` (the hooks and MCP entries use that copy first; setup repoints the MCP entries). Then restart Claude Code and your MCP clients.
- The `graphmind setup` that runs on its own after the upgrade may remove the `~/.graphmind/bin` PATH line from `.bash_profile`; it saves a backup first.
- Building from source needs Rust 1.91 or later.

## [0.3.9] - 2026-11-27

### Fixed

- **`graphmind init <PATH>` sets up `<PATH>` from any folder.** Run from outside the repo, it registered `<PATH>` and then stopped at the git hooks step with "Not in a registered project", leaving the project without hooks or a graph. Run from inside another registered repo, it installed hooks in that repo and built it instead. The hooks and the build now use the project `init` just registered. Reported in #183, fixed by @KennethWKZ in #189.

### Upgrading

Nothing to do.

## [0.3.8] - 2026-11-27

### Fixed

- **Generator functions are indexed.** In TypeScript and JavaScript, `function* name() {}` was never stored as a symbol, so `outline`, `fn` and `who-calls` didn't know it, and calls to it or from it were dropped without a warning. Generator functions are now functions like any other, with their callers and callees. Run `graphmind build --full` once to pick up generators in files that haven't changed. Reported in #187, fixed by @KennethWKZ in #188.
- **Calls made inside arrow functions and object-literal functions are kept.** In TypeScript and JavaScript, a call inside `const f = () => {}`, `const f = function () {}` or `const obj = { k() {}, k: () => {} }` was dropped, so `who-calls` and blast-radius answers missed those callers. When declared at module level, such a function now owns the calls made inside it. Declared inside another function, its calls still go to that function, as before. `const f = function () {}`, `function* () {}` assigned to a const, and `{ k: function* () {} }` are now symbols too, as are functions declared inside a non-exported arrow function. Run `graphmind build --full` once to update files that haven't changed.

### Upgrading

Run `graphmind build --full` once in each TypeScript or JavaScript project. Files that haven't changed keep their old symbols and calls until then.

## [0.3.7] - 2026-10-15

### Fixed

- **Update checks call curl directly, not through rtk.** rtk 1.0 renamed `rtk proxy`, which graphmind used for its update checks; once rtk drops the old name, those checks would have failed. They never needed rtk. The CLI and the MCP server now share one daily check, so a failed check isn't retried by every MCP server start, and `graphmind update` reads the release tag from GitHub's JSON. Thanks @KennethWKZ for spotting the rename.

### Upgrading

Nothing to do.

## [0.3.6] - 2026-10-11

### Fixed

- **A removed worktree no longer lingers.** After `git worktree remove`, the next `graphmind list` or `graphmind build --all` (and the desktop app's project list and "build all") forgets the worktree and deletes its graph, so `build --all` no longer fails on its missing folder. Before, it stayed until another worktree of the repo was registered or `graphmind clean --stale` ran. Projects registered by hand are not affected.

### Upgrading

Nothing to do. Worktrees removed before this version are forgotten by the first `graphmind list` or `graphmind build --all`.

## [0.3.5] - 2026-10-11

### Fixed

- **`graphmind update` downloads to a file of its own.** The new binary is written next to the installed one, under a unique name created for this update, instead of a fixed name in the temp folder: two updates at once no longer corrupt each other, and on a shared machine no other user can put a file in its place. A downloaded binary that crashes now says why.
- **`graphmind build --all` says when a project fails.** It still builds every project, then exits non-zero and names the projects whose build failed, so a script or hook can tell. Thanks @KennethWKZ.
- **The install script no longer fails on a shell profile it can't read or write.** That profile is left as it is, and the script prints the PATH line to add yourself; before, it stopped with an error after installing the binary.

### Upgrading

Nothing to do. Scripts that run `graphmind build --all` now see a non-zero exit code when a project fails to build.

## [0.3.4] - 2026-10-11

### Fixed

- **A build never empties the graph when the project can't be read.** A project folder that exists but can't be read (permissions) fails the build and leaves the graph as it was, as a missing folder already did. A folder inside the project that can't be read keeps its files in the graph, with a warning, instead of having them removed.

### Upgrading

Nothing to do. If a build emptied a project's graph, run `graphmind build --full` on it once.

## [0.3.3] - 2026-10-11

### Added

- **`/gm` works outside an indexed project.** In a session opened elsewhere, the skill checks `graphmind which`, lists the registered projects and targets the one the question is about with `--slug` (asking only when several could match); a question about an unregistered folder goes to the agent's normal tools. `status`, `map`, `cycles`, `export` and `build` now take `--slug` like the other commands. Memory about a project is saved with `--slug <project>`; `--global` is for cross-project or personal facts.
- **Edit a memory in place.** `graphmind memory update <id>` and `gm_memory_update` change a fact's text, type, tags or priority without deleting and re-adding it (`--clear-tags` empties the tags). Thanks @KennethWKZ.
- **`graphmind uninstall skill`.** Turning skills off in the desktop app works; a skill folder that can't be removed is reported. Thanks @KennethWKZ.

### Fixed

- **graphmind is registered in Claude Code per project, pointing at the right binary.** One entry per repository in `~/.claude.json` (or `$CLAUDE_CONFIG_DIR/.claude.json`), under the path Claude Code reads from every worktree and subfolder. `graphmind init`, `graphmind register` and the desktop app write it; unregistering removes it. Setup repairs entries that point at a moved binary. A `graphmind` entry you set up by hand is left alone.
- **Setup never overwrites a file it can't read.** An unreadable or invalid `settings.json`, shell profile or git hook is left byte for byte as it is, with the reason printed. Files are backed up before they change, backups never replace one another, and every write goes through a temp file and a rename. MCP configs that don't parse and edited CLAUDE.md blocks are left as they are.
- **The setup summary says what happened.** "Setup complete" when everything was set up or left as you set it; "Setup finished — not everything was set up" when a file couldn't be read or written.
- **Indexing stays inside the project.** Files linked from outside the project, and links to files the project skips, are no longer indexed. Named pipes and devices no longer block the build. A build fails instead of emptying the graph when the project folder can't be read.
- **Ignored files stay out of the graph.** Exclude patterns and `.gitignore` files follow gitignore rules (`**`, root-anchored entries, `!` negation, nested `.gitignore` files, `.ignore`, the global gitignore). Before, many entries matched nothing, so ignored files were indexed and, with a remote embedding provider, sent to it. Thanks @KennethWKZ.
- **`gm_file` and `graphmind file` only serve indexed files of the project.** Thanks @KennethWKZ.
- **An unknown project is an error.** A slug or path that isn't a registered project fails with "Project '<x>' is not registered (see `graphmind list`)" in the CLI and in every MCP tool, instead of answering from another project. `graphmind unregister <typo>` no longer removes the current project. Memory tools only write for registered projects.
- **Claude Code hooks no longer lose their context.** Hook output stays under Claude Code's 10,000-character limit, priority memories are sent once per session instead of on every prompt, and two hooks that never ran are removed. Thanks @KennethWKZ.
- **The search nudge fires for the searches Claude Code actually runs**, including `rg`/`grep` through Bash and Explore agents.
- **Memory search ranks by what you searched for.** Common words are ignored, names in a fact count like tags, and results are stable from run to run. Thanks @KennethWKZ.
- **Memory no longer promotes almost everything to priority.** The prompt hook's searches don't count as recalls; the threshold is configurable (`memory.auto_promote_min_recalls`, 0 turns it off); entries an earlier version promoted are marked so they rank after the ones you saved as priority. Thanks @KennethWKZ.
- **Memory never loses entries** to concurrent writes, a failed write or an unreadable line. Thanks @KennethWKZ.
- **Semantic search embeds questions as questions.** Queries are sent to Voyage as queries, not documents; `embedding.query_prefix` adds an instruction for other models. Existing indexes keep working. Thanks @KennethWKZ.
- **Reading the graph never writes to it**, and the layout migration runs in one transaction, retried while the database is busy. Thanks @KennethWKZ.
- **PATH points at the real install folder, once,** and only when it's missing. Thanks @KennethWKZ.
- **`/gm` exists.** The main skill is named `gm`, as the instructions say; `/graphmind` keeps working. Thanks @KennethWKZ.
- **No notices or network checks in hooks and scripts,** and a failed update check is cached, so an offline machine doesn't wait on every command. An unreadable `config.json` is never replaced by defaults. Thanks @KennethWKZ.

### Changed

- Exclude patterns are gitignore patterns: `.min.js` now means a file named `.min.js`; use `*.min.js`. Files that are ignored but tracked anyway (`git add -f`) are no longer indexed.
- `graphmind search --code-only` and `gm_search` with `code_only` leave out markdown, yaml, toml and html symbols.

### Upgrading

Setup runs once on its own after the update: it rewrites graphmind's Claude Code entries per repository and updates the hooks, the skills and the CLAUDE.md block (an edited block is left as is). Nothing to rebuild; check your exclude patterns for the gitignore syntax above.

Going back to 0.3.2 after this update leaves the Claude Code hooks inactive (they call `graphmind which`, which 0.3.2 doesn't have). If you downgrade, run `graphmind setup` with 0.3.2.

## [0.3.2] - 2026-10-10

### Fixed

- **Callers no longer disappear after a commit.** An incremental build (the one the post-commit hook runs) dropped every call into a changed file from files that had not changed, so `fn`, who-calls chains, impact analysis and dead-code results got worse with each commit until a `build --full`. Symbols in a changed file now keep their identity, and only that file's own calls and imports are re-resolved. Thanks @KennethWKZ.
- **Semantic search stays in sync with the code.** Edited, renamed and deleted symbols are re-embedded or removed on every build, not only in watch mode, and symbols whose embedding failed are retried on the next build. A failed request no longer drops a whole batch: it is split and retried, so one bad input loses only itself, and an unreachable provider stops after a few attempts instead of timing out hundreds of times. Thanks @KennethWKZ.
- **Local model servers (Ollama, LM Studio) no longer time out mid-build.** The request timeout is 300 s when `openai_base_url` points at this machine (30 s otherwise). Both the timeout and the batch size can be set in the `embedding` section of `config.json` (`request_timeout_secs`, `batch_size`).
- **Search results are stable.** With embeddings on, `graphmind search` and `gm_search` returned a different order from run to run and could list the same symbol twice. Results are now deterministic, and a symbol found by both keyword and semantic search appears once, with its real line and signature. Thanks @KennethWKZ.
- **Searches with punctuation work.** Queries such as `user-service`, `App\Models` or `getBalance()` used to return nothing; they are now matched literally.
- **`--offset` pages correctly.** Page 2 now holds the next results, not unrelated neighbours of page 1.

### Upgrading

Nothing to rebuild. Existing embedding indexes are kept; the next build only embeds what changed or failed before. To restore callers lost by earlier incremental builds, run `graphmind build --full` once.

`graphmind embed --run` now exits 1 when some symbols could not be embedded. `graphmind build` still exits 0.

## [0.3.1] - 2026-10-10

### Fixed

- **Updates via Homebrew (or any binary replacement) now finish configuring graphmind on their own.** After an update, graphmind re-runs its setup automatically, but that run was cut short when the command that started it ended, so it rarely completed — and a recent run by the previous version could postpone it by a day. It now runs as a separate background process, right after the update. In particular, the git hooks introduced in 0.3.0 (rebuild after merge, rebase and branch switch; registration of new worktrees) are now added to existing repos without running `graphmind setup` by hand. Updating with `graphmind update` was not affected.

## [0.3.0] - 2026-10-10

### Git worktree support

graphmind now works in git worktrees. Each checkout of a repo has its own code graph, so answers describe the branch you are on. Memory (decisions, conventions, bugs) is shared by all checkouts of the repo.

- **New worktrees work right away.** `git worktree add`, `claude --worktree`, or any graphmind command or MCP call made from a new checkout registers the worktree automatically. Repo identity is established by git, never guessed from folder names.
- **Claude Code's worktrees resolve to themselves.** Checkouts inside the main one (`.claude/worktrees/<name>`) used to be answered from the main checkout's graph, i.e. another branch. They now get their own.
- **Fast first build.** A new worktree's graph starts as a copy of the main checkout's, then updates in the background. Only the files that differ are parsed.
- **Shared memory.** A worktree reads and writes its main project's memory. `graphmind list` shows `[branch, worktree of <project>]`.
- **Agents switching worktrees mid-session.** MCP tools accept `project=<absolute path of the checkout>`, and the server instructions tell agents when to pass it.
- **Automatic cleanup.** Worktrees registered automatically are forgotten once their directory is deleted. `graphmind clean --stale` prunes the others.

### Git hooks

- New hooks rebuild the graph after **merge/pull**, **rebase/amend** and **branch switch**, in addition to commit. Thanks @KennethWKZ.
- Hooks are installed only in the repo's own git dir (shared by its worktrees). With husky or a shared `core.hooksPath`, graphmind changes nothing and prints the lines to add.
- Builds of the same project now run one at a time, so background builds started by hooks can't collide.

### Safer project resolution

- From a git repo that graphmind doesn't know, commands now fail with a clear error instead of answering from another registered project. Outside any git repo, a single registered project is still used as before (e.g. Claude Desktop).
- MCP calls that can't resolve a project list the registered projects in the error.
- Two checkouts with the same folder name no longer overwrite each other's registration.
- A damaged `config.json` is never replaced by an empty one.
- Writes to `config.json` and to memory files are locked across processes, so concurrent agents don't lose entries.

### Upgrading

No migration, nothing to rebuild. Existing projects, graphs and memory files are used as they are; projects registered before this version recognize their worktrees on first use. After the update, `graphmind setup` runs once on its own and adds the new git hooks to repos that already have graphmind's hooks — repos without them are left alone.
