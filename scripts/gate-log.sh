#!/bin/sh
# Append one line to the local gate ledger. hk.pkl, scripts/gate-run.sh, the
# command guard and the comment guard call this script. scripts/gate-ledger.mjs
# and scripts/gate-receipts.mjs read the log.
# See docs/development/quality-gates.md#gate-ledger.
#
# Usage:
#   sh scripts/gate-log.sh <gate> <exit status> [<not-run marker>]
#   sh scripts/gate-log.sh <gate> <exit status> <not-run marker> --state-on-stdin
#   sh scripts/gate-log.sh <gate> pass|fail|skip [<reason>]
#   sh scripts/gate-log.sh --skipped-steps <hook> <step>...
#   sh scripts/gate-log.sh --state
#
# --state prints the commit and the state of the tree. A caller reads it when
# the check starts and gives it back with --state-on-stdin after the check, so
# a commit or an edit during the check cannot get a receipt. The caller also
# makes the file <not-run marker>.start before the check. The state can be read
# some time later, and a HEAD that moved after that file was made shows it.
# Without the file, the folder of the markers is not usable, so a step that did
# not run its check cannot tell it. The tree state is then unknown.
#
# The log is <git common dir>/gate-ledger/log.tsv, so all worktrees of a clone
# share one log and git never tracks it. Each line holds these fields, with
# tabs between them: time, gate, commit, result, worktree folder, skip reason,
# tree state, exit status. The log never holds the content of a file. It holds
# a command only when scripts/gate-run.sh started that command.
#
# The tree states are:
#   clean    the check started and ended on the commit, with no other change
#   dirty    the check started with uncommitted or untracked files
#   changed  the commit or the tree changed during the check
#   staged   the check read the content of a commit that did not exist yet
#   (empty)  unknown
#
# A step can leave one line of text in the file <not-run marker>.note, for
# example "reused the pass of tree <sha>". The line then goes in the field of the
# skip reason.
#
# The script always exits with 0 and prints nothing, because a ledger that
# cannot be written must not change the result of a gate.
exec 2>/dev/null

if [ "${4:-}" = "--state-on-stdin" ]; then
  start_file=$3.start
  trap 'rm -f "$start_file" "$3.note"' EXIT
fi

tree=
status=
append() {
  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
    "$now" "$1" "$commit" "$2" "${root##*/}" "$3" "$tree" "$status" >>"$log"
}

# One git call gives the commit and the changes, so both are from one moment.
# Without the optional locks, it cannot block a git command of the user.
print_state() {
  changes=$(git --no-optional-locks status --porcelain=v2 --branch --no-ahead-behind \
    --untracked-files=normal --ignore-submodules=none) || return 1
  state=clean
  head=
  while IFS= read -r line; do
    case $line in
      "# branch.oid "*) head=${line#"# branch.oid "} ;;
      "#"*) ;;
      ?*) state=dirty && break ;;
    esac
  done <<STATUS
$changes
STATUS
  printf '%s %s\n' "$head" "$state"
}

if [ "$1" = "--state" ]; then
  print_state
  exit 0
fi

# GATE_SKIP_REASON is free text that a person can give with a skip flag.
reason_with_note() {
  if [ -n "${GATE_SKIP_REASON:-}" ]; then
    note=$(printf '%s' "$GATE_SKIP_REASON" | tr '\t\r\n' '   ' | cut -c 1-200)
    printf '%s: %s' "$1" "$note"
  else
    printf '%s' "$1"
  fi
}

# One git call gives the common dir, the worktree root and the commit, one per
# line. In a pre-commit hook, HEAD is the parent commit. The write runs in the
# background there, so for a commit-msg hook HEAD can also be the new commit.
ids=$(git rev-parse --path-format=absolute --git-common-dir --show-toplevel HEAD) || exit 0
common=${ids%%
*}
commit=${ids##*
}
root=${ids%
*}
root=${root#*
}
now=$(date -u +%Y-%m-%dT%H:%M:%SZ) || exit 0
log=$common/gate-ledger/log.tsv
[ -d "$common/gate-ledger" ] || mkdir -p "$common/gate-ledger" || exit 0

if [ "$1" = "--skipped-steps" ]; then
  hook=$2
  shift 2
  # hk accepts both names, with commas between the steps.
  skipped=",${HK_SKIP_STEPS:-},${HK_SKIP_STEP:-},"
  reason=$(reason_with_note HK_SKIP_STEPS)
  for step in "$@"; do
    case $skipped in
      *",$step,"*) append "$hook/$step" skip "$reason" ;;
    esac
  done
  exit 0
fi

case $2 in
  *[!0-9]*) ;;
  *) status=$2 ;;
esac
case $1 in
  pre-commit/* | commit-msg/*) [ -z "$status" ] || tree=staged ;;
esac
if [ "${4:-}" = "--state-on-stdin" ]; then
  read -r before_commit before_tree
  head_log=$(git rev-parse --path-format=absolute --git-path logs/HEAD)
  if [ -n "$before_tree" ] && [ -f "$start_file" ] && [ -f "$head_log" ]; then
    commit=$before_commit
    tree=$before_tree
    [ "$(print_state)" = "$before_commit $before_tree" ] || tree=changed
    [ -z "$(find "$head_log" -newer "$start_file")" ] || tree=changed
  fi
fi

note=
[ -z "${3:-}" ] || [ ! -f "$3.note" ] || IFS= read -r note <"$3.note"

case $2 in
  0)
    # scripts/hook-not-run.sh makes this folder when a step cannot run its check.
    if [ -n "${3:-}" ] && rmdir "$3"; then
      append "$1" not-run "$note"
    else
      append "$1" pass "$note"
    fi
    ;;
  pass | fail) append "$1" "$2" "" ;;
  skip) append "$1" skip "$(reason_with_note "${3:-}")" ;;
  *)
    [ -z "${3:-}" ] || rmdir "$3"
    # A status above 128 means that a signal stopped the check.
    if [ "$2" -gt 128 ]; then append "$1" aborted ""; else append "$1" fail ""; fi
    ;;
esac
exit 0
