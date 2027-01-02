#!/bin/sh
# Fail when a line starts with a git merge-conflict marker. A committed marker
# is an unresolved conflict, or test data that trips conflict scanners in
# every later checkout; build test markers at runtime instead.
# `=======` alone is not checked, because Markdown and reStructuredText use it.
#
# Usage: sh scripts/check-conflict-markers.sh [--staged]
#   --staged  check the lines that the index adds (pre-commit hook)
#   default   check every tracked file (CI)
pattern='^(<{7}|>{7}|\|{7})([[:space:]]|$)'

if [ "${1:-}" = "--staged" ]; then
  git rev-parse --is-inside-work-tree >/dev/null || exit 2
  hits=$(git diff --cached -U0 --no-color --no-ext-diff --diff-filter=ACMR \
    | grep -E '^(\+\+\+ |\+)' \
    | awk '/^\+\+\+ /{file=substr($0, 7); next} {print file ": " substr($0, 2)}' \
    | grep -E ": (<{7}|>{7}|\|{7})([[:space:]]|$)")
else
  rc=0
  hits=$(git grep -n -I -E "$pattern" -- .) || rc=$?
  if [ "$rc" -ge 2 ]; then
    echo "git grep failed (exit $rc)" >&2
    exit "$rc"
  fi
fi

if [ -n "$hits" ]; then
  printf '%s\n' "$hits" >&2
  echo "A line starts with a merge-conflict marker. Resolve the conflict, or build test markers at runtime (for example \"<\".repeat(7))." >&2
  exit 1
fi
