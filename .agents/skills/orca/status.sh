#!/bin/sh
# Orca single-repo simulator: whether <LEARNING_DIR>/orca/index.html is
# missing, current, stale or orphaned. Read only.
#
# Usage (from anywhere in the repo):
#   sh .agents/skills/orca/status.sh
#
# Prints one line: <state> TAB <page> TAB <detail>
#   missing   learning docs exist, and <LEARNING_DIR>/orca/index.html is not built yet
#   current   the simulator matches every learning doc (or code commit in mode=code)
#   stale     a learning doc was refreshed, added or removed since the build
#             (or code under source_paths changed in mode=code)
#   orphan    the simulator was built from learning docs that are all gone
# Appends " (learning doc stale)" when stale.sh reports an underlying learning
# doc no longer matches the code.
#
# Marker in <head> of <LEARNING_DIR>/orca/index.html:
#   <!-- agent-kit: orca built=YYYY-MM-DD mode=learning sources=00-overview.agentk.md@abc1234,01-api.agentk.md@def5678 -->
#   <!-- agent-kit: orca built=YYYY-MM-DD mode=code source_commit=abc1234 source_paths=src/,cmd/ -->

cd "$(git rev-parse --show-toplevel)" || exit 1
LEARNING_DIR="learning_docs"
DOC_SUFFIX=""
[ -f .agents/kit/lib.sh ] && . ./.agents/kit/lib.sh && load_conf
TAB=$(printf '\t')
PAGE="$LEARNING_DIR/orca/index.html"

front() {
  tr -d '\r' < "$1" | awk -v key="$2" '
    NR == 1 && /^---[[:space:]]*$/ { on = 1; next }
    on && /^---[[:space:]]*$/ { exit }
    on && index($0, key ":") == 1 { sub(/^[^:]*:[[:space:]]*/, ""); gsub(/["\047]/, ""); print; exit }'
}

marker() {
  tr -d '\r' < "$1" | sed -n "s/.*<!-- agent-kit: orca .*$2=\([^ ]*\).*-->.*/\1/p" | head -1
}

# Collect current learning docs in LEARNING_DIR (skipping orca/, interactive_l_docs/, architecture/).
actual_pairs=""
doc_list=""
if [ -n "$LEARNING_DIR" ] && [ -d "$LEARNING_DIR" ]; then
  docs=$(find "$LEARNING_DIR" \( -path "$LEARNING_DIR/orca" -o -path "$LEARNING_DIR/interactive_l_docs" -o -path "$LEARNING_DIR/architecture" \) -prune -o -name '*.md' -type f -print | LC_ALL=C sort)
  for doc in $docs; do
    commit=$(front "$doc" source_commit)
    [ -n "$commit" ] || continue
    rel=${doc#"$LEARNING_DIR"/}
    actual_pairs="${actual_pairs:+$actual_pairs,}$rel@$commit"
    doc_list="${doc_list:+$doc_list }$doc"
  done
fi

if [ ! -f "$PAGE" ]; then
  if [ -z "$actual_pairs" ]; then
    echo "orca: no simulator in ${LEARNING_DIR:-learning_docs}/orca/index.html (and no learning docs yet). Run orca build."
    exit 0
  fi
  first_docs=$(printf '%s' "$actual_pairs" | sed 's/@[^,]*//g')
  printf 'missing\t%s\t%s\n' "$PAGE" "$first_docs"
  exit 0
fi

mode=$(marker "$PAGE" mode)
check_digs() {
  [ -d "$LEARNING_DIR/orca/digs" ] || return 0
  for dig in "$LEARNING_DIR/orca/digs"/*.html; do
    [ -f "$dig" ] || continue
    d_sc=$(tr -d '\r' < "$dig" | sed -n 's/.*<!-- agent-kit: orca-dig .*source_commit=\([^ ]*\).*-->.*/\1/p' | head -1)
    d_paths=$(tr -d '\r' < "$dig" | sed -n 's/.*<!-- agent-kit: orca-dig .*source_paths=\([^ ]*\).*-->.*/\1/p' | head -1 | tr ',' ' ')
    if [ -z "$d_sc" ] || ! git cat-file -e "$d_sc^{commit}" 2>/dev/null; then
      printf 'stale\t%s\tcommit %s missing\n' "$dig" "${d_sc:-unknown}"
      continue
    fi
    # shellcheck disable=SC2086
    n=$(git rev-list --count "$d_sc..HEAD" -- $d_paths 2>/dev/null)
    if [ "${n:-0}" -gt 0 ]; then
      printf 'stale\t%s\t%s commit(s) behind (%s)\n' "$dig" "$n" "${d_paths:-repo}"
    else
      printf 'current\t%s\tup to date\n' "$dig"
    fi
  done
}

if [ "$mode" = code ]; then
  sc=$(marker "$PAGE" source_commit)
  raw_paths=$(marker "$PAGE" source_paths | tr ',' ' ')
  if [ -z "$sc" ] || ! git cat-file -e "$sc^{commit}" 2>/dev/null; then
    printf 'stale\t%s\tcommit %s missing\n' "$PAGE" "${sc:-unknown}"
    check_digs
    exit 0
  fi
  # shellcheck disable=SC2086
  changed=$( { git -c core.quotepath=off diff --name-only "$sc" -- $raw_paths
    git -c core.quotepath=off ls-files --others --exclude-standard -- $raw_paths
  } | grep -v '\.md$' | head -5 | tr '\n' ' ' | sed 's/ $//')
  if [ -n "$changed" ]; then
    printf 'stale\t%s\tcode changed: %s\n' "$PAGE" "$changed"
  else
    printf 'current\t%s\tmode=code@%s\n' "$PAGE" "$sc"
  fi
  check_digs
  exit 0
fi

sources=$(marker "$PAGE" sources)
if [ -z "$actual_pairs" ]; then
  old_docs=$(printf '%s' "$sources" | sed 's/@[^,]*//g')
  printf 'orphan\t%s\t%s\n' "$PAGE" "${old_docs:-learning docs removed}"
  exit 0
fi

stale_note=""
if [ -f .agents/kit/stale.sh ]; then
  stale_docs=$(sh .agents/kit/stale.sh 2>/dev/null | cut -f1)
  for d in $doc_list; do
    case "
$stale_docs
" in *"
$d
"*) stale_note=" (learning doc stale)"; break ;; esac
  done
fi

if [ "$sources" = "$actual_pairs" ]; then
  doc_names=$(printf '%s' "$actual_pairs" | sed 's/@[^,]*//g')
  printf 'current\t%s\t%s%s\n' "$PAGE" "$doc_names" "$stale_note"
else
  # Compute concise diff of which docs changed, were added, or were removed.
  drift=$(awk -v rec="$sources" -v act="$actual_pairs" 'BEGIN {
    nr = split(rec, r, ","); for (i = 1; i <= nr; i++) if (r[i] != "") { split(r[i], kv, "@"); rm[kv[1]] = kv[2] }
    na = split(act, a, ","); for (i = 1; i <= na; i++) if (a[i] != "") { split(a[i], kv, "@"); am[kv[1]] = kv[2] }
    for (k in am) {
      if (!(k in rm)) out = out (out ? "," : "") "+" k
      else if (rm[k] != am[k]) out = out (out ? "," : "") "~" k
    }
    for (k in rm) if (!(k in am)) out = out (out ? "," : "") "-" k
    print (out ? out : "sources changed")
  }')
  printf 'stale\t%s\t%s%s\n' "$PAGE" "$drift" "$stale_note"
fi
check_digs
exit 0
