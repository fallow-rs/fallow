#!/bin/sh
# Append one line to the local gate ledger. hk.pkl, the command guard and the
# comment guard call this script. scripts/gate-ledger.mjs reads the log.
# See docs/development/quality-gates.md#gate-ledger.
#
# Usage:
#   sh scripts/gate-log.sh <gate> <exit status> [<not-run marker>]
#   sh scripts/gate-log.sh <gate> pass|fail|skip [<reason>]
#   sh scripts/gate-log.sh --skipped-steps <hook> <step>...
#
# The log is <git common dir>/gate-ledger/log.tsv, so all worktrees of a clone
# share one log and git never tracks it. Each line holds these fields, with
# tabs between them: time, gate, commit, result, worktree folder, skip reason.
# The log never holds a command or the content of a file.
#
# The script always exits with 0 and prints nothing, because a ledger that
# cannot be written must not change the result of a gate.
exec 2>/dev/null

append() {
  printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$now" "$1" "$commit" "$2" "${root##*/}" "$3" >>"$log"
}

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
  0)
    # scripts/hook-not-run.sh makes this folder when a step cannot run its check.
    if [ -n "${3:-}" ] && rmdir "$3"; then
      append "$1" not-run ""
    else
      append "$1" pass ""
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
