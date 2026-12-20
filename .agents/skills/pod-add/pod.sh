#!/bin/sh
# Zero-copy multi-repo pod helper for the pod-add skill.
# Inside an agent-kit workspace (.agent-workspace/ exists here or above),
# delegates directly to workspace.sh. Inside a standalone git repo, stores
# linked sibling repos in $(git rev-parse --git-common-dir)/agent-kit/pod-repos
# (never committed) and syncs .claude/settings.local.json additionalDirectories.
#
# Usage:
#   sh .agents/skills/pod-add/pod.sh add <path>... [--as <alias>]
#   sh .agents/skills/pod-add/pod.sh drop <alias|path>
#   sh .agents/skills/pod-add/pod.sh list [--paths]
#   sh .agents/skills/pod-add/pod.sh open [--dry-run] <claude|codex|agy|cursor> [-- <args>...]

set -u
TAB=$(printf '\t')
ORIG=$(pwd -P)

die() { echo "pod-add: $1"; [ -n "${2:-}" ] && echo "  fix: $2"; exit 1; }

find_ws_root() {
  d=$(pwd -P)
  while :; do
    [ -f "$d/.agent-workspace/kit/workspace.sh" ] && { echo "$d"; return 0; }
    [ "$d" = / ] || [ "$d" = . ] || [ -z "$d" ] && return 1
    d=$(dirname "$d")
  done
}

python_cmd() {
  for python in python3 python py; do
    if command -v "$python" >/dev/null 2>&1 &&
       "$python" -c 'import sys; sys.exit(sys.version_info < (3, 9))' 2>/dev/null; then
      echo "$python"; return 0
    fi
  done
  return 1
}

cmd=${1:-list}; [ $# -gt 0 ] && shift

# Delegate to workspace.sh when inside a multi-repo workspace.
if ws=$(find_ws_root); then
  case "$cmd" in
    add) exec sh "$ws/.agent-workspace/kit/workspace.sh" add --link "$@" ;;
    drop|remove) exec sh "$ws/.agent-workspace/kit/workspace.sh" drop "$@" ;;
    list) exec sh "$ws/.agent-workspace/kit/workspace.sh" repos --paths ;;
    open) exec sh "$ws/.agent-workspace/kit/workspace.sh" open "$@" ;;
    *) die "unknown subcommand $cmd" "use add, drop, list or open" ;;
  esac
fi

# Standalone single-repo pod mode.
REPO_ROOT=$(git rev-parse --show-toplevel 2>/dev/null) ||
  die "not inside a git repository or an agent-kit workspace" \
      "cd into a repo, or run: sh <agent_dev_kit>/templates/workspace/workspace.sh init"
cd "$REPO_ROOT" || exit 1
COMMON_GIT=$(cd "$(git rev-parse --git-common-dir)" && pwd -P)
POD_FILE="$COMMON_GIT/agent-kit/pod-repos"

rel_or_abs() {
  here=$(pwd -P); target=$1
  [ "$target" = "$here" ] && die "this repo is already the active root"
  p1=$(dirname "$here")
  if [ "$p1" != / ]; then
    case "$target" in "$p1"/*) printf '../%s\n' "${target#"$p1"/}"; return ;; esac
    p2=$(dirname "$p1")
    if [ "$p2" != / ]; then
      case "$target" in "$p2"/*) printf '../../%s\n' "${target#"$p2"/}"; return ;; esac
    fi
  fi
  printf '%s\n' "$target"
}

read_pod() {  # <alias> TAB <path>
  [ -f "$POD_FILE" ] || return 0
  tr -d '\r' < "$POD_FILE" | awk -F'=' 'NF >= 2 && $1 != "" { print $1 "\t" substr($0, length($1) + 2) }'
}

read_first_of() {
  p=$1
  if [ -f "$p/.agents/kit/VERSION" ]; then
    maps=$(tr -d '\r' < "$p/.agents/agent-kit.conf" 2>/dev/null | sed -n 's/^MAPS="\{0,1\}\([^"]*\)"\{0,1\}[[:space:]]*$/\1/p' | tail -1)
    suf=$(tr -d '\r' < "$p/.agents/agent-kit.conf" 2>/dev/null | sed -n 's/^DOC_SUFFIX="\{0,1\}\([^"]*\)"\{0,1\}[[:space:]]*$/\1/p' | tail -1)
    [ "$maps" = beside ] && [ -f "$p/AGENTS${suf:-.agentk.md}" ] && { echo "$p/AGENTS${suf:-.agentk.md}"; return; }
  fi
  for f in AGENTS.md CLAUDE.md README.md; do [ -f "$p/$f" ] && { echo "$p/$f"; return; }; done
  echo "-"
}

sync_repo_claude() {
  entries=$(read_pod | while IFS="$TAB" read -r alias path; do
    [ -d "$path" ] && git -C "$path" rev-parse --git-dir >/dev/null 2>&1 || continue
    real=$(cd "$path" && pwd -P)
    printf '%s\t%s\t%s\n' "$alias" "$path" "$real"
  done)
  if [ -z "$entries" ] && [ ! -f .claude/settings.local.json ]; then return 0; fi
  python=$(python_cmd || true)
  if [ -n "$python" ]; then
    printf '%s\n' "$entries" | "$python" -c '
import json, pathlib, sys
rows = [line.rstrip("\r\n").split("\t") for line in sys.stdin if line.strip()]
real_dirs = [r[2] for r in rows if len(r) >= 3]
claude_local = pathlib.Path(".claude/settings.local.json")
if real_dirs or claude_local.exists():
    claude_local.parent.mkdir(parents=True, exist_ok=True)
    try:
        data = json.loads(claude_local.read_text()) if claude_local.exists() else {}
    except Exception:
        data = {}
    perms = data.setdefault("permissions", {})
    perms["additionalDirectories"] = real_dirs
    claude_local.write_text(json.dumps(data, indent=2) + "\n")
'
    return 0
  fi
  mkdir -p .claude
  printf '%s\n' "$entries" | awk -F'\t' '
    BEGIN { print "{\n  \"permissions\": {\n    \"additionalDirectories\": [" }
    NF >= 3 { items[++n] = $3 }
    END {
      for (i = 1; i <= n; i++) printf "      \"%s\"%s\n", items[i], (i < n ? "," : "")
      print "    ]\n  }\n}"
    }' > .claude/settings.local.json
}

case "$cmd" in
  add)
    as=""; sources=""
    while [ $# -gt 0 ]; do
      case "$1" in
        --as) [ $# -ge 2 ] || die "--as needs a name"; as=$2; shift 2 ;;
        *) sources="$sources
$1"; shift ;;
      esac
    done
    sources=$(printf '%s\n' "$sources" | sed '/^$/d')
    [ -n "$sources" ] || die "add needs at least one local git repo path" "pod.sh add ../frontend ../ai-backend"
    count=$(printf '%s\n' "$sources" | wc -l | tr -d ' ')
    [ -n "$as" ] && [ "$count" -gt 1 ] && die "--as can only name one repo at a time"
    mkdir -p "$COMMON_GIT/agent-kit"
    while IFS= read -r raw; do
      [ -n "$raw" ] || continue
      cand=$raw
      [ -d "$cand" ] || cand="$ORIG/$raw"
      [ -d "$cand" ] && git -C "$cand" rev-parse --git-dir >/dev/null 2>&1 ||
        die "$raw is not a local git repository"
      abs_target=$(cd "$cand" && cd "$(git rev-parse --show-toplevel)" && pwd -P)
      alias=${as:-$(basename "$abs_target")}
      stored=$(rel_or_abs "$abs_target")
      { read_pod | awk -F'\t' -v a="$alias" '$1 != a { print $1 "=" $2 }'
        printf '%s=%s\n' "$alias" "$stored"; } > "$POD_FILE.tmp" && mv "$POD_FILE.tmp" "$POD_FILE"
      echo "pod-add: linked $alias -> $stored (read first: $(read_first_of "$stored"))"
    done <<EOF
$sources
EOF
    sync_repo_claude
    ;;
  drop|remove)
    [ -n "${1:-}" ] || die "drop needs an alias or path" "pod.sh drop <repo>"
    want=${1%/}
    [ -f "$POD_FILE" ] || die "no pod repos linked in this repo"
    if ! read_pod | awk -F'\t' -v w="$want" '$1 == w || $2 == w { found = 1 } END { exit !found }'; then
      die "$want is not linked in this pod" "sh .agents/skills/pod-add/pod.sh list"
    fi
    read_pod | awk -F'\t' -v w="$want" '$1 != w && $2 != w { print $1 "=" $2 }' > "$POD_FILE.tmp" &&
      mv "$POD_FILE.tmp" "$POD_FILE"
    [ -s "$POD_FILE" ] || rm -f "$POD_FILE"
    sync_repo_claude
    echo "pod-drop: unlinked $want (repo files on disk untouched)"
    ;;
  list)
    self_name=$(basename "$(pwd -P)")
    printf '%s\t.\t%s\n' "$self_name" "$(read_first_of .)"
    read_pod | while IFS="$TAB" read -r alias path; do
      printf '%s\t%s\t%s\n' "$alias" "$path" "$(read_first_of "$path")"
    done
    ;;
  open)
    dry_run=0
    if [ "${1:-}" = --dry-run ]; then dry_run=1; shift; fi
    agent=${1:-claude}; [ $# -gt 0 ] && shift
    [ "${1:-}" = -- ] && shift
    sync_repo_claude
    real_dirs=$(read_pod | while IFS="$TAB" read -r _ path; do
      [ -d "$path" ] && git -C "$path" rev-parse --git-dir >/dev/null 2>&1 && (cd "$path" && pwd -P)
    done)
    case "$agent" in
      claude|codex|agy)
        extra="$*"
        set -- "$agent"
        while IFS= read -r d; do
          [ -n "$d" ] && set -- "$@" --add-dir "$d"
        done <<EOF
$real_dirs
EOF
        # shellcheck disable=SC2086
        [ -n "$extra" ] && set -- "$@" $extra ;;
      cursor|code)
        ws_file="$COMMON_GIT/agent-kit/pod.code-workspace"
        here=$(pwd -P)
        {
          printf '{\n  "folders": [\n    { "name": "%s", "path": "%s" }' "$(basename "$here")" "$here"
          read_pod | while IFS="$TAB" read -r alias path; do
            [ -d "$path" ] && printf ',\n    { "name": "%s", "path": "%s" }' "$alias" "$(cd "$path" && pwd -P)"
          done
          printf '\n  ]\n}\n'
        } > "$ws_file"
        set -- "$agent" "$ws_file" "$@" ;;
      *) die "unknown agent $agent" "use claude, codex, agy, cursor or code" ;;
    esac
    if [ "$dry_run" = 1 ]; then printf '%s\n' "$*"; exit 0; fi
    exec "$@"
    ;;
  *)
    die "unknown subcommand $cmd" "use add, drop, list or open" ;;
esac
