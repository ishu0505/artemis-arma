# Shared helpers for the kit's scripts. Source it from the repo root:
#   . ./.agents/kit/lib.sh && load_conf
# Installed by agent_dev_kit; do not edit here.

# load_conf [file]: read the KEY="value" lines of the config (default
# .agents/agent-kit.conf) into shell variables. The file is read as text,
# never run as shell code, so a value with $ or ` stays exactly as written.
# Tolerates CRLF line endings. A missing file changes nothing.
load_conf() {
  _conf_file=${1:-.agents/agent-kit.conf}
  [ -f "$_conf_file" ] || return 0
  _conf_lines=$(tr -d '\r' < "$_conf_file" |
    sed -n 's/^[[:space:]]*\([A-Z_][A-Z0-9_]*\)="\{0,1\}\([^"]*\)"\{0,1\}[[:space:]]*$/\1=\2/p')
  while IFS= read -r _conf_line; do
    [ -n "$_conf_line" ] || continue
    _conf_key=${_conf_line%%=*}
    _conf_value=${_conf_line#*=}
    eval "$_conf_key=\$_conf_value"  # the key is [A-Z_0-9]; the value is assigned, not run
  done <<EOF
$_conf_lines
EOF
}

# is_code <path>: a code file (CODE_EXTENSIONS) outside skipped folders.
# A folder is skipped when its name starts with . or _, is in SKIP_DIRS, or
# is LEARNING_DIR. Only folders are tested this way: __init__.py and
# _app.tsx are code. A file name that starts with a dot is not.
is_code() {
  case "$1" in */*) _code_rest=${1%/*} ;; *) _code_rest="" ;; esac
  while [ -n "$_code_rest" ]; do
    _code_part=${_code_rest%%/*}
    case "$_code_part" in .*|_*) return 1 ;; esac
    [ "$_code_part" = "${LEARNING_DIR:-}" ] && return 1
    for _code_skip in ${SKIP_DIRS:-}; do [ "$_code_part" = "$_code_skip" ] && return 1; done
    case "$_code_rest" in */*) _code_rest=${_code_rest#*/} ;; *) _code_rest="" ;; esac
  done
  _code_name=${1##*/}
  case "$_code_name" in .*) return 1 ;; esac
  _code_ext=${_code_name##*.}
  [ "$_code_ext" != "$_code_name" ] || return 1
  case " ${CODE_EXTENSIONS:-} " in *" $_code_ext "*) return 0 ;; esac
  return 1
}

# The team's own agent files: in a team repo (MAPS="beside") the kit never
# edits them. pre-edit.sh refuses agent edits to them; docs_reminder.py
# keeps the same list in TEAM_NAMES.
TEAM_FILES="AGENTS.md CLAUDE.md GEMINI.md"

# base_branch [repo_dir]: the repo's reference branch.
# Uses BASE_BRANCH from agent-kit.conf when set, else origin/HEAD, else
# main or master (whichever exists), else the current branch.
base_branch() {
  _bb_dir=${1:-.}
  _bb_val=""
  if [ "$_bb_dir" = "." ] && [ -n "${BASE_BRANCH:-}" ]; then
    _bb_val=$BASE_BRANCH
  elif [ -f "$_bb_dir/.agents/agent-kit.conf" ]; then
    _bb_val=$(tr -d '\r' < "$_bb_dir/.agents/agent-kit.conf" |
      sed -n 's/^[[:space:]]*BASE_BRANCH="\{0,1\}\([^"]*\)"\{0,1\}[[:space:]]*$/\1/p' | tail -1)
  fi
  if [ -n "$_bb_val" ]; then
    printf '%s\n' "$_bb_val"
    return 0
  fi
  _bb_ref=$(git -C "$_bb_dir" symbolic-ref -q --short refs/remotes/origin/HEAD 2>/dev/null || true)
  if [ -n "$_bb_ref" ]; then
    printf '%s\n' "${_bb_ref#origin/}"
    return 0
  fi
  for _bb_cand in main master; do
    if git -C "$_bb_dir" show-ref --verify --quiet "refs/heads/$_bb_cand" 2>/dev/null ||
       git -C "$_bb_dir" show-ref --verify --quiet "refs/remotes/origin/$_bb_cand" 2>/dev/null; then
      printf '%s\n' "$_bb_cand"
      return 0
    fi
  done
  git -C "$_bb_dir" symbolic-ref -q --short HEAD 2>/dev/null || true
}

# base_ref [repo_dir]: a git rev for base_branch (prefers local, else origin/<branch>).
base_ref() {
  _br_dir=${1:-.}
  _br_name=$(base_branch "$_br_dir")
  [ -n "$_br_name" ] || return 1
  if git -C "$_br_dir" rev-parse -q --verify "$_br_name^{commit}" >/dev/null 2>&1; then
    printf '%s\n' "$_br_name"
  elif git -C "$_br_dir" rev-parse -q --verify "origin/$_br_name^{commit}" >/dev/null 2>&1; then
    printf '%s\n' "origin/$_br_name"
  else
    printf '%s\n' "$_br_name"
  fi
}
