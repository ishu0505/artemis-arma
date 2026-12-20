#!/bin/sh
# Orca-pod multi-repo simulator staleness check. Read only.
#
# Usage:
#   sh .agents/skills/orca-pod/status.sh [workspace-folder]
#
# Checks .agent-workspace/orca/index.html against the workspace's active repos
# (both child folders and zero-copy REPOS mounted via pod-add / workspace.sh).
# Prints one line: <state> TAB <page> TAB <detail>
#   missing   no .agent-workspace/orca/index.html built yet
#   current   every repo commit in the page marker matches the repo's HEAD
#   stale     a repo advanced commits or a new repo joined the workspace
#   orphan    a repo recorded in the page marker is no longer in the workspace
#
# Marker in <head> of .agent-workspace/orca/index.html:
#   <!-- agent-kit: orca-pod built=YYYY-MM-DD repos=frontend@abc1234,backend@def5678 -->

set -u
TARGET=${1:-.}
cd "$TARGET" 2>/dev/null || { echo "orca-pod: no folder $TARGET"; exit 1; }

find_ws() {
  d=$(pwd -P)
  while :; do
    [ -f "$d/.agent-workspace/workspace.conf" ] && { echo "$d"; return 0; }
    [ "$d" = / ] || [ "$d" = . ] || [ -z "$d" ] && return 1
    d=$(dirname "$d")
  done
}

WS=$(find_ws) || {
  echo "orca-pod: not inside an agent-kit workspace (ad-hoc pod pages live in \${AGENT_KIT_ORCA_DIR:-~/.agent-kit/orca}/)."
  exit 0
}
cd "$WS" || exit 1
PAGE=".agent-workspace/orca/index.html"
TAB=$(printf '\t')

marker() {
  tr -d '\r' < "$1" | sed -n "s/.*<!-- agent-kit: orca-pod .*$2=\([^ ]*\).*-->.*/\1/p" | head -1
}

entries=$(sh .agent-workspace/kit/workspace.sh repos --paths 2>/dev/null | awk -F'\t' '$3 != "symlink" { print $1 "\t" $2 }')
actual=""
while IFS="$TAB" read -r alias path; do
  [ -n "$alias" ] || continue
  sha=$(git -C "$path" rev-parse --short HEAD 2>/dev/null)
  [ -n "$sha" ] && actual="${actual:+$actual,}$alias@$sha"
done <<EOF
$entries
EOF

if [ ! -f "$PAGE" ]; then
  names=$(printf '%s' "$actual" | sed 's/@[^,]*//g')
  printf 'missing\t%s\t%s\n' "$PAGE" "${names:-no repos}"
  exit 0
fi

recorded=$(marker "$PAGE" repos)
if [ -z "$recorded" ]; then
  printf 'stale\t%s\tmissing repos marker\n' "$PAGE"
  exit 0
fi

result=$(awk -v rec="$recorded" -v act="$actual" 'BEGIN {
  nr = split(rec, r, ","); for (i = 1; i <= nr; i++) if (r[i] != "") { split(r[i], kv, "@"); rm[kv[1]] = kv[2]; rorder[++rc] = kv[1] }
  na = split(act, a, ","); for (i = 1; i <= na; i++) if (a[i] != "") { split(a[i], kv, "@"); am[kv[1]] = kv[2]; aorder[++ac] = kv[1] }
  for (i = 1; i <= rc; i++) {
    k = rorder[i]
    if (!(k in am)) orphans = orphans (orphans ? "," : "") k
  }
  if (orphans != "") { print "orphan\t" orphans; exit }
  for (i = 1; i <= ac; i++) {
    k = aorder[i]
    if (!(k in rm)) drift = drift (drift ? "," : "") "+" k
    else if (index(am[k], rm[k]) != 1 && index(rm[k], am[k]) != 1) drift = drift (drift ? "," : "") "~" k
  }
  if (drift != "") print "stale\t" drift
  else print "current\t" act
}')

state=${result%%"$TAB"*}; detail=${result#*"$TAB"}
if [ "$state" = current ]; then
  detail=$(printf '%s' "$detail" | sed 's/@[^,]*//g')
fi
printf '%s\t%s\t%s\n' "$state" "$PAGE" "$detail"

# Also check any saved workspace orca-dig micro-simulations (non-intrusive commit count).
if [ -d ".agent-workspace/orca/digs" ]; then
  for dig in .agent-workspace/orca/digs/*.html; do
    [ -f "$dig" ] || continue
    d_repos=$(tr -d '\r' < "$dig" | sed -n 's/.*<!-- agent-kit: orca-dig .*repos=\([^ ]*\).*-->.*/\1/p' | head -1)
    [ -n "$d_repos" ] || continue
    behind_total=0; behind_parts=""
    OLDIFS=$IFS; IFS=','
    for pair in $d_repos; do
      IFS=$OLDIFS
      al=${pair%@*}; sha=${pair#*@}
      rpath=$(printf '%s\n' "$entries" | awk -F'\t' -v a="$al" '$1 == a { print $2; exit }')
      [ -n "$rpath" ] && git -C "$rpath" cat-file -e "$sha^{commit}" 2>/dev/null || continue
      n=$(git -C "$rpath" rev-list --count "$sha..HEAD" 2>/dev/null)
      if [ "${n:-0}" -gt 0 ]; then
        behind_total=$((behind_total + n))
        behind_parts="${behind_parts:+$behind_parts,}$al:+$n"
      fi
    done
    IFS=$OLDIFS
    if [ "$behind_total" -gt 0 ]; then
      printf 'stale\t%s\t%s commit(s) behind (%s)\n' "$dig" "$behind_total" "$behind_parts"
    else
      printf 'current\t%s\tup to date\n' "$dig"
    fi
  done
fi
exit 0
