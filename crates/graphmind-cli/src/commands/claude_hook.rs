use colored::Colorize;
use graphmind_config::mcp_clients::{read_json_config, ConfigRead};
use graphmind_config::paths::home_dir;
use std::fs;
use std::path::PathBuf;

// Hook scripts. Claude Code replaces hook output above 10,000 characters with a short
// preview, so the context-injecting hooks cut their message to MAX_CHARS (9,000). Hooks run
// without a terminal, so graphmind runs only auto-setup inside them, no notices or
// update/announcement checks (`Background` in main.rs). Every script uses `graphmind which`
// (config only) to decide whether the cwd is a registered project.
const PRE_TOOL_HOOK: &str = r#"#!/usr/bin/env bash
# graphmind PreToolUse hook — route code exploration to graphmind
# - A grep/rg/ugrep/ag/Grep search for a code symbol the graph knows is DENIED, every time, with
#   where graphmind has it and the tool to use. Each simple command of a Bash command line is
#   checked (quotes respected, `$(…)` included); only search PATTERNS are classified. Left to
#   grep: string literals and code fragments, counting searches, config/log/doc targets,
#   third-party or scratch folders, and names the graph doesn't hold (fields, library calls,
#   code written since the last build).
#   Escape hatch: `# graphmind-tried` appended to a command, or `|graphmind-tried` appended to a
#   Grep tool pattern. `echo nudge > ~/.graphmind/search-hook-mode` turns the denial into a
#   reminder, `off` into nothing.
# - Other searches (find, Glob, Explore agents, symbol-looking greps the graph can't answer):
#   a reminder, once per session.
# - Read of a large source file without offset/limit: a reminder, once per file (max 5/session).

export PATH="$HOME/.graphmind/bin:$HOME/.local/bin:/usr/local/bin:$PATH"

if ! command -v jq &>/dev/null; then exit 0; fi

INPUT=$(cat)
TOOL_NAME=$(echo "$INPUT" | jq -r '.tool_name // .toolName // empty')
DECL_KW='(def|class|module|fn|func|function|struct|enum|trait|impl|interface|type)'
SRC_EXT='\.(rb|rake|py|ts|tsx|js|jsx|mjs|cjs|go|rs|java|kt|kts|swift|php|cs|scala|ex|exs|c|cc|cpp|h|hpp|vue|svelte|dart|lua|sol)$'
# Targets graphmind never indexes: third-party code and scratch copies. A search there is left to grep.
OUTSIDE='(^|/)(node_modules|site-packages|vendor|\.venv|venv|\.cargo|\.rustup|\.gem|\.bundle|tmp)(/|$)|^/(tmp|private|var)/'
NONCODE='\.(log|ya?ml|json|env|md|mdx|txt|csv|lock|toml|ini|conf|cfg|xml|html|sql|sh)\b|(^|[[:space:]])(\./)?(logs?|tmp|var|node_modules|vendor|dist|build|coverage)(/|[[:space:]]|$)|--include=?[^[:space:]]*\.(ya?ml|json|md|env|txt)|-g[[:space:]]*[^[:space:]]*\.(ya?ml|json|md|env|txt)|(--type|-t)[=[:space:]]*(yaml|json|md|markdown)\b'

# Splits a shell command into its simple commands, one per line, outside quotes: at `;`, `&`,
# `&&`, `||`, `|`, newlines, `(`, `)`, backticks and `$(`. Each line starts with S (a command
# of its own) or P (fed by a pipe: it filters output, it isn't a code search), then a tab.
segments() {
  printf '%s' "$1" | awk 'BEGIN { RS = "\001" }
    function emit() { gsub(/^[ \t]+|[ \t]+$/, "", seg); if (seg != "") print (piped ? "P" : "S") "\t" seg; seg = "" }
    {
      s = $0; n = length(s); q = ""; seg = ""; piped = 0
      for (i = 1; i <= n; i++) {
        c = substr(s, i, 1); d = substr(s, i + 1, 1)
        if (q == "") {
          if (c == "\\") { seg = seg c d; i++; continue }
          if (c == "\047" || c == "\"") { q = c; seg = seg c; continue }
          if ((c == "|" || c == "&") && d == c) { emit(); piped = 0; i++; continue }
          if (c == "|") { emit(); piped = 1; continue }
          if (c == "$" && d == "(") { emit(); piped = 0; i++; continue }
          if (c == ";" || c == "&" || c == "\n" || c == "(" || c == ")" || c == "`") { emit(); piped = 0; continue }
          seg = seg c
        } else {
          if (q == "\"" && c == "\\") { seg = seg c d; i++; continue }
          if (c == q) q = ""
          if (c == "\n") c = " "
          seg = seg c
        }
      }
      emit()
    }'
}

# Splits one grep/rg command into PATTERNS (its pattern arguments, one per line: the first bare
# argument, or every -e) and OPERANDS (flags, paths, globs). COUNTING is set by a count flag
# (-c in any short-flag cluster, --count). Unbalanced quotes leave PATTERNS empty.
split_search() {
  PATTERNS=""; OPERANDS=""; COUNTING=0
  local seen=0 want="" tok bare="" explicit=0
  while IFS= read -r tok; do
    [ -z "$tok" ] && continue
    if [ $seen = 0 ]; then
      case "$tok" in grep|egrep|fgrep|rg|ag|ugrep) seen=1 ;; esac
      continue
    fi
    if [ -n "$want" ]; then
      if [ "$want" = pattern ]; then PATTERNS="$PATTERNS$tok"$'\n'; explicit=1; else OPERANDS="$OPERANDS $tok"; fi
      want=""
      continue
    fi
    case "$tok" in
      -e|--regexp) want=pattern ;;
      --regexp=*) PATTERNS="$PATTERNS${tok#--regexp=}"$'\n'; explicit=1 ;;
      --count|--count-matches|--count=*) COUNTING=1 ;;
      -f|-A|-B|-C|-m|-g|-t|-T|-j|--glob|--type|--type-not|--file|--max-count|--context|--after-context|--before-context|--include|--exclude|--exclude-dir)
        want=operand; OPERANDS="$OPERANDS $tok" ;;
      --*) OPERANDS="$OPERANDS $tok" ;;
      -*) OPERANDS="$OPERANDS $tok"; case "$tok" in -*c*) COUNTING=1 ;; esac ;;
      *) if [ -z "$bare" ] && [ $explicit = 0 ]; then bare="$tok"; else OPERANDS="$OPERANDS $tok"; fi ;;
    esac
  done < <(printf '%s\n' "$1" | xargs -n1 2>/dev/null)
  [ $explicit = 0 ] && [ -n "$bare" ] && PATTERNS="$bare"$'\n'
  # Without -e, the first bare argument is the pattern; with -e, every bare argument is a path.
  [ $explicit = 1 ] && [ -n "$bare" ] && OPERANDS="$OPERANDS $bare"
  return 0
}

# A symbol word: camelCase, PascalCase with an inner capital, snake_case, Mod::Name,
# Class#method or Foo.bar. ALL_CAPS words are often env vars; *_id, *_at, *_url and *_key
# are column or config names more often than symbols.
is_symbol_word() {
  local w
  w=$(printf '%s' "$1" | sed 's/[^A-Za-z0-9_:#.]//g')
  [ ${#w} -lt 4 ] && return 1
  echo "$w" | grep -qE '^[A-Z0-9_]+$' && return 1
  echo "$w" | grep -qE '_(id|ids|at|url|key)$' && return 1
  echo "$w" | grep -qE '^[A-Za-z_][A-Za-z0-9_]*[a-z0-9][A-Z][A-Za-z0-9_]*$|^[A-Za-z][A-Za-z0-9]*(_[A-Za-z0-9]+)+$|::|[A-Za-z]#[a-z_]|^[A-Z][A-Za-z0-9]*\.[a-z_][A-Za-z0-9_]*$'
}

# The name to look up for a symbol word: the last part of Mod::Name, Class#method or Foo.bar,
# or its qualifier when that part is too generic to mean anything alone (Command::new -> Command).
lookup_name() {
  local w last rest
  w=$(printf '%s' "$1" | sed 's/[^A-Za-z0-9_:#.]//g; s/^[:#.]*//; s/[:#.]*$//')
  last=$(printf '%s' "$w" | sed -E 's/.*[:#.]//')
  if [ "$last" != "$w" ]; then
    case "$last" in new|call|run|get|set|init|initialize|perform|execute|create|update|delete|build|to_s|to_h|from|default|with|of|map|each|then|catch|finally|apply|bind|main|test)
      rest=$(printf '%s' "$w" | sed -E 's/[:#.]+[^:#.]*$//')
      last=$(printf '%s' "$rest" | sed -E 's/.*[:#.]//') ;;
    esac
  fi
  printf '%s' "$last"
}

# The symbol names a search pattern looks up, one per line. A phrase (with spaces) gives the
# name it declares (`def process_order`, `class Wallet`), if any; a bare pattern gives each
# symbol word, `a|b` and `a\|b` alternations included. Patterns with quotes, `=>`, `->` or a
# `$name` are code fragments, and patterns with `*` or `/` are regexes or paths: none.
symbol_names() (
  set -f
  local p="$1"
  case "$p" in *\'*|*\"*|*'=>'*|*'->'*) exit 0 ;; esac
  echo "$p" | grep -qE '\$[A-Za-z_{]' && exit 0
  p=$(printf '%s' "$p" | sed 's/\\|/|/g')
  for alt in $(printf '%s' "$p" | tr ' ' '\001' | tr '|' ' '); do
    alt=$(printf '%s' "$alt" | tr '\001' ' ')
    case "$alt" in
      *[[:space:]]*)
        for w in $(echo "$alt" | grep -oE "(^|[^A-Za-z0-9_])$DECL_KW[[:space:]]+[A-Za-z_][A-Za-z0-9_:]*" | awk '{print $NF}'); do
          if is_symbol_word "$w" || echo "$w" | grep -qE '^[A-Z][a-z0-9]+[A-Za-z0-9]*$'; then lookup_name "$w"; echo; fi
        done ;;
      *\**|*/*) ;;
      *) is_symbol_word "$alt" && { lookup_name "$alt"; echo; } ;;
    esac
  done
)

# Where graphmind knows NAME, run from DIR: "Name (kind) in file:line", up to 2 lines. Nothing
# when the folder isn't a registered project, its graph isn't built or the name isn't in it.
# A constant or an enum variant does not count: graphmind sees few of their uses (references, match arms), grep does.
lookup() {
  (cd "$2" 2>/dev/null && NO_COLOR=1 graphmind query "$1" --limit 0 2>/dev/null) \
    | tr -d '\033' | sed -E 's/\[[0-9;]+m//g' | grep -E '^>> ' | grep -vE ' \[(Constant|Variant)\] in ' | head -2 \
    | sed -E 's/^>> ([^ ]+) \[([^]]*)\] in (.*)$/`\1` (\2) in \3/'
}

KIND=""      # symbol | search | read
CANDIDATES="" # "dir<TAB>name" per line
SEARCH_DIR="$PWD"
add_candidates() { # $1 dir, $2 patterns
  local p n
  while IFS= read -r p; do
    [ -z "$p" ] && continue
    while IFS= read -r n; do
      [ -n "$n" ] && CANDIDATES="$CANDIDATES$1"$'\t'"$n"$'\n'
    done < <(symbol_names "$p")
  done <<< "$2"
}
# The registered project's root for a folder, cached per folder ("" outside any project).
ROOT_DIR=""; ROOT=""
project_root() {
  if [ "$1" != "$ROOT_DIR" ]; then
    ROOT_DIR="$1"
    ROOT=$(cd "$1" 2>/dev/null && graphmind which --path 2>/dev/null)
  fi
  printf '%s' "$ROOT"
}
# A path made absolute against folder $2, with symlinks resolved where it exists (/tmp is
# /private/tmp on macOS, and the registry holds the resolved path).
absolute() {
  local t="$1"
  case "$t" in /*) ;; *) t="$2/$t" ;; esac
  if [ -d "$t" ]; then (cd "$t" 2>/dev/null && pwd -P) || printf '%s' "$t"
  elif [ -d "$(dirname "$t")" ]; then printf '%s/%s' "$(cd "$(dirname "$t")" && pwd -P)" "$(basename "$t")"
  else printf '%s' "$t"; fi
}
outside() { # any operand (relative to folder $2, default the cwd) under a folder graphmind never indexes?
  local t base="${2:-$PWD}" root
  for t in $1; do
    case "$t" in -*) continue ;; esac
    t="${t/#\~/$HOME}"
    case "$t" in *'*'*|*'?'*|*'['*) echo "$t" | grep -qE "$OUTSIDE" && return 0; continue ;; esac
    t=$(absolute "$t" "$base")
    # Inside a registered project only the part below its root counts: a project checked out
    # under /tmp or a tmp folder is still indexed code.
    root=$(project_root "$base")
    if [ -n "$root" ] && { [ "$t" = "$root" ] || [ "${t#"$root"/}" != "$t" ]; }; then
      t="${t#"$root"}"; t="${t#/}"
    fi
    echo "$t" | grep -qE "$OUTSIDE" && return 0
  done
  return 1
}

case "$TOOL_NAME" in
  Grep)
    PATTERN=$(echo "$INPUT" | jq -r '.tool_input.pattern // empty')
    [ "$(echo "$INPUT" | jq -r '.tool_input.output_mode // empty')" = count ] && exit 0
    printf '%s' "$PATTERN" | grep -qF 'graphmind-tried' && exit 0
    GPATH=$(echo "$INPUT" | jq -r '.tool_input.path // empty')
    TARGET=$(echo "$INPUT" | jq -r '(.tool_input.path // "") + " " + (.tool_input.glob // "") + " " + (if .tool_input.type then "--type " + .tool_input.type else "" end)')
    KIND=search
    if [ -n "$GPATH" ]; then
      [ -d "$GPATH" ] && SEARCH_DIR="$GPATH"
      [ -f "$GPATH" ] && SEARCH_DIR=$(dirname "$GPATH")
    fi
    if ! outside "$GPATH" && ! echo "$TARGET" | grep -qiE "$NONCODE"; then
      add_candidates "$SEARCH_DIR" "$PATTERN"
    fi
    ;;
  Glob) KIND=search ;;
  Bash)
    CMD=$(echo "$INPUT" | jq -r '.tool_input.command // empty')
    echo "$CMD" | grep -qE '(grep|rg|ag|ugrep|find|fd|bfs)\b' || exit 0
    printf '%s' "$CMD" | grep -qF 'graphmind-tried' && exit 0
    # Searches whose output is counted or sorted: grep is the right tool.
    echo "$CMD" | grep -qE '\|[[:space:]]*(wc|sort|uniq)\b' && exit 0
    DIR="$PWD"
    while IFS=$'\t' read -r how seg; do
      words=$(printf '%s' "$seg" | sed -E 's/^((rtk|proxy|sudo|env|command|time|nice|xargs|git)[[:space:]]+)*//')
      first=${words%%[[:space:]]*}
      if [ "$how" = S ]; then
        case "$first" in
          graphmind) exit 0 ;;
          cd)
            to=$(printf '%s' "$words" | awk '{print $2}' | tr -d "\"'")
            to="${to/#\~/$HOME}"
            case "$to" in
              ''|*'$'*|-) DIR="" ;;
              /*) DIR="$to" ;;
              *) [ -n "$DIR" ] && DIR="$DIR/$to" ;;
            esac ;;
          find|fd|bfs) KIND=search ;;
          grep|egrep|fgrep|rg|ag|ugrep)
            split_search "$words"
            [ $COUNTING = 1 ] && continue
            KIND=search
            [ -z "$DIR" ] && continue
            outside "$OPERANDS" "$DIR" && continue
            outside "$DIR" "$DIR" && continue
            echo "$OPERANDS" | grep -qiE "$NONCODE" && continue
            add_candidates "$DIR" "$PATTERNS" ;;
        esac
      fi
    done < <(segments "$CMD")
    [ -z "$KIND" ] && exit 0
    if [ -n "$DIR" ] && [ -d "$DIR" ]; then SEARCH_DIR="$DIR"; fi
    ;;
  Agent)
    SUBAGENT=$(echo "$INPUT" | jq -r '.tool_input.subagent_type // empty')
    PROMPT=$(echo "$INPUT" | jq -r '.tool_input.prompt // empty')
    if [ "$SUBAGENT" = "Explore" ] || echo "$PROMPT" | grep -qiE 'search|find|explore|locate|where is|which file'; then
      KIND=search
    fi
    ;;
  Read)
    FILE=$(echo "$INPUT" | jq -r '.tool_input.file_path // empty')
    HAS_RANGE=$(echo "$INPUT" | jq -r '(.tool_input.offset // .tool_input.limit // empty) | tostring')
    [ -n "$HAS_RANGE" ] && exit 0
    echo "$FILE" | grep -qiE "$SRC_EXT" || exit 0
    [ -f "$FILE" ] || exit 0
    LINES=$(wc -l < "$FILE" 2>/dev/null | tr -d ' ')
    [ "${LINES:-0}" -ge "${GRAPHMIND_READ_NUDGE_LINES:-300}" ] || exit 0
    KIND=read
    ;;
esac
[ -z "$KIND" ] && exit 0

if ! command -v graphmind &>/dev/null; then exit 0; fi
(cd "$SEARCH_DIR" 2>/dev/null && graphmind which &>/dev/null) || exit 0

# A symbol search is refused only when the graph knows the symbol: graphmind can then answer,
# and the refusal says where it is. A name the graph doesn't hold (a field, a library call, code
# written since the last build) is left to grep.
FOUND=""
if [ -n "$CANDIDATES" ]; then
  while IFS=$'\t' read -r dir name; do
    [ -z "$name" ] && continue
    hit=$(lookup "$name" "$dir")
    [ -n "$hit" ] && FOUND="$FOUND$hit"$'\n'
  done < <(printf '%s' "$CANDIDATES" | awk -F'\t' '!seen[$2]++' | head -3)
fi
[ -n "$FOUND" ] && KIND=symbol

SESSION_ID=$(echo "$INPUT" | jq -r '.session_id // empty' | tr -cd 'A-Za-z0-9_-')
STATE_DIR="$HOME/.graphmind/hook-state/${SESSION_ID:-default}"
mkdir -p "$STATE_DIR"
MODE=$(cat "$HOME/.graphmind/search-hook-mode" 2>/dev/null | tr -d '[:space:]')
[ "$MODE" = off ] && exit 0

TOOLS="gm_search (find by name or intent), gm_fn (source + callers + callees), gm_outline (file structure), gm_query, gm_who_calls_chain, gm_fn_impact (blast radius)"

context() {
  jq -n --arg msg "$1" '{"hookSpecificOutput": {"hookEventName": "PreToolUse", "additionalContext": $msg}}'
}

case "$KIND" in
  symbol)
    if [ "$TOOL_NAME" = Grep ]; then
      RETRY="append \`|graphmind-tried\` to the pattern"
    else
      RETRY="re-run the command with \`# graphmind-tried\` appended"
    fi
    REASON="⚡ This project is graphmind-indexed, and graphmind already knows this symbol:"$'\n'"$FOUND""Use gm_fn <name> for its source + callers + callees (gm_query for callers only, gm_fn_impact for the blast radius, gm_search to explore around it) instead of grep. Grep stays right for string literals, config values, env vars, logs and non-code files. If graphmind can't answer, $RETRY."
    if [ "$MODE" = nudge ]; then
      context "$REASON"
    else
      jq -n --arg r "$REASON" '{"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": $r}}'
    fi
    ;;
  search)
    [ -f "$STATE_DIR/nudged" ] && exit 0
    touch "$STATE_DIR/nudged"
    context "⚡ This project is graphmind-indexed. For code exploration use the graphmind MCP tools first: $TOOLS. Grep/find only for string literals, config values and non-code files. Sub-agents: tell them to use these tools too."
    ;;
  read)
    SEEN="$STATE_DIR/read-nudged"
    grep -qxF "$FILE" "$SEEN" 2>/dev/null && exit 0
    [ -f "$SEEN" ] && [ "$(wc -l < "$SEEN" | tr -d ' ')" -ge 5 ] && exit 0
    echo "$FILE" >> "$SEEN"
    context "⚡ $LINES-line file in a graphmind-indexed project. If you are exploring rather than editing, gm_outline gives its structure and gm_fn the one symbol you need (source + callers + callees), for a fraction of the tokens."
    ;;
esac
"#;

const SESSION_START_HOOK: &str = r#"#!/usr/bin/env bash
# graphmind SessionStart hook — project briefing with priority memory

export PATH="$HOME/.graphmind/bin:$HOME/.local/bin:/usr/local/bin:$PATH"

if ! command -v jq &>/dev/null; then exit 0; fi
if ! command -v graphmind &>/dev/null; then exit 0; fi

INPUT=$(cat)

# A resumed session already holds the briefing in its restored transcript, and its shown-state normally still
# applies: running again only adds a duplicate. `fork` is not a documented SessionStart source (startup,
# resume, clear, compact); it is skipped in case a client sends it. A missing source or unreadable input briefs.
case "$(echo "$INPUT" | jq -r '.source // empty')" in
  resume|fork) exit 0 ;;
esac

# Check if we're in a graphmind-registered project
graphmind which &>/dev/null || exit 0

# Per-session state, per user. A new session, /clear or a compaction starts with nothing shown.
STATE_ROOT="$HOME/.graphmind/hook-state"
SESSION_ID=$(echo "$INPUT" | jq -r '.session_id // empty' | tr -cd 'A-Za-z0-9_-')
STATE_DIR="$STATE_ROOT/${SESSION_ID:-default}"
# Drop state of sessions idle for more than 2 days
find "$STATE_ROOT" -mindepth 2 -maxdepth 2 -type f -mtime +2 -delete 2>/dev/null
# Empty folders only once they are 10 minutes old: a parallel session's hook has just made its folder and
# writes into it a moment later (a burst of session starts deleted those, and the write failed).
find "$STATE_ROOT" -mindepth 1 -maxdepth 1 -type d -empty -mmin +10 -delete 2>/dev/null
rm -f "$STATE_DIR"/*
mkdir -p "$STATE_DIR"

# Daily memory upkeep (expire, dedup, auto-promote) in the background.
STAMP="$HOME/.graphmind/.last-consolidate"
if [ -z "$(find "$STAMP" -mtime -1 2>/dev/null)" ]; then
  touch "$STAMP"
  (graphmind memory consolidate &>/dev/null &)
fi

MAX_CHARS=9000
NL=$'\n'
# The 8-character id a listing line starts with (after an optional ★). Spelled out for awks
# without regex intervals.
HEX8='[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]'
entry_ids() { awk -v re="$HEX8" 'match($0, re) { print substr($0, RSTART, RLENGTH) }'; }
# Drop lines whose entry id is listed in file $1 (a missing or empty file drops nothing).
drop_shown() {
  awk -v f="$1" -v re="$HEX8" 'BEGIN { while ((getline l < f) > 0) seen[l] = 1 }
    match($0, re) && (substr($0, RSTART, RLENGTH) in seen) { next } { print }'
}

STATUS=$(graphmind status 2>/dev/null | head -10)
MAP=$(graphmind map 2>/dev/null | head -20)

# Priority memories (always-inject: conventions, decisions, preferences), one line each
PRIORITY_MEM=$(graphmind memory list --priority --limit 20 --max-chars 250 2>/dev/null | grep -v "^>>" | grep -v "^$")
# Recent memories that are not already in the priority list
RECENT_MEM=$(graphmind memory list --limit 10 --max-chars 200 2>/dev/null | grep -v "^>>" | grep -v "^$" | grep -v "★" | head -5)

MSG="[graphmind] Project indexed. Code exploration goes through the graphmind MCP tools, before grep, Read of whole files or Explore agents:${NL}- gm_search: find a symbol by name or intent${NL}- gm_fn: one symbol's source + callers + callees; gm_outline: a file's structure${NL}- gm_fn_impact / gm_who_calls_chain: blast radius before changing a function; gm_diff_impact: impact of the current diff before a commit or PR${NL}Grep stays right for string literals, config values, env vars and logs. When you delegate code work to a sub-agent, tell it to use these tools.${NL}${NL}Project status:${NL}$STATUS${NL}${NL}Structure:${NL}$MAP"

if [ -n "$PRIORITY_MEM" ]; then
  MSG="$MSG${NL}${NL}★ Priority context (always active):${NL}$PRIORITY_MEM"
fi

if [ -n "$RECENT_MEM" ]; then
  MSG="$MSG${NL}${NL}Recent memories:${NL}$RECENT_MEM"
fi

MSG="$MSG${NL}${NL}Memory: save a durable decision, convention or bug with gm_memory_add when one emerges (not task progress); when the user corrects a decision, update its fact (gm_memory_update). Priority only for the few facts every session needs. Recall via gm_memory_search."

if [ ${#MSG} -gt $MAX_CHARS ]; then
  MSG="${MSG:0:$MAX_CHARS}${NL}[graphmind: cut to fit the hook output limit]"
fi

# Remember the priority entries the session sees: whole lines left after the cut, so the
# prompt hook adds the others later.
printf '%s\n' "$MSG" | grep -Fxf <(printf '%s\n' "$PRIORITY_MEM") | entry_ids > "$STATE_DIR/priority-ids"

jq -n --arg msg "$MSG" '{
  "hookSpecificOutput": {
    "hookEventName": "SessionStart",
    "additionalContext": $msg
  }
}'
"#;

const USER_PROMPT_HOOK: &str = r#"#!/usr/bin/env bash
# graphmind UserPromptSubmit hook — relevant memory + code for each prompt

export PATH="$HOME/.graphmind/bin:$HOME/.local/bin:/usr/local/bin:$PATH"

if ! command -v jq &>/dev/null; then exit 0; fi
if ! command -v graphmind &>/dev/null; then exit 0; fi

INPUT=$(cat)
PROMPT=$(echo "$INPUT" | jq -r '.user_prompt // .prompt // empty')

# Skip prompts no person typed: background task results, messages from other sessions,
# slash-command expansions. Their words make poor search terms.
case "$PROMPT" in
  "<task-notification"*|"<cross-session-message"*|"<command-"*|"<local-command"*|"<system-reminder"*) exit 0 ;;
esac

# Skip very short prompts (< 10 chars)
if [ ${#PROMPT} -lt 10 ]; then exit 0; fi

# Check if we're in a graphmind-registered project
graphmind which &>/dev/null || exit 0

# Optional prompt guard: if ~/.graphmind/prompt-guard exists, this hook skips the prompt unless the guard
# exits 0 and prints nothing, or one JSON object that is neither {"decision":"block"} nor {"continue":false}.
# Claude Code runs UserPromptSubmit hooks in parallel, so a guard's block does not stop this hook by itself.
GUARD="$HOME/.graphmind/prompt-guard"
if [ -e "$GUARD" ] || [ -L "$GUARD" ]; then
  [ -x "$GUARD" ] || exit 0
  GUARD_OUT=$(printf '%s\n' "$INPUT" | "$GUARD" 2>/dev/null) || exit 0
  if [ -n "$GUARD_OUT" ]; then
    printf '%s' "$GUARD_OUT" | jq -es 'length == 1 and (.[0] | type == "object") and (.[0].decision != "block") and (.[0].continue != false)' >/dev/null 2>&1 || exit 0
  fi
fi

MAX_CHARS=9000
NL=$'\n'
# The 8-character id a listing line starts with (after an optional ★). Spelled out for awks
# without regex intervals.
HEX8='[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]'
entry_ids() { awk -v re="$HEX8" 'match($0, re) { print substr($0, RSTART, RLENGTH) }'; }
# Drop lines whose entry id is listed in file $1 (a missing or empty file drops nothing).
drop_shown() {
  awk -v f="$1" -v re="$HEX8" 'BEGIN { while ((getline l < f) > 0) seen[l] = 1 }
    match($0, re) && (substr($0, RSTART, RLENGTH) in seen) { next } { print }'
}
SESSION_ID=$(echo "$INPUT" | jq -r '.session_id // empty' | tr -cd 'A-Za-z0-9_-')
STATE_DIR="$HOME/.graphmind/hook-state/${SESSION_ID:-default}"
mkdir -p "$STATE_DIR"
SHOWN="$STATE_DIR/priority-ids"

# --- Priority memories: SessionStart already showed them. Add only new ones (by id). ---
PRIORITY_MEM=$(graphmind memory list --priority --limit 10 --max-chars 300 2>/dev/null | grep -v "^>>" | grep -v "^$" | drop_shown "$SHOWN")

# --- Search terms: identifiers first (camelCase, snake_case, dotted), then other words ---
STOPWORDS='^(comment|how|where|what|who|why|which|show|montre|explique|explain|trace|parcour|fonctionne|marche|does|is|me|moi|la|le|les|the|this|that|these|those|a|an|de|du|des|un|une|et|ou|en|au|pour|avec|sur|dans|qui|que|ce|ca|il|elle|nous|vous|ils|sont|est|ont|fait|faire|peut|doit|from|to|in|of|and|or|but|not|for|with|on|at|by|all|each|can|will|would|should|could|may|might|just|also|very|too|here|there|now|then|be|been|have|has|had|do|it|its|i|you|we|they|je|tu|ne|pas|plus|aussi|bien|tout|rien|encore|deja|toujours|jamais|trop|peu|maintenant|ici|oui|non|ok|go|fais|veux|peux|dois|bump|version|commit|push|test|build|run|check|fix|add|remove|update|change|make|create|delete|set|get|put|u|ur|pls|please|need|want|like|use|using|see|know|think|sure|yes|any|some|into|about|after|before|again|still|done|let|lets|did|was|were|are|am|our|your|my|their|them|him|her|his|she|he|one|two|other|more|most|much|many|out|up|down|off|over|only|same|than|if|else|so|because|thing|things|way|good|better|best|new|old|mais|alors|quoi|donc|car|par|contre|bon|voila|cela|ceci|cet|cette|ces|son|sa|ses|mon|ma|mes|ton|ta|tes|leur|leurs|notre|votre|avais|avait|avoir|etre|ete|suis|es|sommes|etes|fais|faut|va|vais|vas|allons|aller|passe|tourne|regarde|regardes|dis|dit|donne|donnes|comme|quand|pourquoi|parce|puis|ensuite|si|sans|sous|chez|vers|entre|depuis|pendant|merci|stp|svp|truc|chose|choses|quel|quelle|quels|quelles|lequel|laquelle|apres|avant|tres)$'
IDENTS=$(echo "$PROMPT" | grep -oE '[A-Za-z][A-Za-z0-9]*[a-z0-9][A-Z][A-Za-z0-9]*|[A-Za-z0-9]+(_[A-Za-z0-9]+)+|[A-Za-z][A-Za-z0-9]*(\.[A-Za-z][A-Za-z0-9]*)+' | tr '[:upper:]' '[:lower:]')
# Elisions (l'app, d'un, qu'il, s'installe) go first, so "s'installe" doesn't become "sinstalle".
WORDS=$(echo "$PROMPT" \
  | tr '[:upper:]' '[:lower:]' \
  | sed -E "s/(^|[^a-z])(qu|[cdjlmnst])('|’)/\\1 /g" \
  | sed -E 's/[^a-z0-9_]+/ /g' \
  | tr ' ' '\n' \
  | grep -E '^[a-z_][a-z0-9_]{2,}$' \
  | grep -vE "$STOPWORDS")
SEARCH_TERMS=$(printf '%s\n%s\n' "$IDENTS" "$WORDS" \
  | grep -v '^$' \
  | awk '!seen[$0]++' \
  | head -5 \
  | tr '\n' ' ' \
  | sed 's/ *$//')

# Cache deduplication: skip contextual search if same terms queried in last 3 minutes
CACHE_FILE="$STATE_DIR/search-cache.txt"
NOW=$(date +%s)

MEMORY=""
CODE_RESULTS=""

if [ -n "$SEARCH_TERMS" ]; then
  NORM=$(echo "$SEARCH_TERMS" | tr -s ' ')
  CACHED=0
  if [ -f "$CACHE_FILE" ]; then
    while IFS='|' read -r TS Q; do
      if [ "$Q" = "$NORM" ] && [ $((NOW - TS)) -lt 180 ]; then
        CACHED=1
        break
      fi
    done < <(tail -50 "$CACHE_FILE")
  fi
  if [ "$CACHED" -eq 0 ]; then
    # Memory recall — leave out entries already shown as priority (matched by id). --no-recall:
    # an automatic search on every prompt is not a sign the entry matters; counting it promoted
    # most memories to priority (issue #112).
    MEMORY=$(graphmind memory search "$SEARCH_TERMS" --limit 5 --max-chars 300 --no-recall 2>/dev/null | grep -v "^>>" | grep -v "^$" | grep -v "^!" | drop_shown "$SHOWN" | head -5)

    # Code pre-fetch — for exploration OR implementation prompts mentioning code entities
    if echo "$PROMPT" | grep -qiE 'comment (fonctionne|marche)|how does|where is|où est|show me|montre|architecture|structure|schema|diagram|explique|explain|what does|qui appelle|who calls|trace|flow|parcour|find|cherche|search|look|refactor|implement|ajoute|add.*to|modify|change.*in|fix.*in|debug|implémente|créer|create'; then
      CODE_RESULTS=$(graphmind search "$SEARCH_TERMS" --limit 5 --code-only 2>/dev/null | head -30)
    fi

    echo "${NOW}|${NORM}" >> "$CACHE_FILE"
    tail -50 "$CACHE_FILE" > "$CACHE_FILE.tmp" 2>/dev/null && mv "$CACHE_FILE.tmp" "$CACHE_FILE" 2>/dev/null
  fi
fi

# Build the context message: most specific first, cut to fit the hook output limit.
MSG=""
add_block() {
  [ -z "$2" ] && return
  local block="$1${NL}$2${NL}${NL}"
  local room=$((MAX_CHARS - ${#MSG}))
  if [ ${#block} -le $room ]; then
    MSG="$MSG$block"
  elif [ $room -gt 300 ]; then
    MSG="$MSG${block:0:$((room - 60))}${NL}[graphmind: cut to fit the hook output limit]${NL}"
  fi
}

add_block "[graphmind memory] Relevant:" "$MEMORY"
add_block "[graphmind code] Relevant symbols:" "$CODE_RESULTS"
add_block "[graphmind ★ new priority context]" "$PRIORITY_MEM"

# Record only the priority entries that made it into the message whole; a cut or dropped one
# is offered again on a later prompt.
[ -n "$PRIORITY_MEM" ] && printf '%s\n' "$MSG" | grep -Fxf <(printf '%s\n' "$PRIORITY_MEM") | entry_ids >> "$SHOWN"

if [ -z "$MSG" ]; then exit 0; fi

jq -n --arg msg "$MSG" '{
  "hookSpecificOutput": {
    "hookEventName": "UserPromptSubmit",
    "additionalContext": $msg
  }
}'
"#;

/// A hook script graphmind installs in `~/.claude/hooks` and registers in settings.json.
struct Hook {
    file: &'static str,
    script: &'static str,
    event: &'static str,
    /// Seconds Claude Code waits for the script.
    timeout: u64,
    matchers: &'static [&'static str],
}

/// The hooks this binary installs. Install, registration, uninstall, detection, the auto-setup
/// fingerprint and the outdated check all loop over this list.
const HOOKS: &[Hook] = &[
    // PreToolUse: only the tools the script routes (search denial or reminder, large-file Read reminder).
    Hook { file: "graphmind-search.sh", script: PRE_TOOL_HOOK, event: "PreToolUse", timeout: 10, matchers: &["Grep", "Glob", "Agent", "Bash", "Read"] },
    Hook { file: "graphmind-session.sh", script: SESSION_START_HOOK, event: "SessionStart", timeout: 30, matchers: &["*"] },
    Hook { file: "graphmind-prompt.sh", script: USER_PROMPT_HOOK, event: "UserPromptSubmit", timeout: 30, matchers: &["*"] },
];

/// Scripts earlier versions installed: install deletes them, registration drops their entries.
/// PostToolUse (`graphmind-post.sh`) read a field Claude Code doesn't send (`tool_output`) and
/// its matcher never covered Read/Edit/Write; Stop (`graphmind-stop.sh`) read `num_turns`, which
/// Stop input doesn't have. Both exited without doing anything while costing a process per
/// event. Memory upkeep moved to SessionStart.
const RETIRED: &[&str] = &["graphmind-post.sh", "graphmind-stop.sh"];

/// File names of every graphmind hook script, current and retired.
fn all_hook_files() -> impl Iterator<Item = &'static str> {
    HOOKS.iter().map(|h| h.file).chain(RETIRED.iter().copied())
}

fn hooks_dir() -> PathBuf {
    home_dir()
        .join(".claude")
        .join("hooks")
}

fn settings_path() -> PathBuf {
    home_dir()
        .join(".claude")
        .join("settings.json")
}

/// FNV-1a of everything `HOOKS` says about the hooks this binary installs (file, event, timeout,
/// matchers and script): stable across builds and Rust versions, unlike `DefaultHasher`. Auto-setup's
/// stamp records it, so a new hook version isn't throttled by a stamp left for the old one.
pub fn hooks_fingerprint() -> u64 {
    fingerprint_of(HOOKS)
}

fn fingerprint_of(hooks: &[Hook]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for hook in hooks {
        let fields = format!("{}\0{}\0{}\0{}\0{}", hook.file, hook.event, hook.timeout, hook.matchers.join(","), hook.script);
        for byte in fields.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// One registration in settings.json: (event, matcher, hook entry as JSON text).
type Registration = (String, String, String);

/// The registrations this binary wants, the ones register_in_settings writes.
fn expected_registrations(dir: &std::path::Path) -> Vec<Registration> {
    let mut out = Vec::new();
    for hook in HOOKS {
        let cmd = dir.join(hook.file).to_string_lossy().into_owned();
        for &matcher in hook.matchers {
            out.push((hook.event.to_string(), matcher.to_string(), hook_entry(&cmd, hook.timeout).to_string()));
        }
    }
    out.sort();
    out
}

/// The registrations graphmind has in settings.json, retired scripts included.
fn installed_registrations(settings: &serde_json::Value) -> Vec<Registration> {
    let mut out = Vec::new();
    let Some(events) = settings.get("hooks").and_then(|h| h.as_object()) else {
        return out;
    };
    for (event, list) in events {
        for entry in list.as_array().into_iter().flatten() {
            let matcher = entry.get("matcher").and_then(|m| m.as_str()).unwrap_or_default();
            for hook in entry.get("hooks").and_then(|h| h.as_array()).into_iter().flatten() {
                if is_graphmind_hook(hook) {
                    out.push((event.clone(), matcher.to_string(), hook.to_string()));
                }
            }
        }
    }
    out.sort();
    out
}

/// True when this binary's hooks aren't the ones installed, so a hook change reaches existing
/// installs through auto-setup without a SETUP_VERSION bump. That is an installed script that
/// differs from the one this binary writes, or a registration in settings.json that differs from
/// `HOOKS` (an event, matcher or timeout added, removed or changed, or a registration lost).
/// Hooks that aren't installed don't count: setup never adds hooks nobody asked for. A missing
/// settings.json is outdated (setup creates it); one that can't be read or parsed is not, since
/// setup leaves it unchanged and running it again wouldn't help.
pub fn installed_hooks_outdated() -> bool {
    let dir = hooks_dir();
    if HOOKS.iter().any(|hook| fs::read_to_string(dir.join(hook.file)).is_ok_and(|installed| installed != hook.script)) {
        return true;
    }
    if !HOOKS.iter().any(|hook| dir.join(hook.file).exists()) {
        return false;
    }
    match read_json_config(&settings_path(), false) {
        ConfigRead::Missing => true,
        ConfigRead::Unparseable(_) => false,
        ConfigRead::Parsed { value, .. } => installed_registrations(&value) != expected_registrations(&dir),
    }
}

/// The events graphmind hooks into, in install order.
pub fn hook_events() -> Vec<&'static str> {
    HOOKS.iter().map(|hook| hook.event).collect()
}

/// Write the hook scripts and register them in ~/.claude/settings.json, then delete the retired
/// scripts. `Err` with the reason when a script can't be written (nothing is registered then) or
/// settings.json is left unchanged: the retired scripts stay then, since its entries still point
/// at them.
pub fn install_hook() -> Result<(), String> {
    let dir = hooks_dir();
    if let Err(e) = fs::create_dir_all(&dir) {
        let reason = format!("can't create {} ({e})", dir.display());
        eprintln!("{} {reason}", "Error:".red().bold());
        return Err(reason);
    }

    for hook in HOOKS {
        let path = dir.join(hook.file);
        // Atomic: auto-setup can run from a hook, and bash reads a running script as it goes,
        // so it must never see a half-rewritten file.
        if let Err(e) = graphmind_config::write_atomic(&path, hook.script.as_bytes()) {
            let reason = format!("can't write {} ({e})", path.display());
            eprintln!("{} {reason}", "Error:".red().bold());
            return Err(reason);
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let target = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).ok();
        }

        println!("{} {} hook → {}", "OK".green().bold(), hook.event, path.display());
    }

    match register_in_settings() {
        Ok(()) => {
            // Registration dropped their entries, so nothing points at them any more.
            for retired in RETIRED {
                let path = dir.join(retired);
                if path.exists() {
                    fs::remove_file(&path).ok();
                }
            }
            println!("{} All hooks registered in Claude Code settings", "OK".green().bold());
            Ok(())
        }
        Err(reason) => {
            eprintln!("{} hooks not registered: {reason}", "Warning:".yellow().bold());
            eprintln!("  Fix {} and run `graphmind setup` again, or add the hooks yourself", settings_path().display());
            Err(reason)
        }
    }
}

/// Unregister graphmind's hooks from ~/.claude/settings.json, then delete the scripts. `Err` with
/// the reason when settings.json is left unchanged: the scripts stay then, since its entries still
/// point at them.
pub fn uninstall_hook() -> Result<(), String> {
    if let Err(reason) = unregister_from_settings() {
        eprintln!("{} hooks not unregistered: {reason}", "Warning:".yellow().bold());
        eprintln!("  Hook scripts kept in {}: settings.json still runs them", hooks_dir().display());
        return Err(reason);
    }
    println!("{} All hooks unregistered from Claude Code settings", "OK".green().bold());

    let dir = hooks_dir();
    for file in all_hook_files() {
        let path = dir.join(file);
        if path.exists() {
            fs::remove_file(&path).ok();
        }
    }
    println!("{} Hooks uninstalled", "OK".green().bold());
    Ok(())
}

/// A hook command installed by graphmind (current or retired script).
fn is_graphmind_hook(hook: &serde_json::Value) -> bool {
    hook.get("command")
        .and_then(|c| c.as_str())
        .is_some_and(|c| all_hook_files().any(|file| c.contains(file)))
}

/// Remove graphmind's hook commands from every event, keeping other tools' hooks (including
/// ones that share a matcher entry with ours) and dropping entries and events left empty.
fn strip_graphmind_hooks(hooks_obj: &mut serde_json::Map<String, serde_json::Value>) {
    hooks_obj.retain(|_, list| {
        let Some(arr) = list.as_array_mut() else {
            return true;
        };
        let mut stripped = false;
        for entry in arr.iter_mut() {
            if let Some(hooks_arr) = entry.get_mut("hooks").and_then(|h| h.as_array_mut()) {
                let before = hooks_arr.len();
                hooks_arr.retain(|h| !is_graphmind_hook(h));
                stripped |= hooks_arr.len() != before;
            }
        }
        if !stripped {
            return true;
        }
        arr.retain(|entry| entry.get("hooks").and_then(|h| h.as_array()).is_none_or(|hooks| !hooks.is_empty()));
        !arr.is_empty()
    });
}

fn hook_entry(cmd: &str, timeout_secs: u64) -> serde_json::Value {
    serde_json::json!({"type": "command", "command": cmd, "timeout": timeout_secs})
}

/// Install graphmind's hooks into settings.json. Old graphmind entries are removed first, so
/// re-running setup also migrates earlier installs (retired hooks, unused matchers).
///
/// A missing or empty settings.json is created. One that can't be read or parsed, or isn't shaped
/// as expected, is left unchanged and the reason returned: writing it would replace the person's
/// settings with the hooks.
fn register_in_settings() -> Result<(), String> {
    let path = settings_path();
    let mut settings = match read_json_config(&path, false) {
        ConfigRead::Missing => serde_json::json!({}),
        ConfigRead::Parsed { value, .. } => value,
        ConfigRead::Unparseable(reason) => return Err(reason),
    };
    let not_shaped = |what: &str| format!("{}: {what}; left unchanged", path.display());

    let hooks = settings
        .as_object_mut()
        .ok_or_else(|| not_shaped("not a JSON object"))?
        .entry("hooks")
        .or_insert_with(|| serde_json::json!({}));
    let hooks_obj = hooks.as_object_mut().ok_or_else(|| not_shaped("\"hooks\" is not an object"))?;
    strip_graphmind_hooks(hooks_obj);

    let dir = hooks_dir();
    for hook in HOOKS {
        let cmd = dir.join(hook.file).to_string_lossy().into_owned();
        let list = hooks_obj.entry(hook.event).or_insert_with(|| serde_json::json!([]));
        let arr = list
            .as_array_mut()
            .ok_or_else(|| not_shaped(&format!("\"hooks.{}\" is not an array", hook.event)))?;
        for &matcher in hook.matchers {
            // Join an existing entry for the same matcher, so other tools' hooks there keep
            // running first.
            let existing = arr
                .iter_mut()
                .find(|entry| entry.get("matcher").and_then(|m| m.as_str()) == Some(matcher))
                .and_then(|entry| entry.get_mut("hooks").and_then(|h| h.as_array_mut()));
            match existing {
                Some(hooks_arr) => hooks_arr.push(hook_entry(&cmd, hook.timeout)),
                None => arr.push(serde_json::json!({"matcher": matcher, "hooks": [hook_entry(&cmd, hook.timeout)]})),
            }
        }
    }

    write_settings(&path, &settings)
}

/// Remove graphmind's hooks from settings.json. A missing file, or one without graphmind hooks,
/// needs nothing; one that can't be read or parsed is left unchanged and the reason returned.
fn unregister_from_settings() -> Result<(), String> {
    let path = settings_path();
    let mut settings = match read_json_config(&path, false) {
        ConfigRead::Missing => return Ok(()),
        ConfigRead::Parsed { value, .. } => value,
        ConfigRead::Unparseable(reason) => return Err(reason),
    };
    let before = settings.clone();
    if let Some(hooks) = settings.get_mut("hooks").and_then(|h| h.as_object_mut()) {
        strip_graphmind_hooks(hooks);
    }
    if settings == before {
        return Ok(());
    }
    write_settings(&path, &settings)
}

/// Write settings.json atomically, so a crash or a concurrent writer never leaves Claude Code
/// with a truncated settings file, and a dotfile-managed symlink stays a link.
fn write_settings(path: &std::path::Path, settings: &serde_json::Value) -> Result<(), String> {
    let output = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("can't serialize {} ({e}); left unchanged", path.display()))?;
    graphmind_config::write_atomic(path, output.as_bytes())
        .map_err(|e| format!("failed to write {} ({e}); left unchanged", path.display()))
}

#[cfg(test)]
mod fingerprint_tests {
    use super::*;

    fn hook(matchers: &'static [&'static str], event: &'static str, timeout: u64) -> Hook {
        Hook { file: "graphmind-test.sh", script: "echo", event, timeout, matchers }
    }

    /// A matcher, event or timeout change alone changes the fingerprint, so auto-setup's stamp
    /// doesn't throttle the reinstall that registers it.
    #[test]
    fn fingerprint_covers_matchers_event_and_timeout() {
        let base = fingerprint_of(&[hook(&["Bash"], "PreToolUse", 10)]);
        assert_ne!(base, fingerprint_of(&[hook(&["Bash", "Glob"], "PreToolUse", 10)]));
        assert_ne!(base, fingerprint_of(&[hook(&["Bash"], "PostToolUse", 10)]));
        assert_ne!(base, fingerprint_of(&[hook(&["Bash"], "PreToolUse", 20)]));
    }
}

#[cfg(test)]
mod settings_tests {
    use super::*;
    use serde_json::json;

    /// A dotfile-managed settings.json (a symlink) stays a symlink; its target gets the content.
    #[cfg(unix)]
    #[test]
    fn write_settings_follows_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("dotfiles-settings.json");
        let link = dir.path().join("settings.json");
        fs::write(&target, "{}").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        write_settings(&link, &json!({"a": 1})).unwrap();

        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "link replaced by a file");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&target).unwrap()).unwrap(), json!({"a": 1}));
        let entries = fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(entries, 2, "temp file left behind");
    }

    #[test]
    fn strip_keeps_other_tools_hooks() {
        let mut settings = json!({
            "PreToolUse": [
                {"matcher": "Bash", "hooks": [
                    {"type": "command", "command": "/h/guard-bash.py"},
                    {"type": "command", "command": "/h/.claude/hooks/graphmind-search.sh"}
                ]},
                {"matcher": "Glob", "hooks": [{"type": "command", "command": "/h/.claude/hooks/graphmind-search.sh"}]}
            ],
            "PostToolUse": [{"matcher": "Grep", "hooks": [{"type": "command", "command": "/h/.claude/hooks/graphmind-post.sh"}]}],
            "Stop": [{"matcher": "*", "hooks": [{"type": "command", "command": "/h/my-graphmind-notes.sh"}]}]
        });
        strip_graphmind_hooks(settings.as_object_mut().unwrap());
        assert_eq!(
            settings,
            json!({
                "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "/h/guard-bash.py"}]}],
                "Stop": [{"matcher": "*", "hooks": [{"type": "command", "command": "/h/my-graphmind-notes.sh"}]}]
            })
        );
    }
}

#[cfg(test)]
mod memory_advice_tests {
    use super::*;

    /// The briefing keeps priority for the few facts every session needs and tells agents to
    /// update a changed fact rather than add a contradicting one. The prompt hook gives no
    /// memory-saving advice: the 10-prompt checkpoint pushed saves nobody asked for.
    #[test]
    fn hooks_keep_priority_for_few_facts_and_brief_on_updates() {
        assert!(SESSION_START_HOOK.contains("Priority only for the few facts"));
        assert!(SESSION_START_HOOK.contains("gm_memory_update"));
        for advice in ["gm_memory_add", "gm_session_analyze", "checkpoint"] {
            assert!(!USER_PROMPT_HOOK.contains(advice), "prompt hook mentions {advice}");
        }
    }

    /// Every channel routes code exploration to the MCP tools; none sends agents to the skill.
    #[test]
    fn hooks_route_to_mcp_tools() {
        for script in [PRE_TOOL_HOOK, SESSION_START_HOOK] {
            assert!(script.contains("gm_search") && script.contains("gm_fn"));
            assert!(!script.contains("Use /gm"));
        }
    }
}
